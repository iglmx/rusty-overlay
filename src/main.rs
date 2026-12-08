#![forbid(unsafe_code)]

use std::path::PathBuf;
use std::time::Duration;

use anyhow::{bail, Context, Result};

use discord_overlay_rs::avatar;
use discord_overlay_rs::config::{self, Config};
use discord_overlay_rs::control;
use discord_overlay_rs::discord;
use discord_overlay_rs::i18n;
use discord_overlay_rs::overlay;
use discord_overlay_rs::tray;

const AVATAR_TIMEOUT: Duration = Duration::from_secs(8);

fn main() -> Result<()> {
    env_logger::Builder::from_env(
        env_logger::Env::default().default_filter_or("warn,discord_overlay_rs=info"),
    )
    .init();
    i18n::init("auto");

    let cli = parse_args()?;

    match cli.mode {
        Mode::Configure => {
            let path = control::settings_config_path(cli.path.as_deref());
            #[cfg(feature = "gui")]
            {
                return discord_overlay_rs::settings::run(path);
            }
            #[cfg(not(feature = "gui"))]
            {
                let _ = path;
                bail!(
                    "this binary was built without the GUI; rebuild with `--features gui` \
                     (or without --no-default-features)"
                );
            }
        }
        Mode::Command(command) => {
            control::send(command)?;
            return Ok(());
        }
        Mode::Run => {}
    }

    let config_path = cli.path.clone().unwrap_or_else(config::resolve_config_path);

    let config = if config_path.exists() {
        Config::load(&config_path).with_context(|| {
            format!(
                "configuración inválida en {} (mira config.example.toml)",
                config_path.display()
            )
        })?
    } else if cli.explicit_config {
        bail!(
            "no existe el archivo de configuración {}",
            config_path.display()
        );
    } else {
        log::info!(
            "no hay {}; usando StreamKit por defecto (sin registrar una app de Discord)",
            config_path.display()
        );
        let mut config = Config::default();
        config.sanitize();
        config
    };
    config.validate_client_id()?;
    i18n::init(&config.ui.language);

    let (event_tx, event_rx) = calloop::channel::channel();
    let (avatar_tx, avatar_rx) = tokio::sync::mpsc::unbounded_channel();

    // Socket de control: recarga, mostrar/ocultar y salir desde GUI/bandeja/CLI.
    // También hace de bloqueo de instancia única.
    let _control = control::spawn(event_tx.clone(), &config_path)?;

    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .thread_name("discord-overlay")
        .build()
        .context("no se pudo crear el runtime de Tokio")?;

    runtime.spawn(discord::run(config.discord.clone(), event_tx.clone()));
    runtime.spawn(avatar::run(avatar_rx, event_tx.clone(), AVATAR_TIMEOUT));

    let tray_handle = match runtime.block_on(tray::spawn(event_tx.clone())) {
        Ok(handle) => Some(handle),
        Err(error) => {
            log::warn!("sin icono de bandeja: {error:#}");
            None
        }
    };

    let result = overlay::run(config, config_path, event_rx, avatar_tx);
    if let Some(tray) = tray_handle {
        runtime.block_on(tray.shutdown());
    }
    runtime.shutdown_timeout(Duration::from_millis(500));
    result
}

#[derive(Debug, Clone)]
enum Mode {
    Run,
    Configure,
    Command(&'static str),
}

struct Cli {
    path: Option<PathBuf>,
    explicit_config: bool,
    mode: Mode,
}

fn parse_args() -> Result<Cli> {
    let mut args = std::env::args().skip(1);
    let mut path = None;
    let mut explicit_config = false;
    let mut mode = Mode::Run;

    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--config" | "-c" => {
                path = Some(PathBuf::from(
                    args.next().context("--config requiere una ruta")?,
                ));
                explicit_config = true;
            }
            "--configure" => mode = Mode::Configure,
            "--toggle" => mode = Mode::Command("toggle"),
            "--show" => mode = Mode::Command("show"),
            "--hide" => mode = Mode::Command("hide"),
            "--reload" => mode = Mode::Command("reload"),
            "--quit" => mode = Mode::Command("quit"),
            "--help" | "-h" => {
                print_help();
                std::process::exit(0);
            }
            "--version" | "-V" => {
                println!("discord-overlay-rs {}", env!("CARGO_PKG_VERSION"));
                std::process::exit(0);
            }
            other if other.starts_with('-') => {
                bail!(
                    "{}: {other}",
                    i18n::t(
                        "unknown option (use --help)",
                        "opción desconocida (usa --help)"
                    )
                );
            }
            other => {
                path = Some(PathBuf::from(other));
                explicit_config = true;
            }
        }
    }

    Ok(Cli {
        path,
        explicit_config,
        mode,
    })
}

fn print_help() {
    let version = env!("CARGO_PKG_VERSION");
    if i18n::current() == i18n::Lang::Spanish {
        println!(
            "discord-overlay-rs {version}\n\n\
             Uso:\n  \
               discord-overlay-rs [--config RUTA]              Inicia el overlay\n  \
               discord-overlay-rs --configure [--config RUTA]  Abre la configuración\n  \
               discord-overlay-rs --toggle|--show|--hide|--reload|--quit\n\n\
             Sin config.toml usa la aplicación pública de StreamKit: no hace falta\n\
             registrar una aplicación de Discord.\n\n\
             Opciones:\n  \
               -c, --config RUTA  Archivo TOML de configuración\n  \
               --configure        Abre la ventana de configuración\n  \
               --toggle           Muestra u oculta el overlay en ejecución\n  \
               --show/--hide      Muestra u oculta el overlay\n  \
               --reload           Recarga config.toml en la instancia en ejecución\n  \
               --quit             Cierra la instancia en ejecución\n  \
               -h, --help         Muestra esta ayuda\n  \
               -V, --version      Muestra la versión"
        );
    } else {
        println!(
            "discord-overlay-rs {version}\n\n\
             Usage:\n  \
               discord-overlay-rs [--config PATH]              Start the overlay\n  \
               discord-overlay-rs --configure [--config PATH]  Open the settings window\n  \
               discord-overlay-rs --toggle|--show|--hide|--reload|--quit\n\n\
             Without config.toml it uses the public StreamKit app: no Discord\n\
             application registration is required.\n\n\
             Options:\n  \
               -c, --config PATH  TOML configuration file\n  \
               --configure        Open the settings window\n  \
               --toggle           Show or hide the running overlay\n  \
               --show/--hide      Show or hide the overlay\n  \
               --reload           Reload config.toml in the running instance\n  \
               --quit             Quit the running instance\n  \
               -h, --help         Show this help\n  \
               -V, --version      Show the version"
        );
    }
}
