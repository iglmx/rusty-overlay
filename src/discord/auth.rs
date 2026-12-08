//! Autenticación OAuth contra Discord y caché segura del token.
//!
//! Por defecto se usa la aplicación pública de StreamKit, que Discord ya tiene
//! autorizada para `rpc` y `rpc.voice.read`: instalar y autorizar una vez, sin
//! registrar una aplicación propia. Si el usuario configura su propio `client_id`
//! se usa el flujo OAuth2 con PKCE contra `discord.com`.

use std::fmt;
use std::io::Write;
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use anyhow::{bail, Context, Result};
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};

use super::ipc;
use crate::config::DiscordConfig;

pub const OAUTH_TOKEN_URL: &str = "https://discord.com/api/oauth2/token";
pub const STREAMKIT_TOKEN_URL: &str = "https://streamkit.discord.com/overlay/token";
pub const SCOPES_STREAMKIT: &[&str] = &["rpc", "rpc.voice.read"];
pub const SCOPES_APP: &[&str] = &["rpc", "rpc.voice.read", "identify"];
const STREAMKIT_USER_AGENT: &str = "Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 \
    (KHTML, like Gecko) Chrome/140.0.0.0 Safari/537.36";

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CachedToken {
    pub access_token: String,
    #[serde(default)]
    pub refresh_token: Option<String>,
    pub expires_at: u64,
    /// Application ID con la que se emitió; evita reutilizar un token de otra app.
    #[serde(default)]
    pub client_id: Option<String>,
}

impl CachedToken {
    pub fn is_fresh(&self) -> bool {
        now_unix().saturating_add(30) < self.expires_at
    }

    pub fn belongs_to(&self, client_id: &str) -> bool {
        self.client_id
            .as_deref()
            .map_or(true, |cached| cached == client_id)
    }
}

/// Error fatal: reintentar no sirve hasta que el usuario cambie algo en el portal.
#[derive(Debug)]
pub struct FatalTokenExchange(pub String);

impl fmt::Display for FatalTokenExchange {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for FatalTokenExchange {}

/// El refresh token caducó o fue revocado: hay que volver a AUTHORIZE.
#[derive(Debug)]
pub struct RefreshRejected(pub String);

impl fmt::Display for RefreshRejected {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for RefreshRejected {}

pub fn now_unix() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_secs())
        .unwrap_or(0)
}

