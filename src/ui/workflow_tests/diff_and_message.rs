use super::*;

#[gpui::test]
fn horizontal_scroll_moves_only_the_hovered_hunk(cx: &mut TestAppContext) {
    use gpui::{ScrollDelta, ScrollWheelEvent, point};

    let dir = repository();
    let path = dir.path();
    let note = path.join("note.txt");
    let mut lines: Vec<_> = (0..100).map(|i| format!("line {i}")).collect();
    fs::write(&note, lines.join("\n") + "\n").unwrap();
    git(path, &["add", "note.txt"]);
    git(path, &["commit", "-m", "multiple hunks"]);
    lines[2] = "one ".repeat(300);
    lines[25] = "two ".repeat(300);
    for line in &mut lines[50..] {
        line.push_str(" changed");
    }
    fs::write(&note, lines.join("\n") + "\n").unwrap();

    let mut ui = Workspace::open(cx, &[path]);
    ui.click("inspector-file-1-unstaged-0");
    let first = "diff-code-4";
    let short_line = "diff-code-1";
    let second = "diff-code-17";
    let initial = ui.cx.debug_bounds(first).unwrap();
    let short_x = ui.cx.debug_bounds(short_line).unwrap().left();
    let second_x = ui.cx.debug_bounds(second).unwrap().left();
    let action = ui.cx.debug_bounds("apply-diff-hunk-0").unwrap();
    let position = point(initial.left() + px(20.), initial.center().y);
    ui.cx.simulate_event(ScrollWheelEvent {
        position,
        delta: ScrollDelta::Pixels(point(px(-160.), px(-5.))),
        ..Default::default()
    });
    assert_eq!(
        ui.cx.debug_bounds(first).unwrap().left(),
        initial.left() - px(160.)
    );
    assert_eq!(
        ui.cx.debug_bounds(short_line).unwrap().left(),
        short_x - px(160.)
    );
    assert_eq!(ui.cx.debug_bounds(second).unwrap().left(), second_x);
    assert_eq!(ui.cx.debug_bounds("apply-diff-hunk-0"), Some(action));

    ui.cx.simulate_event(ScrollWheelEvent {
        position,
        delta: ScrollDelta::Pixels(point(px(0.), px(-72.))),
        ..Default::default()
    });
    assert_eq!(
        ui.cx.debug_bounds(first).unwrap().top(),
        initial.top() - px(72.)
    );
    assert_eq!(
        ui.cx.debug_bounds(first).unwrap().left(),
        initial.left() - px(160.)
    );
}

#[gpui::test]
fn file_diff_modes_and_hunk_staging(cx: &mut TestAppContext) {
    let dir = repository();
    let path = dir.path();
    fs::write(path.join("note.txt"), "after\n").unwrap();
    let mut ui = Workspace::open(cx, &[path]);
    ui.click("inspector-file-1-unstaged-0");
    for mode in [DiffMode::Split, DiffMode::Inline, DiffMode::Hunk] {
        ui.click(mode.label());
        assert!(ui.read(|app| app.current().unwrap().diff_mode == mode));
        assert!(ui.cx.debug_bounds("apply-diff-hunk-0").is_some());
    }
    ui.click("apply-diff-hunk-0");
    assert_eq!(git(path, &["show", ":note.txt"]), "after");
    ui.click("inspector-file-1-staged-0");
    ui.click("apply-diff-hunk-0");
    assert_eq!(git(path, &["show", ":note.txt"]), "before");
    assert_eq!(
        fs::read_to_string(path.join("note.txt")).unwrap(),
        "after\n"
    );
}

