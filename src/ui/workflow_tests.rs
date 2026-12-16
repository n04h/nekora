use super::{DiffMode, Nekora};
use crate::{git, i18n::LanguagePreference, state::Session};
use gpui::{Entity, Modifiers, MouseButton, TestAppContext, VisualTestContext, px, size};
use std::{
    fs,
    path::{Path, PathBuf},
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
        ("tag.gpgSign", "false"),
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
        Self::open_with_session(cx, paths, None)
    }

    fn open_with_session(
        cx: &'a mut TestAppContext,
        paths: &[&Path],
        session_path: Option<PathBuf>,
    ) -> Self {
        cx.update(crate::bind_keys);
        let mut ui = Self::launch(cx, paths, session_path);
        while ui.cx.cx.has_pending_prompt() {
            ui.cx.cx.simulate_prompt_answer("Trust and Open");
            ui.cx.run_until_parked();
        }
        ui.ready();
        ui
    }

    fn launch(cx: &'a mut TestAppContext, paths: &[&Path], session_path: Option<PathBuf>) -> Self {
        let paths = paths.iter().map(|p| p.to_path_buf()).collect();
        let session = session_path
            .as_deref()
            .map(Session::load_from)
            .unwrap_or_default();
        let (view, cx) =
            cx.add_window_view(|window, cx| Nekora::new(paths, session, session_path, window, cx));
        cx.simulate_resize(size(px(1440.), px(960.)));
        cx.run_until_parked();
        Self { view, cx }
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
                    !tab.busy
                        && !tab.loading
                        && !tab.detail_loading
                        && !tab.patch.loading
                        && !tab.pending_reveal
                        && tab.older_history_load != super::HistoryPageLoad::Loading
                }) && app
                    .history_search
                    .as_ref()
                    .is_none_or(|search| search.result.is_some())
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

    fn drag_horizontally(&mut self, selector: &'static str, distance: f32) {
        let start = self.cx.debug_bounds(selector).unwrap().center();
        let end = start + gpui::point(px(distance), px(0.));
        self.cx
            .simulate_mouse_down(start, MouseButton::Left, Modifiers::default());
        self.cx
            .simulate_mouse_move(end, MouseButton::Left, Modifiers::default());
        self.cx
            .simulate_mouse_up(end, MouseButton::Left, Modifiers::default());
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
        click(self.cx, selector);
        self.ready();
    }
}

fn click(cx: &mut VisualTestContext, selector: &'static str) {
    let bounds = cx
        .debug_bounds(selector)
        .unwrap_or_else(|| panic!("missing rendered control {selector}"));
    cx.simulate_click(bounds.center(), Modifiers::default());
}

#[gpui::test]
fn restored_tabs_wait_for_trust_before_starting_git(cx: &mut TestAppContext) {
    let dir = repository();
    let mut session = Session {
        tabs: vec![dir.path().to_owned()],
        ..Default::default()
    };
    let state_dir = tempfile::tempdir().unwrap();
    let session_path = state_dir.path().join("session.json");
    session.save_to(&session_path).unwrap();
    let (view, cx) = cx.add_window_view(|window, cx| {
        Nekora::new(Vec::new(), session, Some(session_path.clone()), window, cx)
    });
    cx.run_until_parked();
    assert!(cx.cx.has_pending_prompt());
    assert!(cx.cx.read(|cx| view.read(cx).tabs.is_empty()));
    cx.cx.simulate_prompt_answer("Cancel");
    cx.run_until_parked();
    assert!(cx.cx.read(|cx| view.read(cx).tabs.is_empty()));
    assert!(Session::load_from(&session_path).tabs.is_empty());
    assert!(
        Session::load_from(&session_path)
            .trusted_repositories
            .is_empty()
    );
}

