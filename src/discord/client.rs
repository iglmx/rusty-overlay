use std::collections::HashSet;
use std::fmt;
use std::time::Duration;

use anyhow::{Context, Result};
use calloop::channel::Sender;
use serde_json::{json, Value};
use tokio::net::UnixStream;

use super::auth::{self, AuthRejected, CachedToken, FatalTokenExchange, RefreshRejected};
use super::ipc::{self, OP_CLOSE, OP_FRAME, OP_PING, OP_PONG};
use super::{avatar_url, AppEvent, Participant, Snapshot};
use crate::config::{DiscordConfig, STREAMKIT_CLIENT_ID};

/// Eventos que requieren `channel_id` en los argumentos de SUBSCRIBE.
const CHANNEL_EVENTS: &[&str] = &[
    "SPEAKING_START",
    "SPEAKING_STOP",
    "VOICE_STATE_CREATE",
    "VOICE_STATE_UPDATE",
    "VOICE_STATE_DELETE",
];

/// Eventos globales sin argumentos.
const GLOBAL_EVENTS: &[&str] = &["VOICE_CHANNEL_SELECT", "VOICE_SETTINGS_UPDATE"];

/// Error de autenticación que no se arregla reintentando: hace falta cambiar la
/// configuración de la aplicación en el portal de Discord.
#[derive(Debug)]
struct FatalAuth(String);