#[gpui::test]
fn amend_head_preserves_the_tree_and_supports_multiline_input(cx: &mut TestAppContext) {
    let dir = repository();
    let path = dir.path();
    let tree = git(path, &["rev-parse", "HEAD^{tree}"]);
    let mut ui = Workspace::open(cx, &[path]);
    ui.click("edit-commit-message");
    ui.cx.simulate_keystrokes("cmd-a");
    ui.cx.simulate_input("新しい件名\n\n詳細な本文");
    ui.click("save-message");
    assert_eq!(
        git(path, &["log", "-1", "--format=%B"]),
        "新しい件名\n\n詳細な本文"
    );
    assert_eq!(git(path, &["rev-parse", "HEAD^{tree}"]), tree);
}

#[gpui::test]
fn image_preview_tree_and_source_diff(cx: &mut TestAppContext) {
    let dir = repository();
    let path = dir.path();
    let folder = path.join("icons");
    fs::create_dir(&folder).unwrap();
    fs::write(
        folder.join("folders.svg"),
        include_bytes!("../../../assets/icons/folders.svg"),
    )
    .unwrap();
    let mut ui = Workspace::open(cx, &[path]);
    ui.click("ツリー");
    ui.click("inspector-file-1-unstaged-0");
    assert!(ui.read(|app| {
        app.current()
            .unwrap()
            .patch
            .preview
            .image
            .as_ref()
            .is_some_and(Result::is_ok)
    }));
    ui.click("Inline");
    assert!(ui.read(|app| {
        app.current()
            .unwrap()
            .patch
            .preview
            .lines
            .iter()
            .any(|line| line.text.contains("<svg"))
    }));
    ui.click("画像");
    assert!(ui.read(|app| {
        app.current()
            .unwrap()
            .patch
            .preview
            .image
            .as_ref()
            .is_some_and(Result::is_ok)
    }));
    ui.click("back-to-graph");
    ui.click("リスト");
    assert!(
        ui.read(|app| app.session.file_view == crate::file_tree::View::List
            && !app.current().unwrap().show_diff)
    );
}

#[gpui::test]
fn tab_drafts_keep_composed_text_and_refresh_external_changes(cx: &mut TestAppContext) {
    use gpui::{ClipboardItem, EntityInputHandler};

    let first = repository();
    let second = repository();
    for path in [first.path(), second.path()] {
        fs::write(path.join("note.txt"), "work\n").unwrap();
    }
    let mut ui = Workspace::open(cx, &[first.path(), second.path()]);
    ui.click("commit-draft-scroll");
    let input = ui.read(|app| app.current().unwrap().commit_input.clone());
    // Exercise the UTF-16 marked-text callbacks used by macOS IMEs.
    ui.cx.update(|window, cx| {
        input.update(cx, |field, cx| {
            field.replace_and_mark_text_in_range(None, "へんこう", Some(4..4), window, cx);
            assert_eq!(field.marked_text_range(window, cx), Some(0..4));
            field.replace_text_in_range(None, "変更", window, cx);
            assert_eq!(field.marked_text_range(window, cx), None);
        });
    });
    ui.cx.simulate_keystrokes("cmd-a cmd-c");
    assert_eq!(
        ui.cx.read_from_clipboard().unwrap().text().as_deref(),
        Some("変更")
    );
    ui.click("tab-1");
    ui.click("commit-draft-scroll");
    ui.cx
        .write_to_clipboard(ClipboardItem::new_string("別の下書き".into()));
    ui.cx.simulate_keystrokes("cmd-v");
    ui.click("tab-2");
    ui.cx.deactivate_window();
    fs::write(second.path().join("external.txt"), "external\n").unwrap();
    ui.cx.update(|window, _| window.activate_window());
    ui.ready();
    assert!(ui.read(|app| {
        app.current()
            .unwrap()
            .repo
            .as_ref()
            .unwrap()
            .changes
            .iter()
            .any(|change| change.path == "external.txt")
    }));
    ui.cx.cx.read(|cx| {
        let view = ui.view.read(cx);
        assert_eq!(
            view.tabs[0].commit_input.read(cx).content.as_ref(),
            "別の下書き"
        );
        assert_eq!(view.tabs[1].commit_input.read(cx).content.as_ref(), "変更");
    });
}