#[gpui::test]
fn repository_trust_survives_restart_and_normal_git_changes(cx: &mut TestAppContext) {
    cx.update(crate::bind_keys);
    let repo = repository();
    let child = repo.path().join("src");
    fs::create_dir(&child).unwrap();
    let state = tempfile::tempdir().unwrap();
    let session = state.path().join("session.json");
    let mut first = Workspace::launch(cx, &[&child], Some(session.clone()));
    assert!(first.cx.cx.has_pending_prompt());
    assert!(first.read(|app| app.tabs.is_empty()));
    first.cx.cx.simulate_prompt_answer("Trust and Open");
    first.ready();
    assert_eq!(Session::load_from(&session).trusted_repositories.len(), 1);
    git(repo.path(), &["switch", "-c", "topic"]);
    git(
        repo.path(),
        &["commit", "--allow-empty", "-m", "new commit"],
    );

    let mut restored = Workspace::launch(cx, &[], Some(session.clone()));
    assert!(!restored.cx.cx.has_pending_prompt());
    restored.ready();
    assert!(restored.read(|app| app.current().unwrap().repo.as_ref().unwrap().branch == "topic"));
    restored.cx.simulate_keystrokes("cmd-w");
    restored.ready();
    assert!(Session::load_from(&session).tabs.is_empty());
    let mut reopened = Workspace::launch(cx, &[&child], Some(session));
    assert!(!reopened.cx.cx.has_pending_prompt());
    reopened.ready();
    assert_eq!(reopened.read(|app| app.tabs.len()), 1);
}

#[gpui::test]
fn repository_trust_requires_new_consent_after_git_directory_replacement(cx: &mut TestAppContext) {
    let repo = repository();
    let other = repository();
    let state = tempfile::tempdir().unwrap();
    let session = state.path().join("session.json");
    Workspace::open_with_session(cx, &[repo.path()], Some(session.clone()));
    let marker = repo.path().join(".git");
    fs::rename(&marker, state.path().join("previous")).unwrap();
    fs::rename(other.path().join(".git"), &marker).unwrap();
    let mut restored = Workspace::launch(cx, &[], Some(session.clone()));
    assert!(restored.cx.cx.has_pending_prompt());
    assert!(restored.read(|app| app.tabs.is_empty()));
    restored.cx.cx.simulate_prompt_answer("Trust and Open");
    restored.ready();
    assert_eq!(restored.read(|app| app.tabs.len()), 1);
    let mut again = Workspace::launch(cx, &[], Some(session));
    assert!(!again.cx.cx.has_pending_prompt());
    again.ready();
    assert_eq!(again.read(|app| app.tabs.len()), 1);
}

#[gpui::test]
fn linked_worktree_has_its_own_trust_and_sessions_merge_approvals(cx: &mut TestAppContext) {
    let repo = repository();
    let state = tempfile::tempdir().unwrap();
    let linked = state.path().join("linked");
    git(
        repo.path(),
        &["worktree", "add", "-b", "linked", linked.to_str().unwrap()],
    );
    let session = state.path().join("session.json");
    let mut stale = Session::load_from(&session);
    Workspace::open_with_session(cx, &[repo.path()], Some(session.clone()));
    let mut ui = Workspace::launch(cx, &[&linked], Some(session.clone()));
    assert!(ui.cx.cx.has_pending_prompt());
    ui.cx.cx.simulate_prompt_answer("Trust and Open");
    ui.ready();
    stale.appearance.font_size = 16;
    stale.save_to(&session).unwrap();
    assert_eq!(Session::load_from(&session).trusted_repositories.len(), 2);
    let mut reopened = Workspace::launch(cx, &[repo.path(), &linked], Some(session));
    assert!(!reopened.cx.cx.has_pending_prompt());
    reopened.ready();
    assert_eq!(reopened.read(|app| app.tabs.len()), 2);
}

