//! Socket de control local para hablar con una instancia del overlay.
//!
//! Permite recargar la configuración, mostrar/ocultar o salir desde la GUI, el icono
//! de bandeja o comandos (`discord-overlay-rs --toggle`, etc.) sin usar señales.

use std::io::{Read, Write};
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::Duration;

use anyhow::{bail, Context, Result};
use calloop::channel::Sender;

use crate::discord::{AppEvent, ControlCommand};

static SETTINGS_OPEN: AtomicBool = AtomicBool::new(false);

fn runtime_dir() -> PathBuf {
    if let Some(runtime) = std::env::var_os("XDG_RUNTIME_DIR") {
        return PathBuf::from(runtime).join("discord-overlay-rs");
    }
    let user = std::env::var("USER").unwrap_or_else(|_| "user".to_owned());
    std::env::temp_dir().join(format!("discord-overlay-rs-{user}"))
}

pub fn socket_path() -> PathBuf {
    runtime_dir().join("control.sock")
}

/// Archivo donde la instancia en ejecución publica la ruta de su `config.toml`,
/// para que la GUI edite exactamente el mismo archivo.
pub fn config_pointer_path() -> PathBuf {
    runtime_dir().join("config-path")
}

/// Servidor en segundo plano. Al soltarse elimina el socket y el puntero.
pub struct Server {
    socket: PathBuf,
    pointer: PathBuf,
}

impl Drop for Server {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.socket);
        let _ = std::fs::remove_file(&self.pointer);
    }
}

pub fn spawn(events: Sender<AppEvent>, config_path: &Path) -> Result<Server> {
    let directory = runtime_dir();
    if !directory.exists() {
        std::fs::create_dir_all(&directory)
            .with_context(|| format!("no se pudo crear {}", directory.display()))?;
        let _ = std::fs::set_permissions(&directory, std::fs::Permissions::from_mode(0o700));
    }
    spawn_at(socket_path(), config_pointer_path(), events, config_path)
}

fn spawn_at(
    socket: PathBuf,
    pointer: PathBuf,
    events: Sender<AppEvent>,
    config_path: &Path,
) -> Result<Server> {
    if socket.exists() {
        // Si alguien acepta la conexión, hay otra instancia viva.
        if UnixStream::connect(&socket).is_ok() {
            bail!("ya hay otra instancia de discord-overlay-rs en ejecución");
        }
        let _ = std::fs::remove_file(&socket);
    }

    let listener = UnixListener::bind(&socket)
        .with_context(|| format!("no se pudo crear el socket {}", socket.display()))?;
    let _ = std::fs::set_permissions(&socket, std::fs::Permissions::from_mode(0o600));

    let absolute_config = std::fs::canonicalize(config_path).unwrap_or_else(|_| {
        std::env::current_dir()
            .map(|cwd| cwd.join(config_path))
            .unwrap_or_else(|_| config_path.to_path_buf())
    });
    if let Err(error) = write_private(&pointer, absolute_config.to_string_lossy().as_bytes()) {
        log::warn!("no se pudo publicar la ruta de configuración: {error:#}");
    }

    thread::Builder::new()
        .name("control-socket".to_owned())
        .spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else {
                    continue;
                };
                let _ = stream.set_read_timeout(Some(Duration::from_secs(1)));
                let mut buffer = [0_u8; 64];
                let Ok(read) = stream.read(&mut buffer) else {
                    continue;
                };
                let command = String::from_utf8_lossy(&buffer[..read]);
                let event = match command.trim() {
                    "reload" => Some(AppEvent::Control(ControlCommand::Reload)),
                    "toggle" => Some(AppEvent::Control(ControlCommand::ToggleVisibility)),
                    "show" => Some(AppEvent::Control(ControlCommand::Show)),
                    "hide" => Some(AppEvent::Control(ControlCommand::Hide)),
                    "quit" => Some(AppEvent::Control(ControlCommand::Quit)),
                    other if !other.is_empty() => {
                        log::debug!("comando de control desconocido: {other:?}");
                        None
                    }
                    _ => None,
                };
                if let Some(event) = event {
                    if events.send(event).is_err() {
                        break;
                    }
                }
            }
        })
        .context("no se pudo lanzar el hilo del socket de control")?;

    Ok(Server { socket, pointer })
}

fn write_private(path: &Path, bytes: &[u8]) -> Result<()> {
    let mut file = std::fs::OpenOptions::new()
        .create(true)
        .truncate(true)
        .write(true)
        .mode(0o600)
        .open(path)
        .with_context(|| format!("no se pudo escribir {}", path.display()))?;
    file.write_all(bytes)?;
    file.flush()?;
    Ok(())
}

/// Envía un comando a la instancia en ejecución.
pub fn send(command: &str) -> Result<()> {
    let socket = socket_path();
    let mut stream = UnixStream::connect(&socket).with_context(|| {
        format!(
            "no hay ninguna instancia de discord-overlay-rs en ejecución ({})",
            socket.display()
        )
    })?;
    stream.write_all(command.as_bytes())?;
    stream.write_all(b"\n")?;
    stream.flush()?;
    Ok(())
}

