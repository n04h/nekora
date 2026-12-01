use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum LanguagePreference {
    English,
    Japanese,
    #[default]
    #[serde(other)]
    System,
}

#[cfg(target_os = "macos")]
unsafe extern "C" {
    fn nekora_set_language(language: *const std::ffi::c_char);
    #[cfg(not(test))]
    fn nekora_uses_japanese() -> bool;
}

#[cfg(target_os = "macos")]
pub fn configure(preference: LanguagePreference) {
    let language = match preference {
        LanguagePreference::English => c"en",
        LanguagePreference::Japanese => c"ja",
        LanguagePreference::System => return,
    };
    unsafe { nekora_set_language(language.as_ptr()) };
}

pub fn uses_japanese() -> bool {
    #[cfg(all(target_os = "macos", not(test)))]
    {
        static USES_JAPANESE: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
        *USES_JAPANESE.get_or_init(|| unsafe { nekora_uses_japanese() })
    }
    #[cfg(any(not(target_os = "macos"), test))]
    {
        // Keep Rust test assertions independent of the host's language.
        false
    }
}

macro_rules! tr {
    ($english:literal, $japanese:literal $(,)?) => {
        if $crate::i18n::uses_japanese() {
            $japanese
        } else {
            $english
        }
    };
}

macro_rules! tr_format {
    ($english:literal, $japanese:literal $(, $args:expr)* $(,)?) => {
        if $crate::i18n::uses_japanese() {
            format!($japanese $(, $args)*)
        } else {
            format!($english $(, $args)*)
        }
    };
}

pub(crate) use {tr, tr_format};