#[gpui::test]
fn repository_trust_rechecks_on_prompt_answer_and_tab_refresh(cx: &mut TestAppContext) {
    cx.update(crate::bind_keys);
    let parent = tempfile::tempdir().unwrap();
    let path = parent.path().join("checkout");
    fs::rename(repository().path(), &path).unwrap();
    let replace = |name: &str| {
        fs::rename(&path, parent.path().join(name)).unwrap();
        fs::rename(repository().path(), &path).unwrap();
    };
    let mut ui = Workspace::launch(cx, &[&path], None);
    assert!(ui.cx.cx.has_pending_prompt());
    replace("previous");
    ui.cx.cx.simulate_prompt_answer("Trust and Open");
    ui.cx.run_until_parked();
    assert!(ui.cx.cx.has_pending_prompt());
    assert!(ui.read(|app| app.tabs.is_empty()));
    ui.cx.cx.simulate_prompt_answer("Trust and Open");
    ui.ready();
    assert_eq!(ui.read(|app| app.tabs.len()), 1);
    replace("second");
    ui.cx.simulate_keystrokes("cmd-r");
    ui.cx.run_until_parked();
    assert!(ui.cx.cx.has_pending_prompt());
    assert!(ui.read(|app| app.tabs.is_empty()));
    ui.cx.cx.simulate_prompt_answer("Cancel");
    ui.ready();
    assert!(ui.read(|app| app.tabs.is_empty()));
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
    let handle = ui.read(|app| app.settings_window.unwrap());
    let mut settings = VisualTestContext::from_window(handle.into(), &ui.cx.cx);
    settings.simulate_resize(size(px(700.), px(370.)));
    let original = settings.debug_bounds("automatic-updates").unwrap();
    click(&mut settings, "settings-updates");
    assert!(settings.debug_bounds("automatic-updates").unwrap().top() < original.top());
    click(&mut settings, "settings-appearance");
    click(&mut settings, "font-size-18");
    assert_eq!(ui.read(|app| app.session.appearance.font_size()), 18);
    click(&mut settings, "reset-font-size");
    assert_eq!(ui.read(|app| app.session.appearance.font_size()), 13);
    ui.click("open-settings");
    assert_eq!(ui.read(|app| app.settings_window), Some(handle));
    settings.simulate_keystrokes("escape");
    assert!(ui.cx.cx.read(|cx| handle.read(cx).is_err()));
    ui.click("open-settings");
    let reopened = ui.read(|app| app.settings_window.unwrap());
    assert_ne!(handle, reopened);
    let mut settings = VisualTestContext::from_window(reopened.into(), &ui.cx.cx);
    settings.simulate_keystrokes("cmd-w");
    assert!(ui.cx.cx.read(|cx| reopened.read(cx).is_err()));
    assert!(ui.read(|app| app.tabs.len() == 2 && app.active == Some(2)));
    ui.cx.simulate_keystrokes("cmd-1");
    assert!(ui.read(|app| app.active.is_none()));
    ui.click("resume");
    let resumed = ui.read(|app| app.active.unwrap());
    ui.cx.simulate_keystrokes("cmd-w");
    assert!(ui.read(|app| app.tabs.len() == 1 && !app.tabs.iter().any(|t| t.id == resumed)));
}

#[gpui::test]
fn language_settings_save_each_preference(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("session.json");
    let mut ui = Workspace::open_with_session(cx, &[], Some(path.clone()));
    ui.click("open-settings");
    let handle = ui.read(|app| app.settings_window.unwrap());
    let mut settings = VisualTestContext::from_window(handle.into(), &ui.cx.cx);
    settings.simulate_resize(size(px(610.), px(370.)));
    click(&mut settings, "settings-language");
    for (option, preference) in [
        ("language-japanese", LanguagePreference::Japanese),
        ("language-english", LanguagePreference::English),
        ("language-system", LanguagePreference::System),
    ] {
        click(&mut settings, option);
        assert_eq!(ui.read(|app| app.session.language), preference);
        assert_eq!(Session::load_from(&path).language, preference);
    }
}

mod diff_and_message;
mod git_operations;

#[gpui::test]
fn followup_tag_on_head_disables_cherry_pick(cx: &mut TestAppContext) {
    let dir = repository();
    let path = dir.path();
    git(path, &["tag", "-a", "v1", "-m", "release"]);
    let mut ui = Workspace::open(cx, &[path]);
    ui.context_menu("tag-0");
    ui.click("git-action-1");
    assert!(!path.join(".git/CHERRY_PICK_HEAD").exists());
    assert!(ui.read(|app| app.git_action_menu.is_some()));
}