impl fmt::Display for FatalAuth {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for FatalAuth {}

/// Bucle principal del cliente de Discord.
///
/// Se reconecta con backoff exponencial si Discord se cierra o se reinicia. El backoff solo
/// afecta al IPC: nunca se usa para refrescar el overlay.
pub async fn run(config: DiscordConfig, events: Sender<AppEvent>) {
    let Some(client_id) = config.resolved_client_id() else {
        log::error!("discord.client_id no está definido; no se puede conectar al RPC de Discord");
        return;
    };

    let min_backoff = Duration::from_millis(config.reconnect_min_ms.max(100));
    let max_backoff = Duration::from_millis(config.reconnect_max_ms.max(config.reconnect_min_ms));
    let mut backoff = min_backoff;
    let mut failures = 0_u32;
    let mut state = VoiceState::default();

    loop {
        match session(&config, &client_id, &mut state, &events).await {
            Ok(()) => {
                failures = 0;
                backoff = min_backoff;
                log::info!("Discord cerró la conexión; reintentando");
            }
            Err(error) => {
                state.reset();
                state.emit(&events);

                if let Some(fatal) = error.downcast_ref::<FatalAuth>() {
                    log::error!("autenticación con Discord imposible: {fatal}");
                    if config.resolved_client_id().as_deref() == Some(STREAMKIT_CLIENT_ID) {
                        log::error!(
                            "acepta el diálogo de autorización de Discord. Si no aparece o \
                             quieres usar tu propia app, define discord.client_id"
                        );
                    } else {
                        log::error!(
                            "revisa README.md (Public Client, redirect {}, App Testers) y reinicia",
                            config.redirect_uri
                        );
                    }
                    return;
                }

                failures += 1;
                if failures <= 1 || backoff >= max_backoff {
                    log::warn!("Discord IPC: {error:#}");
                } else {
                    log::debug!("Discord IPC: {error:#}");
                }
            }
        }

        state.reset();
        state.emit(&events);
        tokio::time::sleep(backoff).await;
        backoff = backoff.saturating_mul(2).min(max_backoff);
    }
}

async fn session(
    config: &DiscordConfig,
    client_id: &str,
    state: &mut VoiceState,
    events: &Sender<AppEvent>,
) -> Result<()> {
    let socket = ipc::find_socket(config.socket_path.as_deref())
        .context("no se encontró el socket IPC de Discord (¿está abierto Discord?)")?;
    log::info!("conectando al IPC de Discord en {}", socket.display());

    let mut stream = UnixStream::connect(&socket)
        .await
        .with_context(|| format!("no se pudo conectar a {}", socket.display()))?;
    let ready = match ipc::handshake(&mut stream, client_id).await {
        Ok(ready) => ready,
        Err(error) => {
            if let Some(rejected) = error.downcast_ref::<ipc::HandshakeRejected>() {
                return Err(FatalAuth(format!(
                    "Discord rechazó el client_id ({rejected}); comprueba que \
                     discord.client_id sea el Application ID correcto y que la app exista"
                ))
                .into());
            }
            return Err(error);
        }
    };
    state.set_ready(&ready);
    state.emit(events);

    acquire_token(&mut stream, config, client_id, state).await?;

    subscribe_global(&mut stream).await?;
    request_selected_channel(&mut stream).await?;
    sync_subscriptions(&mut stream, state).await?;

    loop {
        let Some((op, payload)) = ipc::read_frame(&mut stream).await? else {
            return Ok(());
        };
        match op {
            OP_PING => ipc::write_frame(&mut stream, OP_PONG, &payload).await?,
            OP_CLOSE => return Ok(()),
            OP_FRAME => {
                let value: Value = match serde_json::from_slice(&payload) {
                    Ok(value) => value,
                    Err(error) => {
                        log::warn!("frame JSON inválido de Discord: {error}");
                        continue;
                    }
                };
                if handle_payload(&value, state) {
                    request_selected_channel(&mut stream).await?;
                }
                sync_subscriptions(&mut stream, state).await?;
                state.emit(events);
            }
            other => log::debug!("opcode desconocido de Discord: {other}"),
        }
    }
}

/// Obtiene un token válido (caché → refresh → AUTHORIZE) y autentica la sesión.
async fn acquire_token(
    stream: &mut UnixStream,
    config: &DiscordConfig,
    client_id: &str,
    state: &mut VoiceState,
) -> Result<CachedToken> {
    let path = auth::token_path(config);
    let streamkit = client_id == STREAMKIT_CLIENT_ID;

    if let Some(token) = auth::load_token(&path).filter(|token| token.belongs_to(client_id)) {
        if token.is_fresh() {
            match auth::authenticate(stream, &token.access_token).await {
                Ok(value) => {
                    state.set_auth_value(&value);
                    log::info!("sesión autenticada con el token cacheado");
                    return Ok(token);
                }
                Err(error) => {
                    if !is_explicit_auth_rejection(&error) {
                        return Err(error);
                    }
                    log::info!("token cacheado rechazado: {error:#}");
                }
            }
        }

        if let Some(refresh) = token.refresh_token.clone().filter(|_| !streamkit) {
            let config_clone = config.clone();
            let client = client_id.to_owned();
            let result = tokio::task::spawn_blocking(move || {
                auth::refresh_token(&config_clone, &client, &refresh)
            })
            .await
            .context("la tarea de refresh OAuth falló")?;

            match result {
                Ok(mut refreshed) => {
                    if refreshed.refresh_token.is_none() {
                        refreshed.refresh_token = token.refresh_token.clone();
                    }
                    if let Err(error) = auth::store_token(&path, &refreshed) {
                        log::warn!("no se pudo guardar el token refrescado: {error:#}");
                    }
                    match auth::authenticate(stream, &refreshed.access_token).await {
                        Ok(value) => {
                            state.set_auth_value(&value);
                            log::info!("token OAuth refrescado");
                            return Ok(refreshed);
                        }
                        Err(error) if is_explicit_auth_rejection(&error) => {
                            log::info!("token refrescado rechazado: {error:#}");
                        }
                        Err(error) => return Err(error),
                    }
                }
                Err(error) => {
                    if let Some(rejected) = error.downcast_ref::<RefreshRejected>() {
                        log::info!("refresh token rechazado, se repetirá AUTHORIZE: {rejected}");
                        let _ = std::fs::remove_file(&path);
                    } else {
                        return Err(fatal_or_transient(error));
                    }
                }
            }
        }
    }

    let auth_code = authorize(stream, config, client_id).await?;
    let config_clone = config.clone();
    let client = client_id.to_owned();
    let result = tokio::task::spawn_blocking(move || match auth_code.verifier {
        Some(verifier) => auth::exchange_code(&config_clone, &client, &auth_code.code, &verifier),
        None => auth::exchange_streamkit(&auth_code.code, &client),
    })
    .await
    .context("la tarea de intercambio OAuth falló")?;

    let token = match result {
        Ok(token) => token,
        Err(error) => return Err(fatal_or_transient(error)),
    };

    if let Err(error) = auth::store_token(&path, &token) {
        log::warn!("no se pudo guardar el token OAuth: {error:#}");
    }

    match auth::authenticate(stream, &token.access_token).await {
        Ok(value) => state.set_auth_value(&value),
        Err(error) => {
            if let Some(rejected) = error.downcast_ref::<AuthRejected>() {
                let hint = if streamkit {
                    "Si persiste, configura tu propia Application ID en discord.client_id"
                } else {
                    "Comprueba Public Client y los scopes de tu aplicación"
                };
                return Err(FatalAuth(format!(
                    "Discord rechazó el token recién emitido: {rejected}. {hint}"
                ))
                .into());
            }
            return Err(error);
        }
    }

    log::info!(
        "autorización OAuth completada y token guardado en {}",
        path.display()
    );
    Ok(token)
}

/// Un ERROR de Discord rechazando el token es explícito; un fallo de socket no lo es.
fn is_explicit_auth_rejection(error: &anyhow::Error) -> bool {
    error.downcast_ref::<AuthRejected>().is_some()
}

fn fatal_or_transient(error: anyhow::Error) -> anyhow::Error {
    match error.downcast_ref::<FatalTokenExchange>() {
        Some(fatal) => FatalAuth(fatal.0.clone()).into(),
        None => error,
    }
}

struct AuthCode {
    code: String,
    verifier: Option<String>,
}

async fn authorize(
    stream: &mut UnixStream,
    config: &DiscordConfig,
    client_id: &str,
) -> Result<AuthCode> {
    let streamkit = client_id == STREAMKIT_CLIENT_ID;
    let (args, pkce, state_value) = if streamkit {
        (
            json!({
                "client_id": client_id,
                "scopes": auth::SCOPES_STREAMKIT,
            }),
            None,
            None,
        )
    } else {
        let (verifier, challenge) = auth::pkce_pair()?;
        let state = auth::random_state()?;
        (
            json!({
                "client_id": client_id,
                "scopes": auth::SCOPES_APP,
                "code_challenge": challenge,
                "code_challenge_method": "S256",
                "state": state,
            }),
            Some(verifier),
            Some(state),
        )
    };

    let payload = json!({
        "cmd": "AUTHORIZE",
        "args": args,
        "nonce": nonce(),
    });

    if streamkit {
        log::info!("primera vez: acepta el diálogo de autorización de Discord (StreamKit) y listo");
    } else {
        log::info!("se necesita autorización de tu aplicación de Discord; acepta el diálogo");
    }
    let value = auth::command(stream, &payload, Duration::from_secs(300)).await?;

    if value.get("evt").and_then(Value::as_str) == Some("ERROR") {
        let message = value
            .get("data")
            .and_then(|data| data.get("message"))
            .and_then(Value::as_str)
            .unwrap_or("AUTHORIZE rechazado");
        if streamkit {
            return Err(FatalAuth(format!(
                "Discord rechazó la autorización de StreamKit: {message}. \
                 Abre el cliente de Discord y acepta el diálogo; si no aparece, \
                 usa tu propia Application ID en discord.client_id"
            ))
            .into());
        }
        return Err(FatalAuth(format!(
            "Discord rechazó AUTHORIZE: {message}. Comprueba que discord.client_id sea el \
             Application ID correcto, activa Public Client, añade el redirect \"{}\" y \
             date de alta en App Testers",
            config.redirect_uri
        ))
        .into());
    }

    let data = value.get("data").unwrap_or(&Value::Null);
    if let (Some(expected), Some(echoed)) = (
        state_value.as_deref(),
        data.get("state").and_then(Value::as_str),
    ) {
        if echoed != expected {
            return Err(FatalAuth(
                "AUTHORIZE devolvió un state distinto (posible sustitución de código)".to_owned(),
            )
            .into());
        }
    }
    let code = data
        .get("code")
        .and_then(Value::as_str)
        .filter(|code| !code.is_empty())
        .context("AUTHORIZE no devolvió ningún código")?
        .to_owned();
    Ok(AuthCode {
        code,
        verifier: pkce,
    })
}

async fn subscribe(stream: &mut UnixStream, command: &str, evt: &str, args: Value) -> Result<()> {
    let payload = json!({
        "cmd": command,
        "evt": evt,
        "args": args,
        "nonce": nonce(),
    });
    ipc::write_json(stream, OP_FRAME, &payload)
        .await
        .with_context(|| format!("no se pudo enviar {command} para {evt}"))
}

async fn subscribe_global(stream: &mut UnixStream) -> Result<()> {
    for evt in GLOBAL_EVENTS {
        subscribe(stream, "SUBSCRIBE", evt, json!({})).await?;
    }
    Ok(())
}

/// Mantiene las suscripciones de canal sincronizadas con el canal actual.
async fn sync_subscriptions(stream: &mut UnixStream, state: &mut VoiceState) -> Result<()> {
    if state.subscribed_channel == state.channel_id {
        return Ok(());
    }

    if let Some(previous) = state.subscribed_channel.take() {
        let args = json!({ "channel_id": previous });
        for evt in CHANNEL_EVENTS {
            subscribe(stream, "UNSUBSCRIBE", evt, args.clone()).await?;
        }
    }

    if let Some(current) = state.channel_id.clone() {
        let args = json!({ "channel_id": current });
        for evt in CHANNEL_EVENTS {
            subscribe(stream, "SUBSCRIBE", evt, args.clone()).await?;
        }
        state.subscribed_channel = Some(current);
    }
    Ok(())
}

async fn request_selected_channel(stream: &mut UnixStream) -> Result<()> {
    let payload = json!({
        "cmd": "GET_SELECTED_VOICE_CHANNEL",
        "args": {},
        "nonce": nonce(),
    });
    ipc::write_json(stream, OP_FRAME, &payload)
        .await
        .context("no se pudo pedir el canal de voz seleccionado")
}

fn nonce() -> String {
    use std::sync::atomic::{AtomicU64, Ordering};
    static NEXT: AtomicU64 = AtomicU64::new(1);
    format!("cmd-{}", NEXT.fetch_add(1, Ordering::Relaxed))
}

/// Aplica un frame de Discord. Devuelve `true` si hay que volver a pedir el canal actual.
fn handle_payload(value: &Value, state: &mut VoiceState) -> bool {
    let cmd = value.get("cmd").and_then(Value::as_str);
    let evt = value.get("evt").and_then(Value::as_str);

    if cmd == Some("GET_SELECTED_VOICE_CHANNEL") {
        if evt == Some("ERROR") {
            log::debug!(
                "Discord no devolvió el canal seleccionado: {}",
                error_message(value)
            );
            state.clear_channel();
        } else {
            state.set_channel(value.get("data"));
        }
        return false;
    }

    match evt {
        Some("READY") => state.set_ready(value),
        Some("SPEAKING_START") => {
            if let Some(user_id) = speaking_user(value) {
                state.set_speaking(&user_id, true);
            }
        }
        Some("SPEAKING_STOP") => {
            if let Some(user_id) = speaking_user(value) {
                state.set_speaking(&user_id, false);
            }
        }
        Some("VOICE_STATE_CREATE") | Some("VOICE_STATE_UPDATE") => {
            if let Some(data) = value.get("data") {
                if let Some(participant) = parse_voice_state(data) {
                    state.upsert(participant);
                } else if let Some(user_id) = data_user_id(data) {
                    state.update_flags(&user_id, mute_flag(data), deaf_flag(data));
                }
            }
        }
        Some("VOICE_STATE_DELETE") => {
            if let Some(data) = value.get("data") {
                if let Some(user_id) = data_user_id(data) {
                    if Some(user_id.as_str()) == state.self_id.as_deref() {
                        state.clear_channel();
                    } else {
                        state.remove(&user_id);
                    }
                }
            }
        }
        Some("VOICE_CHANNEL_SELECT") => {
            state.speaking.clear();
            return true;
        }
        Some("VOICE_SETTINGS_UPDATE") => {
            if let Some(data) = value.get("data") {
                if let Some(self_id) = state.self_id.clone() {
                    let mute = data.get("mute").and_then(Value::as_bool);
                    let deaf = data.get("deaf").and_then(Value::as_bool);
                    if mute.is_some() || deaf.is_some() {
                        state.update_flags(&self_id, mute, deaf);
                    }
                }
            }
        }
        Some("ERROR") => {
            log::warn!("Discord RPC devolvió un error: {}", error_message(value));
        }
        Some(other) => log::trace!("evento de Discord ignorado: {other}"),
        None => log::trace!("frame de Discord sin evento: {value}"),
    }
    false
}

fn error_message(value: &Value) -> &str {
    value
        .get("data")
        .and_then(|data| data.get("message"))
        .and_then(Value::as_str)
        .unwrap_or("sin detalle")
}

fn speaking_user(value: &Value) -> Option<String> {
    match value.get("data") {
        Some(Value::String(user_id)) => Some(user_id.clone()),
        Some(Value::Object(_)) => value
            .get("data")
            .and_then(|data| data.get("user_id"))
            .and_then(Value::as_str)
            .map(str::to_owned),
        _ => None,
    }
}

fn data_user_id(data: &Value) -> Option<String> {
    if let Some(user_id) = data.get("user_id").and_then(Value::as_str) {
        return Some(user_id.to_owned());
    }
    data.get("user")
        .and_then(|user| user.get("id"))
        .and_then(Value::as_str)
        .map(str::to_owned)
}

fn bool_option(value: &Value, key: &str) -> Option<bool> {
    value.get(key).and_then(Value::as_bool).or_else(|| {
        value
            .get("voice_state")
            .and_then(|nested| nested.get(key))
            .and_then(Value::as_bool)
    })
}

fn bool_field(value: &Value, key: &str) -> bool {
    bool_option(value, key).unwrap_or(false)
}

fn mute_flag(data: &Value) -> Option<bool> {
    combined_flag(&[
        bool_option(data, "mute"),
        bool_option(data, "self_mute"),
        bool_option(data, "suppress"),
    ])
}

fn deaf_flag(data: &Value) -> Option<bool> {
    combined_flag(&[bool_option(data, "deaf"), bool_option(data, "self_deaf")])
}

/// Si algún campo presente es `true`, el estado combinado es `true`. Solo se
/// devuelve `Some(false)` cuando *todos* los campos relevantes vienen en el payload,
/// para no borrar un flag ausente en actualizaciones parciales.
fn combined_flag(values: &[Option<bool>]) -> Option<bool> {
    if values.contains(&Some(true)) {
        Some(true)
    } else if values.iter().all(Option::is_some) {
        Some(false)
    } else {
        None
    }
}

fn non_empty_str(value: &Value, key: &str) -> Option<String> {
    value
        .get(key)
        .and_then(Value::as_str)
        .filter(|text| !text.is_empty())
        .map(str::to_owned)
}

fn parse_voice_state(data: &Value) -> Option<Participant> {
    let user = data.get("user")?;
    let user_id = user.get("id")?.as_str()?.to_owned();
    if user_id.is_empty() {
        return None;
    }

    let username = non_empty_str(user, "username").unwrap_or_else(|| "Usuario".to_owned());
    let display_name = non_empty_str(data, "nick")
        .or_else(|| non_empty_str(user, "global_name"))
        .or_else(|| non_empty_str(user, "display_name"))
        .unwrap_or(username);
    let avatar_hash = user.get("avatar").and_then(Value::as_str);

    Some(Participant {
        avatar_url: avatar_url(&user_id, avatar_hash),
        user_id,
        display_name,
        mute: bool_field(data, "mute")
            || bool_field(data, "self_mute")
            || bool_field(data, "suppress"),
        deaf: bool_field(data, "deaf") || bool_field(data, "self_deaf"),
        speaking: false,
    })
}

#[derive(Debug, Default)]
struct VoiceState {
    self_id: Option<String>,
    channel_id: Option<String>,
    subscribed_channel: Option<String>,
    participants: Vec<Participant>,
    speaking: HashSet<String>,
    last_sent: Option<Snapshot>,
}

impl VoiceState {
    fn reset(&mut self) {
        self.self_id = None;
        self.channel_id = None;
        self.subscribed_channel = None;
        self.participants.clear();
        self.speaking.clear();
    }