pub fn running_config_path() -> Option<PathBuf> {
    // Solo es válido si el socket responde; un puntero de una instancia que
    // murió sin limpiar no debe confundir a la GUI.
    UnixStream::connect(socket_path()).ok()?;
    let raw = std::fs::read(config_pointer_path()).ok()?;
    let text = String::from_utf8(raw).ok()?;
    let path = PathBuf::from(text.trim());
    (!path.as_os_str().is_empty()).then_some(path)
}

/// Configuración que debe editar la GUI: la de la instancia en ejecución, la
/// indicada por `--config` o la estándar.
pub fn settings_config_path(explicit: Option<&Path>) -> PathBuf {
    if let Some(path) = explicit {
        return path.to_path_buf();
    }
    running_config_path().unwrap_or_else(crate::config::resolve_config_path)
}

/// Abre la ventana de configuración como un proceso más del mismo ejecutable.
pub fn open_settings(config_path: Option<&Path>) -> Result<()> {
    if SETTINGS_OPEN.swap(true, Ordering::SeqCst) {
        log::debug!("la ventana de configuración ya se está abriendo");
        return Ok(());
    }

    let current = relaunch_target()?;
    let mut command = std::process::Command::new(current);
    command.arg("--configure");
    if let Some(path) = config_path {
        command.arg("--config").arg(path);
    }

    match command.spawn() {
        Ok(mut child) => {
            thread::Builder::new()
                .name("settings-wait".to_owned())
                .spawn(move || {
                    let _ = child.wait();
                    settings_closed();
                })
                .ok();
            Ok(())
        }
        Err(error) => {
            SETTINGS_OPEN.store(false, Ordering::SeqCst);
            Err(error).context("no se pudo abrir la ventana de configuración")
        }
    }
}

/// Marca que la GUI ya se cerró, para permitir abrirla de nuevo desde la bandeja.
pub fn settings_closed() {
    SETTINGS_OPEN.store(false, Ordering::SeqCst);
}

/// Ejecutable que hay que relanzar para abrir la GUI. Dentro de una AppImage es
/// la propia AppImage (`$APPIMAGE`), no el binario interno montado en solo lectura.
fn relaunch_target() -> Result<PathBuf> {
    let appimage = std::env::var_os("APPIMAGE").map(PathBuf::from);
    let current = std::env::current_exe().context("no se pudo localizar el ejecutable")?;
    Ok(relaunch_target_from(appimage, current))
}

fn relaunch_target_from(appimage: Option<PathBuf>, current_exe: PathBuf) -> PathBuf {
    match appimage.filter(|path| !path.as_os_str().is_empty()) {
        Some(path) => path,
        None => current_exe,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc::TryRecvError;
    use std::time::Instant;

    #[test]
    fn control_socket_delivers_commands_and_cleans_up() {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let directory = std::env::temp_dir().join(format!(
            "discord-overlay-control-{}-{nanos}",
            std::process::id()
        ));
        std::fs::create_dir_all(&directory).unwrap();
        let socket = directory.join("control.sock");
        let pointer = directory.join("config-path");
        let config = directory.join("config.toml");
        std::fs::write(&config, "").unwrap();

        let (sender, receiver) = calloop::channel::channel();
        let server = spawn_at(socket.clone(), pointer.clone(), sender, &config).unwrap();
        assert!(pointer.exists());
        assert_eq!(
            std::fs::read_to_string(&pointer).unwrap().trim(),
            std::fs::canonicalize(&config).unwrap().to_string_lossy()
        );

        let mut client = UnixStream::connect(&socket).unwrap();
        client.write_all(b"reload\n").unwrap();
        client.flush().unwrap();

        let deadline = Instant::now() + Duration::from_secs(2);
        let event = loop {
            match receiver.try_recv() {
                Ok(event) => break event,
                Err(TryRecvError::Empty) if Instant::now() < deadline => {
                    thread::sleep(Duration::from_millis(10));
                }
                Err(error) => panic!("no llegó el comando: {error}"),
            }
        };
        assert!(matches!(event, AppEvent::Control(ControlCommand::Reload)));

        drop(server);
        assert!(!socket.exists());
        assert!(!pointer.exists());
        let _ = std::fs::remove_dir_all(&directory);
    }

    #[test]
    fn relaunches_the_appimage_when_running_from_one() {
        let exe = PathBuf::from("/usr/bin/discord-overlay-rs");
        let appimage = PathBuf::from("/home/you/Apps/Rusty_Overlay-0.2.0-x86_64.AppImage");
        assert_eq!(
            relaunch_target_from(Some(appimage.clone()), exe.clone()),
            appimage
        );
        assert_eq!(relaunch_target_from(None, exe.clone()), exe);
        assert_eq!(relaunch_target_from(Some(PathBuf::new()), exe.clone()), exe);
    }
}