#[gpui::test]
fn followup_tag_on_merge_disables_cherry_pick(cx: &mut TestAppContext) {
    let dir = repository();
    let path = dir.path();
    git(path, &["switch", "-c", "topic"]);
    git(path, &["commit", "--allow-empty", "-m", "feature"]);
    git(path, &["switch", "main"]);
    git(path, &["merge", "--no-ff", "topic", "-m", "merge topic"]);
    git(path, &["tag", "-a", "v1", "-m", "release"]);
    git(path, &["commit", "--allow-empty", "-m", "next"]);
    let mut ui = Workspace::open(cx, &[path]);
    ui.context_menu("tag-0");
    ui.click("git-action-1");
    assert!(ui.read(|app| app.git_action_menu.is_some()));
}

#[gpui::test]
fn annotated_tag_on_a_normal_commit_allows_cherry_pick(cx: &mut TestAppContext) {
    let dir = repository();
    let path = dir.path();
    git(path, &["switch", "-c", "topic"]);
    fs::write(path.join("note.txt"), "from topic\n").unwrap();
    git(path, &["commit", "-am", "topic edit"]);
    git(path, &["tag", "-a", "v1", "-m", "release"]);
    git(path, &["switch", "main"]);
    let mut ui = Workspace::open(cx, &[path]);
    ui.context_menu("tag-0");
    ui.click("git-action-1");
    assert_eq!(git(path, &["branch", "--show-current"]), "main");
    assert_eq!(git(path, &["show", "HEAD:note.txt"]), "from topic");
}

#[gpui::test]
fn followup_tag_named_like_current_branch_keeps_local_name(cx: &mut TestAppContext) {
    let dir = repository();
    let path = dir.path();
    git(path, &["config", "core.warnAmbiguousRefs", "true"]);
    git(path, &["update-ref", "refs/remotes/origin/main", "HEAD"]);
    git(path, &["tag", "main"]);
    let ui = Workspace::open(cx, &[path]);
    ui.read(|app| {
        let repo = app.current().unwrap().repo.as_ref().unwrap();
        assert_eq!(repo.branch, "main");
        assert!(
            repo.branches
                .iter()
                .any(|b| !b.remote && b.name == repo.branch && b.oid == repo.head)
        );
    });
}

#[gpui::test]
fn followup_external_restage_cancels_commit_and_keeps_draft(cx: &mut TestAppContext) {
    let dir = repository();
    let path = dir.path();
    let head = git(path, &["rev-parse", "HEAD"]);
    fs::write(path.join("note.txt"), "reviewed\n").unwrap();
    git(path, &["add", "note.txt"]);
    let mut ui = Workspace::open(cx, &[path]);
    ui.click("commit-draft-scroll");
    ui.cx.simulate_input("reviewed change");
    // Same path, status and line counts, but different staged bytes.
    fs::write(path.join("note.txt"), "external\n").unwrap();
    git(path, &["add", "note.txt"]);
    ui.click("commit-staged");
    assert_eq!(git(path, &["rev-parse", "HEAD"]), head);
    assert_eq!(git(path, &["show", ":note.txt"]), "external");
    ui.cx.cx.read(|cx| {
        let tab = ui.view.read(cx).current().unwrap();
        assert_eq!(
            tab.commit_input.read(cx).content.as_ref(),
            "reviewed change"
        );
    });
    // After the refresh, allow a deliberate retry. Unstaged edits must stay out.
    fs::write(path.join("note.txt"), "unstaged\n").unwrap();
    ui.click("commit-staged");
    assert_eq!(git(path, &["show", "HEAD:note.txt"]), "external");
    assert_eq!(
        fs::read_to_string(path.join("note.txt")).unwrap(),
        "unstaged\n"
    );
}

