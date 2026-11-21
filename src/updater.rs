// The GPUI application, menu actions and repository event handler run on the macOS main thread.
unsafe extern "C" {
    fn nekora_updater_start();
    fn nekora_updater_check();
    fn nekora_updater_automatic() -> bool;
    fn nekora_updater_set_automatic(enabled: bool);
    fn nekora_updater_git_busy(busy: bool);
}

pub fn start() {
    unsafe { nekora_updater_start() }
}

pub fn check() {
    unsafe { nekora_updater_check() }
}

pub fn automatic() -> bool {
    unsafe { nekora_updater_automatic() }
}

pub fn set_automatic(enabled: bool) {
    unsafe { nekora_updater_set_automatic(enabled) }
}

pub fn git_busy(busy: bool) {
    unsafe { nekora_updater_git_busy(busy) }
}
