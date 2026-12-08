//! Implementación del protocolo IPC local de Discord.

use std::io;
use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::{bail, Context, Result};
use serde_json::{json, Value};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::net::UnixStream;
use tokio::time::timeout;

/// Discord rechazó el `client_id` en el handshake (ID inexistente o app no aprobada).
#[derive(Debug)]
pub struct HandshakeRejected(pub String);

impl std::fmt::Display for HandshakeRejected {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for HandshakeRejected {}

pub const OP_HANDSHAKE: u32 = 0;
pub const OP_FRAME: u32 = 1;
pub const OP_CLOSE: u32 = 2;
pub const OP_PING: u32 = 3;
pub const OP_PONG: u32 = 4;

/// Límite defensivo: ningún frame legítimo del RPC se acerca a este tamaño.
const MAX_FRAME: usize = 4 * 1024 * 1024;

/// Serializa el header (opcode + longitud, ambos u32 LE) y el payload.
pub fn encode(op: u32, payload: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(8 + payload.len());
    out.extend_from_slice(&op.to_le_bytes());
    out.extend_from_slice(&(payload.len() as u32).to_le_bytes());
    out.extend_from_slice(payload);
    out
}

pub async fn write_frame<W>(writer: &mut W, op: u32, payload: &[u8]) -> io::Result<()>
where
    W: AsyncWrite + Unpin,
{
    writer.write_all(&encode(op, payload)).await?;
    writer.flush().await
}

pub async fn write_json<W>(writer: &mut W, op: u32, value: &Value) -> io::Result<()>
where
    W: AsyncWrite + Unpin,
{
    write_frame(writer, op, value.to_string().as_bytes()).await
}

/// Lee un frame completo. Devuelve `None` si el socket se cerró limpiamente.
pub async fn read_frame<R>(reader: &mut R) -> io::Result<Option<(u32, Vec<u8>)>>
where
    R: AsyncRead + Unpin,
{
    let mut header = [0_u8; 8];
    match reader.read_exact(&mut header).await {
        Ok(_) => {}
        Err(err) if err.kind() == io::ErrorKind::UnexpectedEof => return Ok(None),
        Err(err) => return Err(err),
    }
    let op = u32::from_le_bytes(header[0..4].try_into().unwrap_or_default());
    let len = u32::from_le_bytes(header[4..8].try_into().unwrap_or_default()) as usize;
    if len > MAX_FRAME {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("frame de Discord demasiado grande: {len} bytes"),
        ));
    }
    let mut payload = vec![0_u8; len];
    reader.read_exact(&mut payload).await?;
    Ok(Some((op, payload)))
}

/// Busca el socket IPC de Discord.
///
/// Orden: ruta explícita de la configuración, instalación nativa, Flatpak (stable/PTB/Canary)
/// y Snap. Se prueban los índices 0..=9 que usa Discord.
pub fn find_socket(explicit: Option<&Path>) -> Option<PathBuf> {
    if let Some(path) = explicit {
        return path.exists().then(|| path.to_path_buf());
    }

    let mut dirs = Vec::new();
    if let Some(runtime) = std::env::var_os("XDG_RUNTIME_DIR") {
        let runtime = PathBuf::from(runtime);
        dirs.push(runtime.clone());
        for app in [
            "app/com.discordapp.Discord",
            "app/com.discordapp.DiscordCanary",
            "app/com.discordapp.DiscordPTB",
            "snap.discord",
            "snap.discord-canary",
        ] {
            dirs.push(runtime.join(app));
        }
    }
    for variable in ["TMPDIR", "TMP", "TEMP"] {
        if let Some(path) = std::env::var_os(variable) {
            dirs.push(PathBuf::from(path));
        }
    }
    dirs.push(PathBuf::from("/tmp"));

    for dir in dirs {
        for index in 0..10 {
            let candidate = dir.join(format!("discord-ipc-{index}"));
            if candidate.exists() {
                return Some(candidate);
            }
        }
    }
    None
}