#[gpui::test]
fn graph_fits_all_initially_visible_lanes_and_keeps_its_width_on_scroll(cx: &mut TestAppContext) {
    use crate::graph::{LANE_ORIGIN, LANE_SPACING};

    let dir = repository();
    let path = dir.path();
    // Every tip adds one lane until they all join at the common parent below the fold.
    for index in 0..40 {
        let name = format!("topic-{index}");
        let tip = git(
            path,
            &["commit-tree", "HEAD^{tree}", "-p", "HEAD", "-m", &name],
        );
        git(path, &["branch", &name, &tip]);
    }
    let mut ui = Workspace::open(cx, &[path]);
    let rail = ui.cx.debug_bounds("history-vertical-scrollbar-1").unwrap();
    let row = ui.cx.debug_bounds("commit-0").unwrap();
    let visible = (rail.size.height / row.size.height).ceil();
    assert!(visible < 40.);
    let expected = LANE_ORIGIN + (visible - 1.) * LANE_SPACING + 24.;
    ui.read(|app| {
        let tab = app.current().unwrap();
        assert_eq!(tab.graph_column_width, Some(expected));
    });
    ui.cx.simulate_click(
        gpui::point(rail.center().x, rail.bottom() - px(2.)),
        Modifiers::default(),
    );
    ui.ready();
    ui.read(|app| {
        let tab = app.current().unwrap();
        assert!(tab.history_scroll.0.borrow().base_handle.offset().y < px(0.));
        assert_eq!(tab.graph_column_width, Some(expected));
    });
}

#[gpui::test]
fn resize_panels_and_scroll_history(cx: &mut TestAppContext) {
    use gpui::point;
    let dir = repository();
    let path = dir.path();
    // Populate the viewport and leave a long subject to exercise both scrollbars.
    for index in 0..40 {
        let subject = format!("row {index} {}", "wide subject ".repeat(18));
        git(path, &["commit", "--allow-empty", "-m", &subject]);
    }
    let mut ui = Workspace::open(cx, &[path]);
    let width = ui.read(|app| app.session.panels.sidebar);
    ui.drag_horizontally("sidebar-resize", 50.);
    assert_eq!(ui.read(|app| app.session.panels.sidebar), width + 50.);
    let inspector = ui.read(|app| app.session.panels.inspector);
    ui.drag_horizontally("inspector-resize", -32.);
    assert_eq!(ui.read(|app| app.session.panels.inspector), inspector + 32.);
    let graph = ui.read(|app| app.current().unwrap().graph_column_width.unwrap());
    ui.drag_horizontally("graph-column-resize-1", 24.);
    assert_eq!(
        ui.read(|app| app.current().unwrap().graph_column_width.unwrap()),
        graph + 24.
    );
    let rail = ui.cx.debug_bounds("history-vertical-scrollbar-1").unwrap();
    ui.cx.simulate_click(
        point(rail.center().x, rail.bottom() - px(2.)),
        Modifiers::default(),
    );
    let scroll = ui.read(|app| {
        app.current()
            .unwrap()
            .history_scroll
            .0
            .borrow()
            .base_handle
            .clone()
    });
    assert!(
        scroll.offset().y < px(0.),
        "scroll offset {:?}, max {:?}, rail: {:?}",
        scroll.offset(),
        scroll.max_offset(),
        rail
    );
    ui.click("history-scrollbar-1");
    assert!(ui.read(|app| app.current().unwrap().history_x.offset().x < px(0.)));
}

fn append_history(path: &Path, count: usize) {
    use std::{
        io::Write,
        process::{Command, Stdio},
    };

    let oldest = git(path, &["rev-parse", "HEAD"]);
    let mut import = Command::new("git")
        .current_dir(path)
        .args(["fast-import", "--quiet"])
        .stdin(Stdio::piped())
        .spawn()
        .unwrap();
    let mut input = import.stdin.take().unwrap();
    for index in 0..count {
        let subject = format!("history {index}");
        writeln!(
            input,
            "commit refs/heads/main\ncommitter Test <test@example.invalid> {} +0000\ndata {}\n{}",
            1_700_000_000 + index,
            subject.len(),
            subject
        )
        .unwrap();
        if index == 0 {
            writeln!(input, "from {oldest}").unwrap();
        }
        writeln!(input).unwrap();
    }
    drop(input);
    assert!(import.wait().unwrap().success());
}

