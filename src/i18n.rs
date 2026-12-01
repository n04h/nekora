#[cfg(all(target_os = "macos", not(test)))]
unsafe extern "C" {
    fn nekora_uses_japanese() -> bool;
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