/// Ruta por defecto del token: `$XDG_CACHE_HOME/discord-overlay-rs/token.json`.
pub fn token_path(config: &DiscordConfig) -> PathBuf {
    if let Some(path) = &config.token_path {
        return path.clone();
    }
    let base = std::env::var_os("XDG_CACHE_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".cache")))
        .unwrap_or_else(|| PathBuf::from("/tmp"));
    base.join("discord-overlay-rs").join("token.json")
}

pub fn load_token(path: &Path) -> Option<CachedToken> {
    let raw = match std::fs::read_to_string(path) {
        Ok(raw) => raw,
        Err(error) => {
            log::debug!("sin token OAuth cacheado en {}: {error}", path.display());
            return None;
        }
    };
    match serde_json::from_str(&raw) {
        Ok(token) => Some(token),
        Err(error) => {
            log::warn!("token OAuth inválido en {}: {error}", path.display());
            None
        }
    }
}

pub fn store_token(path: &Path, token: &CachedToken) -> Result<()> {
    if let Some(parent) = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
    {
        if !parent.exists() {
            std::fs::create_dir_all(parent)
                .with_context(|| format!("no se pudo crear {}", parent.display()))?;
            let _ = std::fs::set_permissions(parent, std::fs::Permissions::from_mode(0o700));
        }
    }

    let temporary = path.with_extension("json.tmp");
    let result = (|| -> Result<()> {
        let mut file = std::fs::OpenOptions::new()
            .create(true)
            .truncate(true)
            .write(true)
            .mode(0o600)
            .open(&temporary)
            .with_context(|| format!("no se pudo escribir {}", temporary.display()))?;
        // `.mode()` solo se aplica al crear; si quedó un temporal de un fallo
        // anterior, lo endurecemos explícitamente.
        let _ = std::fs::set_permissions(&temporary, std::fs::Permissions::from_mode(0o600));
        serde_json::to_writer(&mut file, token).context("no se pudo serializar el token")?;
        file.flush().context("no se pudo volcar el token a disco")?;
        file.sync_all().ok();
        std::fs::rename(&temporary, path)
            .with_context(|| format!("no se pudo mover el token a {}", path.display()))?;
        Ok(())
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(&temporary);
    }
    result
}

/// Genera `(code_verifier, code_challenge)` para PKCE S256.
pub fn pkce_pair() -> Result<(String, String)> {
    let mut bytes = [0_u8; 32];
    getrandom::getrandom(&mut bytes)
        .map_err(|error| anyhow::anyhow!("no hay entropía del sistema para PKCE: {error}"))?;
    let verifier = URL_SAFE_NO_PAD.encode(bytes);
    let digest = Sha256::digest(verifier.as_bytes());
    let challenge = URL_SAFE_NO_PAD.encode(digest);
    Ok((verifier, challenge))
}

pub fn random_state() -> Result<String> {
    let mut bytes = [0_u8; 24];
    getrandom::getrandom(&mut bytes).map_err(|error| {
        anyhow::anyhow!("no hay entropía del sistema para el state OAuth: {error}")
    })?;
    Ok(URL_SAFE_NO_PAD.encode(bytes))
}

/// Intercambia el código de AUTHORIZE por un access token (PKCE, sin secreto).
pub fn exchange_code(
    config: &DiscordConfig,
    client_id: &str,
    code: &str,
    verifier: &str,
) -> Result<CachedToken> {
    let form = [
        ("client_id", client_id),
        ("grant_type", "authorization_code"),
        ("code", code),
        ("redirect_uri", config.redirect_uri.as_str()),
        ("code_verifier", verifier),
    ];
    post_token(&form, None, client_id)
}

/// Intercambia el código de AUTHORIZE usando el servicio público de StreamKit.
///
/// No requiere PKCE ni registrar una aplicación: StreamKit hace de intermediario
/// OAuth con su propia Application ID, ya autorizada por Discord.
pub fn exchange_streamkit(code: &str, client_id: &str) -> Result<CachedToken> {
    let endpoint = std::env::var("DISCORD_OVERLAY_STREAMKIT_TOKEN_URL")
        .unwrap_or_else(|_| STREAMKIT_TOKEN_URL.to_owned());
    let agent = ureq::AgentBuilder::new()
        .timeout(Duration::from_secs(20))
        .user_agent(STREAMKIT_USER_AGENT)
        .build();
    // Cloudflare delante de streamkit.discord.com exige estos headers de navegador.
    let body = serde_json::json!({ "code": code }).to_string();
    let response = match agent
        .post(&endpoint)
        .set("Origin", "https://streamkit.discord.com")
        .set("Referer", "https://streamkit.discord.com/overlay")
        .set("Accept", "application/json")
        .set("Content-Type", "application/json")
        .send_string(&body)
    {
        Ok(response) => response,
        Err(ureq::Error::Status(code, response)) => {
            let body = response.into_string().unwrap_or_default();
            bail!(
                "StreamKit rechazó el código de autorización (HTTP {code}): {}",
                body.chars().take(300).collect::<String>()
            );
        }
        Err(error) => return Err(error).context("no se pudo contactar con StreamKit"),
    };

    let body = response
        .into_string()
        .context("respuesta de StreamKit ilegible")?;
    let value: Value = match serde_json::from_str(&body) {
        Ok(value) => value,
        Err(error) => {
            bail!(
                "respuesta de StreamKit no es JSON ({error}): {}",
                body.chars().take(300).collect::<String>()
            );
        }
    };
    let access_token = value
        .get("access_token")
        .and_then(Value::as_str)
        .filter(|token| !token.is_empty())
        .context(
            "StreamKit no devolvió access_token (el código caduca en ~1 minuto; \
             acepta el diálogo de Discord enseguida)",
        )?
        .to_owned();
    let refresh = value
        .get("refresh_token")
        .and_then(Value::as_str)
        .filter(|token| !token.is_empty())
        .map(str::to_owned);
    let expires_in = value
        .get("expires_in")
        .and_then(Value::as_u64)
        .unwrap_or(7 * 24 * 3600);

    Ok(CachedToken {
        access_token,
        refresh_token: refresh,
        expires_at: now_unix().saturating_add(expires_in),
        client_id: Some(client_id.to_owned()),
    })
}

pub fn refresh_token(
    _config: &DiscordConfig,
    client_id: &str,
    refresh_token: &str,
) -> Result<CachedToken> {
    let form = [
        ("client_id", client_id),
        ("grant_type", "refresh_token"),
        ("refresh_token", refresh_token),
    ];
    post_token(&form, Some(refresh_token), client_id)
}

fn post_token(
    form: &[(&str, &str)],
    previous_refresh: Option<&str>,
    client_id: &str,
) -> Result<CachedToken> {
    let endpoint = std::env::var("DISCORD_OVERLAY_OAUTH_TOKEN_URL")
        .unwrap_or_else(|_| OAUTH_TOKEN_URL.to_owned());
    let agent = ureq::AgentBuilder::new()
        .timeout(Duration::from_secs(20))
        .user_agent(concat!("discord-overlay-rs/", env!("CARGO_PKG_VERSION")))
        .build();

    let response = match agent.post(&endpoint).send_form(form) {
        Ok(response) => response,
        Err(ureq::Error::Status(code, response)) => {
            let body = response.into_string().unwrap_or_default();
            let detail = token_error_message(&body);
            let message = format!("Discord rechazó el token OAuth (HTTP {code}): {detail}");
            if previous_refresh.is_some() && body.contains("invalid_grant") {
                return Err(anyhow::Error::new(RefreshRejected(message)));
            }
            if (400..500).contains(&code) && code != 429 {
                return Err(anyhow::Error::new(FatalTokenExchange(message)));
            }
            bail!("{message}");
        }
        Err(error) => return Err(error).context("no se pudo contactar con el endpoint OAuth"),
    };

    let body = response.into_string().context("respuesta OAuth ilegible")?;
    let value: Value =
        serde_json::from_str(&body).context("respuesta del endpoint OAuth no es JSON")?;
    let access_token = value
        .get("access_token")
        .and_then(Value::as_str)
        .filter(|token| !token.is_empty())
        .context("la respuesta OAuth no incluye access_token")?
        .to_owned();
    let refresh = value
        .get("refresh_token")
        .and_then(Value::as_str)
        .filter(|token| !token.is_empty())
        .map(str::to_owned)
        .or_else(|| previous_refresh.map(str::to_owned));
    let expires_in = value
        .get("expires_in")
        .and_then(Value::as_u64)
        .unwrap_or(3600);

    Ok(CachedToken {
        access_token,
        refresh_token: refresh,
        expires_at: now_unix().saturating_add(expires_in),
        client_id: Some(client_id.to_owned()),
    })
}

fn token_error_message(body: &str) -> String {
    serde_json::from_str::<Value>(body)
        .ok()
        .map(|value| {
            let error = value
                .get("error")
                .and_then(Value::as_str)
                .unwrap_or("error");
            let description = value
                .get("error_description")
                .and_then(Value::as_str)
                .unwrap_or("");
            format!("{error}: {description}")
        })
        .unwrap_or_else(|| body.chars().take(300).collect())
}

/// El servidor rechazó explícitamente el access token; no es un fallo de red.
#[derive(Debug)]
pub struct AuthRejected(pub String);

impl fmt::Display for AuthRejected {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for AuthRejected {}

/// Envía AUTHENTICATE y verifica que Discord no responda con ERROR.
pub async fn authenticate(
    stream: &mut tokio::net::UnixStream,
    access_token: &str,
) -> Result<Value> {
    let payload = serde_json::json!({
        "cmd": "AUTHENTICATE",
        "args": { "access_token": access_token },
        "nonce": format!("auth-{}", random_state()?),
    });
    let value = command(stream, &payload, Duration::from_secs(20)).await?;
    if value.get("evt").and_then(Value::as_str) == Some("ERROR") {
        let message = value
            .get("data")
            .and_then(|data| data.get("message"))
            .and_then(Value::as_str)
            .unwrap_or("token rechazado");
        return Err(anyhow::Error::new(AuthRejected(format!(
            "AUTHENTICATE falló: {message}"
        ))));
    }
    Ok(value)
}

/// Envía un comando y espera la respuesta con el mismo `nonce`, respondiendo PINGs.
pub async fn command(
    stream: &mut tokio::net::UnixStream,
    payload: &Value,
    wait: Duration,
) -> Result<Value> {
    let nonce = payload
        .get("nonce")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned();
    ipc::write_json(stream, ipc::OP_FRAME, payload)
        .await
        .context("no se pudo enviar el comando a Discord")?;

    let deadline = tokio::time::Instant::now() + wait;
    loop {
        let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
        if remaining.is_zero() {
            bail!("Discord no respondió al comando en {wait:?}");
        }
        let frame = tokio::time::timeout(remaining, ipc::read_frame(stream))
            .await
            .context("timeout esperando respuesta de Discord")??;
        let Some((op, bytes)) = frame else {
            bail!("Discord cerró la conexión");
        };
        match op {
            ipc::OP_PING => ipc::write_frame(stream, ipc::OP_PONG, &bytes).await?,
            ipc::OP_CLOSE => bail!("Discord pidió cerrar la conexión"),
            ipc::OP_FRAME => {
                let value: Value = serde_json::from_slice(&bytes)
                    .context("respuesta de Discord no es JSON válido")?;
                if value.get("nonce").and_then(Value::as_str) == Some(nonce.as_str()) {
                    return Ok(value);
                }
                log::trace!("frame ignorado esperando {nonce}: {value}");
            }
            other => log::debug!("opcode inesperado durante comando: {other}"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::STREAMKIT_CLIENT_ID;

    #[test]
    fn pkce_pair_is_rfc7636_compliant() {
        let (verifier, challenge) = pkce_pair().unwrap();
        assert!((43..=128).contains(&verifier.len()));
        assert!(verifier
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_'));
        assert_eq!(challenge.len(), 43, "SHA-256 en base64url sin padding");
        assert!(!challenge.contains('='));

        // El challenge debe ser el SHA-256 del verifier.
        let digest = Sha256::digest(verifier.as_bytes());
        assert_eq!(challenge, URL_SAFE_NO_PAD.encode(digest));
        assert_ne!(pkce_pair().unwrap().0, verifier);
    }

    #[test]
    fn token_cache_round_trips_with_owner_only_permissions() {
        let unique = format!(
            "discord-overlay-rs-test-{}-{}.json",
            std::process::id(),
            now_unix()
        );
        let dir = std::env::temp_dir().join(unique);
        let path = dir.join("token.json");
        let token = CachedToken {
            access_token: "abc".to_owned(),
            refresh_token: Some("def".to_owned()),
            expires_at: now_unix() + 3600,
            client_id: Some(STREAMKIT_CLIENT_ID.to_owned()),
        };
        store_token(&path, &token).unwrap();

        let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
        let dir_mode = std::fs::metadata(&dir).unwrap().permissions().mode() & 0o777;
        assert_eq!(dir_mode, 0o700);

        let loaded = load_token(&path).unwrap();
        assert_eq!(loaded.access_token, "abc");
        assert_eq!(loaded.refresh_token.as_deref(), Some("def"));
        assert!(loaded.is_fresh());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn does_not_chmod_existing_directories() {
        let unique = format!(
            "discord-overlay-rs-existing-{}-{}",
            std::process::id(),
            now_unix()
        );
        let dir = std::env::temp_dir().join(unique);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o755)).unwrap();
        let path = dir.join("token.json");
        let token = CachedToken {
            access_token: "abc".to_owned(),
            refresh_token: None,
            expires_at: now_unix() + 60,
            client_id: None,
        };
        store_token(&path, &token).unwrap();
        let mode = std::fs::metadata(&dir).unwrap().permissions().mode() & 0o777;
        assert_eq!(
            mode, 0o755,
            "un directorio existente no debe cambiar de permisos"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn expired_token_is_not_fresh() {
        let token = CachedToken {
            access_token: "x".to_owned(),
            refresh_token: None,
            expires_at: now_unix().saturating_sub(10),
            client_id: None,
        };
        assert!(!token.is_fresh());
        assert!(token.belongs_to("anything"));

        let token = CachedToken {
            client_id: Some("app-a".to_owned()),
            ..token
        };
        assert!(token.belongs_to("app-a"));
        assert!(!token.belongs_to("app-b"));
    }
}