    fn set_ready(&mut self, ready: &Value) {
        let user = ready
            .get("user")
            .or_else(|| ready.get("data").and_then(|data| data.get("user")));
        if let Some(user_id) = user
            .and_then(|user| user.get("id"))
            .and_then(Value::as_str)
            .filter(|id| !id.is_empty())
        {
            self.self_id = Some(user_id.to_owned());
        }
    }

    fn set_auth_value(&mut self, value: &Value) {
        let user = value
            .get("data")
            .and_then(|data| data.get("user"))
            .or_else(|| value.get("user"));
        if let Some(user_id) = user
            .and_then(|user| user.get("id"))
            .and_then(Value::as_str)
            .filter(|id| !id.is_empty())
        {
            self.self_id = Some(user_id.to_owned());
        }
    }

    fn clear_channel(&mut self) {
        self.channel_id = None;
        self.participants.clear();
        self.speaking.clear();
    }

    fn set_channel(&mut self, data: Option<&Value>) {
        let Some(data) = data.filter(|data| !data.is_null()) else {
            self.clear_channel();
            return;
        };
        let Some(channel_id) = data.get("id").and_then(Value::as_str) else {
            self.clear_channel();
            return;
        };

        let mut participants = Vec::new();
        let mut seen = HashSet::new();
        if let Some(states) = data.get("voice_states").and_then(Value::as_array) {
            for state in states {
                if let Some(participant) = parse_voice_state(state) {
                    if seen.insert(participant.user_id.clone()) {
                        participants.push(participant);
                    }
                }
            }
        }

        self.channel_id = Some(channel_id.to_owned());
        self.speaking
            .retain(|user_id| participants.iter().any(|p| &p.user_id == user_id));
        self.participants = participants;
    }

