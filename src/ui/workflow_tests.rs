use super::{DiffMode, Nekora};
use crate::git;
use gpui::{Entity, Modifiers, MouseButton, TestAppContext, VisualTestContext, px, size};
use std::{
    fs,
    path::Path,
    time::{Duration, Instant},
};

fn git(repo: &Path, args: &[&str]) -> String {
    String::from_utf8(git::run(repo, args).unwrap())
        .unwrap()
        .trim_end()
        .to_owned()
}

fn repository() -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path();
    git(path, &["init", "-b", "main"]);
    for (key, value) in [
        ("user.name", "Nekora Test"),
        ("user.email", "test@example.invalid"),
        ("core.hooksPath", "/dev/null"),
        ("commit.gpgSign", "false"),
    ] {
        git(path, &["config", key, value]);
    }
    fs::write(path.join("note.txt"), "before\n").unwrap();
    git(path, &["add", "note.txt"]);
    git(path, &["commit", "-m", "initial"]);
    dir
}

struct Workspace<'a> {
    view: Entity<Nekora>,
    cx: &'a mut VisualTestContext,
}

impl<'a> Workspace<'a> {
    fn open(cx: &'a mut TestAppContext, paths: &[&Path]) -> Self {
        cx.update(crate::bind_keys);
        let paths = paths.iter().map(|p| p.to_path_buf()).collect();
        let (view, cx) = cx.add_window_view(|window, cx| Nekora::new(paths, false, window, cx));
        cx.simulate_resize(size(px(1440.), px(960.)));
        let mut ui = Self { view, cx };
        ui.ready();
        ui
    }

    fn read<R>(&self, f: impl FnOnce(&Nekora) -> R) -> R {
        self.cx.cx.read(|cx| f(self.view.read(cx)))
    }

    fn ready(&mut self) {
        // Git uses OS threads. Pump GPUI until their replies have updated the view.
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            self.cx.run_until_parked();
            if self.read(|app| {
                app.tabs.iter().all(|tab| {
                    !tab.busy && !tab.loading && !tab.detail_loading && !tab.patch.loading
                })
            }) {
                return;
            }
            assert!(
                Instant::now() < deadline,
                "timed out waiting for the Git UI"
            );
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    fn context_menu(&mut self, selector: &'static str) {
        let point = self.cx.debug_bounds(selector).unwrap().center();
        self.cx
            .simulate_mouse_down(point, MouseButton::Right, Modifiers::default());
        self.cx
            .simulate_mouse_up(point, MouseButton::Right, Modifiers::default());
        self.ready();
    }

    fn click(&mut self, selector: &'static str) {
        let bounds = self
            .cx
            .debug_bounds(selector)
            .unwrap_or_else(|| panic!("missing rendered control {selector}"));
        self.cx
            .simulate_click(bounds.center(), Modifiers::default());
        self.ready();
    }
}

#[gpui::test]
fn stage_commit_undo_and_redo(cx: &mut TestAppContext) {
    let dir = repository();
    let path = dir.path();
    fs::write(path.join("note.txt"), "after\n").unwrap();
    let original = git(path, &["rev-parse", "HEAD"]);
    let mut ui = Workspace::open(cx, &[path]);
    ui.click("stage-all-files");
    assert_eq!(git(path, &["diff", "--cached", "--name-only"]), "note.txt");
    ui.click("unstage-all-files");
    assert_eq!(git(path, &["diff", "--cached", "--name-only"]), "");
    ui.click("stage-file-unstaged-0");
    ui.click("commit-draft-scroll");
    ui.cx.simulate_input("UIでコミット");
    ui.click("commit-staged");
    assert_eq!(git(path, &["log", "-1", "--format=%s"]), "UIでコミット");
    let committed = git(path, &["rev-parse", "HEAD"]);
    assert_eq!(git(path, &["show", "HEAD:note.txt"]), "after");
    ui.click("undo");
    assert_eq!(git(path, &["rev-parse", "HEAD"]), original);
    assert_eq!(git(path, &["diff", "--cached", "--name-only"]), "note.txt");
    ui.click("redo");
    assert_eq!(git(path, &["rev-parse", "HEAD"]), committed);
}

#[gpui::test]
fn settings_sidebar_home_and_repository_tabs(cx: &mut TestAppContext) {
    let first = repository();
    let second = repository();
    let mut ui = Workspace::open(cx, &[first.path(), second.path()]);
    assert!(ui.read(|app| app.tabs.len() == 2 && app.active == Some(2)));
    ui.cx.simulate_keystrokes("cmd-b");
    assert!(!ui.read(|app| app.sidebar));
    ui.cx.simulate_keystrokes("cmd-,");
    ui.click("font-size-18");
    assert_eq!(ui.read(|app| app.session.appearance.font_size()), 18);
    ui.click("reset-font-size");
    assert_eq!(ui.read(|app| app.session.appearance.font_size()), 13);
    ui.click("close-settings");
    assert!(!ui.read(|app| app.settings_open));
    ui.cx.simulate_keystrokes("cmd-1");
    assert!(ui.read(|app| app.active.is_none()));
    ui.click("resume");
    let resumed = ui.read(|app| app.active.unwrap());
    ui.cx.simulate_keystrokes("cmd-w");
    assert!(ui.read(|app| app.tabs.len() == 1 && !app.tabs.iter().any(|t| t.id == resumed)));
}

mod diff_and_message;
mod git_operations;
