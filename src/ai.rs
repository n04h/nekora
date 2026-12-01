use crate::i18n::tr;

pub fn keychain_error() -> &'static str {
    tr!(
        "Could not access macOS Keychain.",
        "macOSのキーチェーンにアクセスできません。"
    )
}

#[cfg(target_os = "macos")]
mod platform {
    use std::ffi::{CString, c_char, c_void};

    unsafe extern "C" {
        fn nekora_ai_key_status() -> i32;
        fn nekora_ai_delete_key() -> i32;
        fn nekora_ai_prompt_key(
            save: *const c_char,
            cancel: *const c_char,
            context: *mut c_void,
            callback: extern "C" fn(*mut c_void, i32),
        );
    }

    pub fn key_status() -> i32 {
        unsafe { nekora_ai_key_status() }
    }

    pub fn delete_key() -> i32 {
        unsafe { nekora_ai_delete_key() }
    }

    pub fn prompt_key(save: &str, cancel: &str) -> async_channel::Receiver<i32> {
        extern "C" fn complete(context: *mut c_void, status: i32) {
            // The sheet owns this sender until its one completion, including cancellation.
            let tx = unsafe { Box::from_raw(context.cast::<async_channel::Sender<i32>>()) };
            let _ = tx.try_send(status);
        }
        let (tx, rx) = async_channel::bounded::<i32>(1);
        let context = Box::into_raw(Box::new(tx)).cast();
        let save = CString::new(save).expect("static label");
        let cancel = CString::new(cancel).expect("static label");
        unsafe { nekora_ai_prompt_key(save.as_ptr(), cancel.as_ptr(), context, complete) };
        rx
    }
}

#[cfg(not(target_os = "macos"))]
mod platform {
    pub fn key_status() -> i32 {
        -1
    }
    pub fn delete_key() -> i32 {
        -1
    }
    pub fn prompt_key(_: &str, _: &str) -> async_channel::Receiver<i32> {
        let (tx, rx) = async_channel::bounded(1);
        let _ = tx.try_send(-1);
        rx
    }
}

pub use platform::{delete_key, key_status, prompt_key};