    fn upsert(&mut self, participant: Participant) {
        if let Some(existing) = self
            .participants
            .iter_mut()
            .find(|existing| existing.user_id == participant.user_id)
        {
            let speaking = existing.speaking;
            *existing = participant;
            existing.speaking = speaking;
        } else {
            self.participants.push(participant);
        }
    }

    fn remove(&mut self, user_id: &str) {
        self.participants.retain(|p| p.user_id != user_id);
        self.speaking.remove(user_id);
    }

    fn update_flags(&mut self, user_id: &str, mute: Option<bool>, deaf: Option<bool>) {
        if let Some(participant) = self
            .participants
            .iter_mut()
            .find(|participant| participant.user_id == user_id)
        {
            if let Some(mute) = mute {
                participant.mute = mute;
            }
            if let Some(deaf) = deaf {
                participant.deaf = deaf;
            }
        }
    }

    fn set_speaking(&mut self, user_id: &str, speaking: bool) {
        if speaking {
            self.speaking.insert(user_id.to_owned());
        } else {
            self.speaking.remove(user_id);
        }
    }

    fn snapshot(&self) -> Snapshot {
        Snapshot {
            participants: self
                .participants
                .iter()
                .cloned()
                .map(|mut participant| {
                    participant.speaking = self.speaking.contains(&participant.user_id);
                    participant
                })
                .collect(),
            self_id: self.self_id.clone(),
            channel_id: self.channel_id.clone(),
        }
    }

