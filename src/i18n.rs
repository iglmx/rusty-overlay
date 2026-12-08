//! Localización mínima (inglés/español) sin dependencias externas.
//!
//! El idioma base es inglés. Si el locale del sistema empieza por `es`, se usa
//! español. La configuración (`[ui] language`) puede forzarlo con `en`, `es` o
//! `auto`.

use std::sync::atomic::{AtomicU8, Ordering};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Lang {
    English,
    Spanish,
}

static CURRENT: AtomicU8 = AtomicU8::new(0);

/// Devuelve el idioma configurado por el locale del sistema.
pub fn detect_from_env() -> Lang {
    for key in ["LC_ALL", "LC_MESSAGES", "LANGUAGE", "LANG"] {
        let Some(value) = std::env::var_os(key) else {
            continue;
        };
        let value = value.to_string_lossy();
        let first = value.split(':').next().unwrap_or("");
        if first.to_ascii_lowercase().starts_with("es") {
            return Lang::Spanish;
        }
        if !first.is_empty() {
            return Lang::English;
        }
    }
    Lang::English
}

/// Resuelve una preferencia (`auto`, `en`, `es`, `english`, `spanish`).
pub fn from_preference(preference: &str) -> Lang {
    match preference.trim().to_ascii_lowercase().as_str() {
        "es" | "spa" | "spanish" | "español" => Lang::Spanish,
        "en" | "eng" | "english" | "inglés" => Lang::English,
        _ => detect_from_env(),
    }
}

pub fn set(lang: Lang) {
    CURRENT.store(
        match lang {
            Lang::English => 0,
            Lang::Spanish => 1,
        },
        Ordering::Relaxed,
    );
}

pub fn current() -> Lang {
    if CURRENT.load(Ordering::Relaxed) == 1 {
        Lang::Spanish
    } else {
        Lang::English
    }
}

pub fn init(preference: &str) -> Lang {
    let lang = from_preference(preference);
    set(lang);
    lang
}

/// Elige el texto según el idioma activo.
pub fn t<'a>(english: &'a str, spanish: &'a str) -> &'a str {
    if current() == Lang::Spanish {
        spanish
    } else {
        english
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preferences_resolve() {
        assert_eq!(from_preference("en"), Lang::English);
        assert_eq!(from_preference("english"), Lang::English);
        assert_eq!(from_preference("es"), Lang::Spanish);
        assert_eq!(from_preference("español"), Lang::Spanish);
        assert_eq!(from_preference("spanish"), Lang::Spanish);
    }

    #[test]
    fn texts_switch() {
        let previous = current();
        set(Lang::English);
        assert_eq!(t("Hello", "Hola"), "Hello");
        set(Lang::Spanish);
        assert_eq!(t("Hello", "Hola"), "Hola");
        set(previous);
    }
}
