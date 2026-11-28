use super::*;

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