    /// Emite el snapshot solo si cambió. Devuelve `false` si el receptor ya no existe.
    fn emit(&mut self, events: &Sender<AppEvent>) -> bool {
        let snapshot = self.snapshot();
        if self.last_sent.as_ref() == Some(&snapshot) {
            return true;
        }
        let ok = events.send(AppEvent::Voice(snapshot.clone())).is_ok();
        if ok {
            self.last_sent = Some(snapshot);
        } else {
            log::debug!("el overlay ya no escucha eventos de Discord");
        }
        ok
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn voice_state(id: &str, name: &str) -> Value {
        json!({
            "voice_state": {
                "mute": false,
                "deaf": false,
                "self_mute": false,
                "self_deaf": false,
                "suppress": false
            },
            "user": { "id": id, "username": name, "avatar": null },
            "nick": null,
            "mute": false,
            "deaf": false,
            "self_mute": false,
            "self_deaf": false
        })
    }

    #[test]
    fn parses_voice_state_with_nick_and_avatar() {
        let participant = parse_voice_state(&json!({
            "user": {
                "id": "123",
                "username": "user",
                "global_name": "Global",
                "avatar": "hash"
            },
            "nick": "Nick",
            "mute": true,
            "deaf": false,
            "self_mute": false,
            "self_deaf": true
        }))
        .unwrap();
        assert_eq!(participant.user_id, "123");
        assert_eq!(participant.display_name, "Nick");
        assert!(participant.mute);
        assert!(participant.deaf);
        assert_eq!(
            participant.avatar_url.as_deref(),
            Some("https://cdn.discordapp.com/avatars/123/hash.png?size=256")
        );
    }

    #[test]
    fn parses_nested_voice_state_flags() {
        let participant = parse_voice_state(&json!({
            "voice_state": { "mute": true, "deaf": false, "suppress": true },
            "user": { "id": "42", "username": "nested", "avatar": null }
        }))
        .unwrap();
        assert!(participant.mute, "suppress y mute anidados cuentan");
        assert!(!participant.deaf);
    }

    #[test]
    fn builds_snapshot_with_speaking_flags() {
        let mut state = VoiceState::default();
        state.set_ready(&json!({ "user": { "id": "self" } }));
        state.set_channel(Some(&json!({
            "id": "chan",
            "voice_states": [voice_state("a", "Ana"), voice_state("b", "Beto")]
        })));
        state.set_speaking("b", true);

        let snapshot = state.snapshot();
        assert_eq!(snapshot.channel_id.as_deref(), Some("chan"));
        assert_eq!(snapshot.self_id.as_deref(), Some("self"));
        assert_eq!(snapshot.participants.len(), 2);
        assert!(!snapshot.participants[0].speaking);
        assert!(snapshot.participants[1].speaking);
    }

    #[test]
    fn updates_and_removes_participants() {
        let mut state = VoiceState::default();
        state.set_channel(Some(&json!({
            "id": "chan",
            "voice_states": [voice_state("a", "Ana")]
        })));
        state.set_speaking("a", true);
        state.upsert(
            parse_voice_state(&json!({
                "user": { "id": "a", "username": "Ana", "avatar": "new" },
                "nick": "Anita",
                "mute": true
            }))
            .unwrap(),
        );
        let snapshot = state.snapshot();
        assert_eq!(snapshot.participants[0].display_name, "Anita");
        assert!(snapshot.participants[0].mute);
        assert!(
            snapshot.participants[0].speaking,
            "el upsert conserva el estado de voz"
        );

        state.remove("a");
        assert!(state.snapshot().participants.is_empty());
        assert!(!state.speaking.contains("a"));
    }

    #[test]
    fn channel_change_prunes_speaking_users() {
        let mut state = VoiceState::default();
        state.set_channel(Some(&json!({
            "id": "one",
            "voice_states": [voice_state("a", "Ana")]
        })));
        state.set_speaking("a", true);
        state.set_channel(Some(&json!({
            "id": "two",
            "voice_states": [voice_state("b", "Beto")]
        })));
        assert!(!state.speaking.contains("a"));
        assert_eq!(state.snapshot().participants.len(), 1);
        assert_eq!(state.snapshot().participants[0].user_id, "b");
    }

    #[test]
    fn null_channel_clears_everything() {
        let mut state = VoiceState::default();
        state.set_channel(Some(&json!({
            "id": "one",
            "voice_states": [voice_state("a", "Ana")]
        })));
        state.set_channel(None);
        let snapshot = state.snapshot();
        assert!(snapshot.participants.is_empty());
        assert!(snapshot.channel_id.is_none());
    }

    #[test]
    fn handles_speaking_events() {
        let mut state = VoiceState::default();
        state.set_channel(Some(&json!({
            "id": "chan",
            "voice_states": [voice_state("a", "Ana")]
        })));
        handle_payload(
            &json!({ "evt": "SPEAKING_START", "data": { "user_id": "a" } }),
            &mut state,
        );
        assert!(state.snapshot().participants[0].speaking);
        handle_payload(
            &json!({ "evt": "SPEAKING_STOP", "data": { "user_id": "a" } }),
            &mut state,
        );
        assert!(!state.snapshot().participants[0].speaking);
    }

    #[test]
    fn voice_settings_update_only_changes_provided_fields() {
        let mut state = VoiceState::default();
        state.set_ready(&json!({ "user": { "id": "self" } }));
        state.set_channel(Some(&json!({
            "id": "chan",
            "voice_states": [voice_state("self", "Yo")]
        })));
        state.participants[0].deaf = true;
        handle_payload(
            &json!({ "evt": "VOICE_SETTINGS_UPDATE", "data": { "mute": true } }),
            &mut state,
        );
        assert!(state.participants[0].mute);
        assert!(state.participants[0].deaf, "deaf no venía en el payload");
    }

    #[test]
    fn combines_partial_mute_flags_without_clearing_absent_ones() {
        assert_eq!(
            mute_flag(&json!({ "mute": false, "self_mute": true })),
            Some(true)
        );
        assert_eq!(mute_flag(&json!({ "mute": false })), None);
        assert_eq!(
            mute_flag(&json!({ "mute": false, "self_mute": false, "suppress": false })),
            Some(false)
        );
        assert_eq!(deaf_flag(&json!({ "deaf": false })), None);
        assert_eq!(
            deaf_flag(&json!({ "deaf": false, "self_deaf": false })),
            Some(false)
        );
    }

    #[test]
    fn ignores_garbage_without_panicking() {
        let mut state = VoiceState::default();
        for value in [
            json!(null),
            json!({}),
            json!({ "evt": "VOICE_STATE_CREATE", "data": {} }),
            json!({ "evt": "SPEAKING_START", "data": 42 }),
            json!({ "cmd": "GET_SELECTED_VOICE_CHANNEL", "data": { "voice_states": "nope" } }),
        ] {
            handle_payload(&value, &mut state);
        }
        assert!(state.snapshot().participants.is_empty());
    }
}