#[gpui::test]
fn scrolling_appends_older_history_without_moving_the_view(cx: &mut TestAppContext) {
    use gpui::{ScrollDelta, ScrollWheelEvent, point};

    let dir = repository();
    let path = dir.path();
    let oldest = git(path, &["rev-parse", "HEAD"]);
    append_history(path, 1_025);
    fs::write(path.join("work.txt"), "working\n").unwrap();

    let mut ui = Workspace::open(cx, &[path]);
    let scroll = ui.read(|app| {
        let tab = app.current().unwrap();
        assert_eq!(tab.repo.as_ref().unwrap().commits.len(), 501);
        assert_eq!(tab.selection, Some(git::Selection::Working));
        tab.history_scroll.0.borrow().base_handle.clone()
    });
    let rail = ui.cx.debug_bounds("history-vertical-scrollbar-1").unwrap();
    let max = scroll.max_offset().height;
    ui.cx.simulate_event(ScrollWheelEvent {
        position: point(rail.left() - px(50.), rail.center().y),
        delta: ScrollDelta::Pixels(point(px(0.), -max)),
        ..Default::default()
    });
    ui.ready();
    assert_eq!(scroll.offset().y, -max);
    ui.read(|app| {
        let tab = app.current().unwrap();
        let repo = tab.repo.as_ref().unwrap();
        assert_eq!(tab.selection, Some(git::Selection::Working));
        assert_eq!(repo.commits.len(), 1_001);
        assert_eq!(repo.commits[500].parents[0], repo.commits[501].oid);
    });

    ui.cx.simulate_click(
        point(rail.center().x, rail.bottom() - px(2.)),
        Modifiers::default(),
    );
    ui.ready();
    ui.read(|app| {
        let repo = app.current().unwrap().repo.as_ref().unwrap();
        assert_eq!(repo.commits.len(), 1_027);
        assert_eq!(repo.commits.last().unwrap().oid, oldest);
        assert!(!repo.history_cursor.as_ref().unwrap().has_older);
    });

    ui.cx.simulate_keystrokes("cmd-r");
    ui.ready();
    assert_eq!(scroll.offset().y, px(0.));
    ui.read(|app| {
        assert_eq!(
            app.current().unwrap().repo.as_ref().unwrap().commits.len(),
            501
        )
    });
}

#[gpui::test]
fn history_search_finds_and_reveals_commits_outside_the_loaded_page(cx: &mut TestAppContext) {
    let dir = repository();
    let oldest = git(dir.path(), &["rev-parse", "HEAD"]);
    append_history(dir.path(), 530);
    let mut ui = Workspace::open(cx, &[dir.path()]);
    ui.read(|app| {
        let repo = app.current().unwrap().repo.as_ref().unwrap();
        assert_eq!(repo.commits.len(), 500);
        assert!(!repo.commits.iter().any(|commit| commit.oid == oldest));
    });

    for query in ["INItial", "nekora TEST", &oldest[..12]] {
        ui.cx.simulate_keystrokes("cmd-f cmd-a");
        ui.cx.simulate_input(query);
        ui.cx.run_until_parked();
        ui.cx.executor().advance_clock(Duration::from_millis(200));
        ui.ready();
        ui.read(|app| {
            let results = app.history_search.as_ref().unwrap().commits();
            assert_eq!(results.len(), 1, "{query}");
            assert_eq!(results[0].oid, oldest);
            assert_eq!(
                app.current().unwrap().repo.as_ref().unwrap().commits.len(),
                500
            );
        });
    }

    ui.click("commit-0");
    ui.read(|app| {
        let tab = app.current().unwrap();
        assert_eq!(tab.detail.as_ref().unwrap().commit.oid, oldest);
        assert!(!app.query.is_empty());
    });
    ui.context_menu("commit-0");
    ui.click("reveal-search-result");
    ui.read(|app| {
        let tab = app.current().unwrap();
        assert!(app.query.is_empty());
        assert!(app.history_search.is_none());
        assert!(
            tab.repo
                .as_ref()
                .unwrap()
                .commits
                .iter()
                .any(|commit| commit.oid == oldest)
        );
    });
}