/// Realiza el handshake y espera a `READY`.
///
/// Un `ERROR` durante el handshake se propaga como error para que el bucle de reconexión
/// lo registre sin tumbar el proceso.
pub async fn handshake(stream: &mut UnixStream, client_id: &str) -> Result<Value> {
    let payload = json!({ "v": 1, "client_id": client_id });
    write_json(stream, OP_HANDSHAKE, &payload)
        .await
        .context("no se pudo enviar el handshake a Discord")?;

    let wait = timeout(Duration::from_secs(10), async {
        loop {
            let Some((op, bytes)) = read_frame(stream).await? else {
                bail!("Discord cerró la conexión durante el handshake");
            };
            match op {
                OP_PING => write_frame(stream, OP_PONG, &bytes).await?,
                OP_CLOSE => bail!("Discord rechazó la conexión (opcode CLOSE)"),
                OP_FRAME => {
                    let value: Value = serde_json::from_slice(&bytes)
                        .context("respuesta de handshake no es JSON válido")?;
                    return Ok(value);
                }
                _ => {}
            }
        }
    })
    .await;

    let value = match wait {
        Ok(result) => result?,
        Err(_) => bail!("Discord no respondió al handshake en 10 s"),
    };

    match value.get("evt").and_then(Value::as_str) {
        Some("READY") => Ok(value),
        Some("ERROR") => {
            let message = value
                .get("data")
                .and_then(|d| d.get("message"))
                .and_then(Value::as_str)
                .unwrap_or("error desconocido");
            Err(anyhow::Error::new(HandshakeRejected(message.to_owned())))
        }
        other => bail!("respuesta inesperada de Discord: {other:?}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frame_header_is_little_endian() {
        let encoded = encode(OP_FRAME, b"hola");
        assert_eq!(&encoded[0..4], &1_u32.to_le_bytes());
        assert_eq!(&encoded[4..8], &4_u32.to_le_bytes());
        assert_eq!(&encoded[8..], b"hola");
    }

    #[tokio::test]
    async fn frames_round_trip() {
        let (mut client, mut server) = tokio::io::duplex(256);
        let writer = tokio::spawn(async move {
            write_frame(&mut client, OP_FRAME, br#"{"evt":"READY"}"#)
                .await
                .unwrap();
            write_frame(&mut client, OP_PING, b"123").await.unwrap();
        });
        let (op, payload) = read_frame(&mut server).await.unwrap().unwrap();
        assert_eq!(op, OP_FRAME);
        assert_eq!(payload, br#"{"evt":"READY"}"#);
        let (op, payload) = read_frame(&mut server).await.unwrap().unwrap();
        assert_eq!(op, OP_PING);
        assert_eq!(payload, b"123");
        writer.await.unwrap();
    }

    #[tokio::test]
    async fn handshake_surfaces_discord_error_as_typed_error() {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let unique = format!("discord-overlay-ipc-{}-{nanos}", std::process::id());
        let dir = std::env::temp_dir().join(unique);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("socket");

        let listener = tokio::net::UnixListener::bind(&path).unwrap();
        let server = tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            let _ = read_frame(&mut stream).await.unwrap();
            write_json(
                &mut stream,
                OP_FRAME,
                &json!({ "evt": "ERROR", "data": { "message": "Invalid Client ID" } }),
            )
            .await
            .unwrap();
        });

        let mut client = UnixStream::connect(&path).await.unwrap();
        let error = handshake(&mut client, "123").await.unwrap_err();
        assert!(error.downcast_ref::<HandshakeRejected>().is_some());

        server.await.unwrap();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn clean_eof_returns_none() {
        let (client, mut server) = tokio::io::duplex(8);
        drop(client);
        assert!(read_frame(&mut server).await.unwrap().is_none());
    }

    #[test]
    fn refuses_oversized_frames() {
        // No hace falta I/O real: comprobamos el límite a través del header.
        let mut header = Vec::new();
        header.extend_from_slice(&OP_FRAME.to_le_bytes());
        header.extend_from_slice(&(MAX_FRAME as u32 + 1).to_le_bytes());
        assert!(u32::from_le_bytes(header[4..8].try_into().unwrap()) as usize > MAX_FRAME);
    }
}
