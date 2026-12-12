use super::*;

#[gpui::test]
fn working_file_rows_align_counts_and_stage_controls(cx: &mut TestAppContext) {
    let dir = repository();
    let path = dir.path();
    let file = path.join("note.txt");
    let staged_text = "staged\n".repeat(1234);
    fs::write(&file, &staged_text).unwrap();
    git(path, &["add", "note.txt"]);
    let working_text = staged_text + "unstaged\n";
    fs::write(&file, &working_text).unwrap();
    fs::write(path.join("binary.dat"), b"\0binary").unwrap();
    let nested = path.join("nested/one/two/three/four/five");
    fs::create_dir_all(&nested).unwrap();
    fs::write(
        nested.join(format!("{}.txt", "long-name-".repeat(16))),
        "text\n",
    )
    .unwrap();

    let mut ui = Workspace::open(cx, &[path]);
    ui.click("open-settings");
    let handle = ui.read(|app| app.settings_window.unwrap());
    let mut settings = VisualTestContext::from_window(handle.into(), &ui.cx.cx);
    settings.simulate_resize(size(px(700.), px(370.)));
    click(&mut settings, "font-size-18");
    settings.simulate_keystrokes("escape");
    ui.ready();
    ui.cx.simulate_resize(size(px(1440.), px(1200.)));
    ui.drag_horizontally("inspector-resize", 120.);

    for view in ["file-view-list", "file-view-tree"] {
        ui.click(view);
        let staged_action = ui.cx.debug_bounds("stage-file-staged-0").unwrap();
        let staged_stats = ui
            .cx
            .debug_bounds("inspector-file-stats-1-staged-0")
            .unwrap();
        for (action, stats) in [
            ("stage-file-unstaged-0", "inspector-file-stats-1-unstaged-0"),
            ("stage-file-unstaged-2", "inspector-file-stats-1-unstaged-2"),
        ] {
            let action = ui.cx.debug_bounds(action).unwrap();
            let stats = ui.cx.debug_bounds(stats).unwrap();
            assert_eq!(action.left(), staged_action.left());
            assert_eq!(action.size.width, staged_action.size.width);
            assert!((action.size.width - action.size.height).abs() <= px(0.5));
            assert_eq!(stats.left(), staged_stats.left());
            assert_eq!(stats.right(), staged_stats.right());
            assert!((stats.center().y - action.center().y).abs() <= px(0.5));
            assert!(stats.right() <= action.left());
        }
        let binary_action = ui.cx.debug_bounds("stage-file-unstaged-1").unwrap();
        assert_eq!(binary_action.left(), staged_action.left());
        assert!(
            ui.cx
                .debug_bounds("inspector-file-stats-1-unstaged-1")
                .is_none()
        );
    }

    ui.click("stage-file-unstaged-0");
    assert_eq!(
        git(path, &["show", ":note.txt"]).lines().last(),
        Some("unstaged"),
    );
    let counts = ui.read(|app| {
        let file = &app.current().unwrap().detail.as_ref().unwrap().files[0];
        (file.staged_stats, file.unstaged_stats)
    });
    assert_eq!(
        counts,
        (
            Some(git::DiffStats {
                added: 1235,
                deleted: 1,
            }),
            None,
        ),
    );
    ui.click("inspector-file-1-staged-0");
    ui.cx.simulate_keystrokes("tab");
    ui.cx.simulate_event(gpui::KeyUpEvent {
        keystroke: gpui::Keystroke::parse("enter").unwrap(),
    });
    ui.ready();
    assert!(git(path, &["diff", "--cached", "--", "note.txt"]).is_empty());
    assert_eq!(fs::read_to_string(file).unwrap(), working_text);
}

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

    let second_position = point(
        second_x + px(20.),
        ui.cx.debug_bounds(second).unwrap().center().y,
    );
    ui.cx.simulate_event(ScrollWheelEvent {
        position: second_position,
        delta: ScrollDelta::Lines(point(0., -4.)),
        modifiers: Modifiers {
            shift: true,
            ..Default::default()
        },
        ..Default::default()
    });
    assert_eq!(
        ui.cx.debug_bounds(second).unwrap().left(),
        second_x - px(88.)
    );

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
fn long_partial_changes_appear_in_all_text_diff_modes(cx: &mut TestAppContext) {
    let dir = repository();
    let path = dir.path();
    let note = path.join("note.txt");
    let context = " 共通の設定 ".repeat(120);
    fs::write(&note, format!("設定\tmode=manual;{context};quota=10\n")).unwrap();
    git(path, &["add", "note.txt"]);
    git(path, &["commit", "-m", "original settings"]);
    fs::write(&note, format!("設定\tmode=AUTO;{context};quota=90\n")).unwrap();

    let mut ui = Workspace::open(cx, &[path]);
    ui.click("inspector-file-1-unstaged-0");
    for mode in ["Hunk", "Inline", "Split"] {
        ui.click(mode);
        let spans = ui.read(|app| {
            let preview = &app.current().unwrap().patch.preview;
            [1, 2].map(|index| {
                preview
                    .changed_spans(index)
                    .iter()
                    .map(|range| preview.lines[index].text[range.clone()].to_owned())
                    .collect::<Vec<_>>()
            })
        });
        assert_eq!(spans[0], ["manual", "1"]);
        assert_eq!(spans[1], ["AUTO", "9"]);
        if mode == "Split" {
            assert!(
                ui.cx
                    .debug_bounds("diff-split-after-2")
                    .unwrap()
                    .size
                    .height
                    > px(22.)
            );
        } else {
            assert!(ui.cx.debug_bounds("diff-code-2").is_some());
        }
    }
}

#[gpui::test]
fn inline_and_split_scrollbars_reach_changes_in_unseen_rows(cx: &mut TestAppContext) {
    use gpui::point;

    let dir = repository();
    let path = dir.path();
    let note = path.join("note.txt");
    let mut lines: Vec<_> = (0..240).map(|i| format!("line {i}")).collect();
    fs::write(&note, lines.join("\n") + "\n").unwrap();
    git(path, &["add", "note.txt"]);
    git(path, &["commit", "-m", "many rows"]);
    lines[5] = "first replacement".into();
    lines[95] = "middle replacement".into();
    lines[229] = "long wrapped replacement ".repeat(70);
    fs::write(&note, lines.join("\n") + "\n").unwrap();

    let mut ui = Workspace::open(cx, &[path]);
    ui.click("inspector-file-1-unstaged-0");
    ui.click("Inline");
    assert!(ui.read(|app| {
        let preview = &app.current().unwrap().patch.preview;
        preview.inline_marks.added.len() == 3
            && preview.inline_marks.deleted.len() == 3
            && preview.inline_marks.added != preview.inline_marks.deleted
            && preview.split_marks.added.len() == 3
            && preview.split_marks.added == preview.split_marks.deleted
    }));
    let rail = ui.cx.debug_bounds("diff-vertical-scrollbar").unwrap();
    let (middle, count) = ui.read(|app| {
        let preview = &app.current().unwrap().patch.preview;
        (preview.inline_marks.added[1].start, preview.lines.len())
    });
    let marker = (middle as f32 + 0.5) / count as f32;
    ui.cx.simulate_click(
        point(
            rail.right() - px(3.),
            rail.top() + rail.size.height * marker,
        ),
        Modifiers::default(),
    );
    assert!(ui.read(|app| {
        let state = app.current().unwrap().diff_scroll.0.borrow();
        let handle = &state.base_handle;
        let page = handle.bounds().size.height;
        let top = -handle.offset().y;
        let change = (handle.max_offset().height + page) * marker;
        change >= top && change <= top + page
    }));
    ui.cx.simulate_click(
        point(rail.right() - px(3.), rail.bottom() - px(2.)),
        Modifiers::default(),
    );
    let (offset, maximum, viewport) = ui.read(|app| {
        let scroll = app.current().unwrap().diff_scroll.0.borrow();
        (
            scroll.base_handle.offset().y,
            scroll.base_handle.max_offset().height,
            scroll.base_handle.bounds(),
        )
    });
    assert!(
        offset < -maximum * 0.9,
        "offset={offset:?}, max={maximum:?}, viewport={viewport:?}, rail={rail:?}"
    );

    ui.click("Split");
    let rail = ui.cx.debug_bounds("diff-vertical-scrollbar").unwrap();
    let thumb = point(rail.left() + px(3.), rail.top() + px(8.));
    let end = point(thumb.x, rail.bottom() - px(2.));
    ui.cx
        .simulate_mouse_down(thumb, MouseButton::Left, Modifiers::default());
    ui.cx
        .simulate_mouse_move(end, MouseButton::Left, Modifiers::default());
    ui.cx
        .simulate_mouse_up(end, MouseButton::Left, Modifiers::default());
    assert!(ui.read(|app| {
        let tab = app.current().unwrap();
        let count = tab.patch.preview.split_rows.len();
        tab.split_scroll.logical_scroll_top().item_ix > 190
            && tab
                .split_scroll
                .bounds_for_item(count - 1)
                .is_some_and(|last| {
                    last.bottom() <= tab.split_scroll.viewport_bounds().bottom() + px(1.)
                })
    }));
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
fn right_click_stages_and_unstages_the_hunk_under_the_pointer(cx: &mut TestAppContext) {
    let dir = repository();
    let path = dir.path();
    let note = path.join("note.txt");
    let base: String = (0..50).map(|n| format!("line {n}\n")).collect();
    fs::write(&note, &base).unwrap();
    git(path, &["add", "note.txt"]);
    git(path, &["commit", "-m", "base lines"]);
    let second = base.replace("line 22\n", "second change\n");
    let changed = second.replace("line 2\n", "first change\n");
    fs::write(&note, &changed).unwrap();

    let mut ui = Workspace::open(cx, &[path]);
    ui.click("inspector-file-1-unstaged-0");
    ui.click("Inline");
    ui.context_menu("diff-code-12");
    assert!(ui.cx.debug_bounds("menu-stage-diff-hunk").is_none());
    ui.click("Split");
    ui.context_menu("split-diff-row-24");
    assert!(ui.cx.debug_bounds("menu-discard-diff-hunk").is_some());
    ui.click("menu-stage-diff-hunk");
    assert_eq!(
        git::run(path, &["show", ":note.txt"]).unwrap(),
        second.as_bytes()
    );

    ui.click("staged");
    assert!(ui.read(|app| app.current().unwrap().staged));
    ui.context_menu("split-diff-row-23");
    ui.click("menu-stage-diff-hunk");
    assert_eq!(
        git::run(path, &["show", ":note.txt"]).unwrap(),
        base.as_bytes()
    );
    assert_eq!(fs::read_to_string(note).unwrap(), changed);
}

#[gpui::test]
fn qa_split_stages_only_the_displayed_replacement_after_an_insertion(cx: &mut TestAppContext) {
    let dir = repository();
    let path = dir.path();
    let note = path.join("note.txt");
    fs::write(&note, "feature: enabled\n").unwrap();
    git(path, &["commit", "-am", "feature setting"]);
    let changed = "# comment\nfeature: disabled\n";
    fs::write(&note, changed).unwrap();

    let mut ui = Workspace::open(cx, &[path]);
    ui.click("inspector-file-1-unstaged-0");
    ui.click("Split");
    let before = ui.cx.debug_bounds("diff-split-before-1").unwrap();
    let after = ui.cx.debug_bounds("diff-split-after-3").unwrap();
    assert_eq!(before.top(), after.top());
    ui.context_menu("diff-split-after-3");
    ui.click("menu-stage-diff-line");
    assert_eq!(fs::read_to_string(&note).unwrap(), changed);
    assert_eq!(git(path, &["show", ":note.txt"]), "feature: disabled");

    ui.click("apply-diff-hunk-0");
    ui.click("staged");
    ui.context_menu("diff-split-before-1");
    ui.click("menu-stage-diff-line");
    assert_eq!(
        git(path, &["show", ":note.txt"]),
        "# comment\nfeature: enabled"
    );
    assert_eq!(fs::read_to_string(note).unwrap(), changed);
}

#[gpui::test]
fn dragged_text_targets_one_line_for_staging_and_unstaging(cx: &mut TestAppContext) {
    use gpui::point;

    let dir = repository();
    let path = dir.path();
    let note = path.join("note.txt");
    fs::write(&note, "start\nold alpha\nold bravo\nold charlie\nend\n").unwrap();
    git(path, &["add", "note.txt"]);
    git(path, &["commit", "-m", "three adjacent rows"]);
    let changed = "start\nnew alpha\nnew bravo\nnew charlie\nend\n";
    fs::write(&note, changed).unwrap();

    let mut ui = Workspace::open(cx, &[path]);
    ui.click("inspector-file-1-unstaged-0");
    let bounds = ui.cx.debug_bounds("diff-code-6").unwrap();
    let start = point(bounds.center().x, bounds.center().y);
    let end = point(bounds.right() + px(12.), bounds.center().y);
    ui.cx
        .simulate_mouse_down(start, MouseButton::Left, Modifiers::default());
    ui.cx
        .simulate_mouse_move(end, MouseButton::Left, Modifiers::default());
    ui.cx
        .simulate_mouse_up(end, MouseButton::Left, Modifiers::default());
    ui.cx.simulate_keystrokes("cmd-c");
    assert_eq!(
        ui.cx.read_from_clipboard().unwrap().text().as_deref(),
        Some("bravo")
    );
    ui.context_menu("diff-code-6");
    ui.click("menu-stage-diff-line");
    assert_eq!(
        git::run(path, &["show", ":note.txt"]).unwrap(),
        b"start\nold alpha\nnew bravo\nold charlie\nend\n"
    );

    // Populate the staged side with all three replacements to test a single-row unstage.
    ui.click("apply-diff-hunk-0");
    ui.click("staged");
    ui.click("Split");
    ui.context_menu("diff-split-before-3");
    ui.click("menu-stage-diff-line");
    assert_eq!(
        git::run(path, &["show", ":note.txt"]).unwrap(),
        b"start\nnew alpha\nold bravo\nnew charlie\nend\n"
    );
    assert_eq!(fs::read_to_string(note).unwrap(), changed);
}

#[gpui::test]
fn dragged_rows_can_be_copied_staged_and_unstaged_as_a_range(cx: &mut TestAppContext) {
    let dir = repository();
    let path = dir.path();
    let note = path.join("note.txt");
    fs::write(&note, "start\nold alpha\nold bravo\nold charlie\nend\n").unwrap();
    git(path, &["add", "note.txt"]);
    git(path, &["commit", "-m", "three adjacent rows"]);
    let changed = "start\nnew alpha\nnew bravo\nnew charlie\nend\n";
    fs::write(&note, changed).unwrap();

    let mut ui = Workspace::open(cx, &[path]);
    ui.click("inspector-file-1-unstaged-0");
    drag_diff_rows(&mut ui, "diff-code-5", "diff-code-6");
    ui.cx.simulate_keystrokes("cmd-c");
    assert_eq!(
        ui.cx.read_from_clipboard().unwrap().text().as_deref(),
        Some("new alpha\nnew bravo")
    );
    ui.context_menu("diff-code-6");
    ui.click("menu-stage-diff-range");
    assert_eq!(
        git::run(path, &["show", ":note.txt"]).unwrap(),
        b"start\nnew alpha\nnew bravo\nold charlie\nend\n"
    );

    ui.click("apply-diff-hunk-0");
    ui.click("staged");
    ui.click("Split");
    drag_diff_rows(&mut ui, "diff-split-after-6", "diff-split-after-7");
    ui.cx.simulate_keystrokes("cmd-c");
    assert_eq!(
        ui.cx.read_from_clipboard().unwrap().text().as_deref(),
        Some("new bravo\nnew charlie")
    );
    ui.context_menu("diff-split-after-6");
    ui.click("menu-stage-diff-range");
    assert_eq!(
        git::run(path, &["show", ":note.txt"]).unwrap(),
        b"start\nnew alpha\nold bravo\nold charlie\nend\n"
    );
    assert_eq!(fs::read_to_string(note).unwrap(), changed);
}

fn drag_diff_rows(ui: &mut Workspace<'_>, first: &'static str, last: &'static str) {
    use gpui::point;
    let first = ui.cx.debug_bounds(first).unwrap();
    let last = ui.cx.debug_bounds(last).unwrap();
    let start = point(first.left() + px(1.), first.center().y);
    // Stay in the column while taking the drag past the final glyph.
    let end = point(last.left() + px(160.), last.center().y);
    ui.cx
        .simulate_mouse_down(start, MouseButton::Left, Modifiers::default());
    ui.cx
        .simulate_mouse_move(end, MouseButton::Left, Modifiers::default());
    ui.cx
        .simulate_mouse_up(end, MouseButton::Left, Modifiers::default());
}

#[gpui::test]
fn shift_click_extends_a_range_backward_across_hunks(cx: &mut TestAppContext) {
    use gpui::point;

    let dir = repository();
    let path = dir.path();
    let note = path.join("note.txt");
    let base: String = (1..=55).map(|i| format!("line {i:02}\n")).collect();
    fs::write(&note, &base).unwrap();
    git(path, &["add", "note.txt"]);
    git(path, &["commit", "-m", "three separated changes"]);
    let selected = base
        .replace("line 03\n", "first change\n")
        .replace("line 24\n", "second change\n");
    let work = selected.replace("line 44\n", "outside the range\n");
    fs::write(&note, &work).unwrap();

    let mut ui = Workspace::open(cx, &[path]);
    ui.click("inspector-file-1-unstaged-0");
    let first = ui.cx.debug_bounds("diff-code-4").unwrap();
    let last = ui.cx.debug_bounds("diff-code-17").unwrap();
    ui.cx.simulate_click(
        point(last.right() + px(12.), last.center().y),
        Modifiers::default(),
    );
    ui.cx.simulate_click(
        point(first.left() + px(1.), first.center().y),
        Modifiers {
            shift: true,
            ..Default::default()
        },
    );
    ui.cx.simulate_keystrokes("cmd-c");
    let clip = ui.cx.read_from_clipboard().unwrap().text().unwrap();
    assert!(clip.starts_with("first change\n") && clip.ends_with("\nsecond change"));
    assert!(!clip.contains("@@"));
    ui.context_menu("diff-code-4");
    ui.click("menu-stage-diff-range");
    assert_eq!(
        git::run(path, &["show", ":note.txt"]).unwrap(),
        selected.as_bytes()
    );
    assert_eq!(fs::read_to_string(note).unwrap(), work);
}

#[gpui::test]
fn discarding_from_the_button_and_menu_requires_confirmation(cx: &mut TestAppContext) {
    let dir = repository();
    let path = dir.path();
    let note = path.join("note.txt");
    fs::write(&note, "after\n").unwrap();
    let mut ui = Workspace::open(cx, &[path]);
    ui.click("inspector-file-1-unstaged-0");
    ui.click("discard-diff-hunk-0");
    assert!(ui.cx.cx.has_pending_prompt());
    ui.cx.cx.simulate_prompt_answer("Cancel");
    ui.ready();
    assert_eq!(fs::read_to_string(&note).unwrap(), "after\n");

    ui.context_menu("diff-code-2");
    ui.click("menu-discard-diff-hunk");
    assert!(ui.cx.cx.has_pending_prompt());
    assert_eq!(fs::read_to_string(&note).unwrap(), "after\n");
    ui.cx.cx.simulate_prompt_answer("Discard Changes");
    ui.ready();
    assert_eq!(fs::read_to_string(&note).unwrap(), "before\n");
    assert!(git(path, &["diff", "--cached"]).is_empty());
}

#[gpui::test]
fn narrow_diff_keeps_controls_visible_and_stages_the_complete_long_line(cx: &mut TestAppContext) {
    let dir = repository();
    let path = dir.path();
    let name = format!("{}.svg", "long-name-".repeat(16));
    let prefix = format!(
        "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"8\" height=\"8\" data-x=\"{}",
        "a".repeat(8 * 1024 - 100)
    );
    let svg = format!("{prefix}{}\"/>\n", "🧪".repeat(128));
    fs::write(path.join(&name), &svg).unwrap();
    let mut ui = Workspace::open(cx, &[path]);
    ui.click("open-settings");
    let handle = ui.read(|app| app.settings_window.unwrap());
    let mut settings = VisualTestContext::from_window(handle.into(), &ui.cx.cx);
    settings.simulate_resize(size(px(700.), px(370.)));
    click(&mut settings, "font-size-18");
    settings.simulate_keystrokes("escape");
    ui.ready();

    ui.click("inspector-file-1-unstaged-0");
    ui.drag_horizontally("inspector-resize", -520.);
    ui.cx.simulate_resize(size(px(1100.), px(700.)));
    let right = ui.cx.debug_bounds("inspector-resize").unwrap().center().x;
    assert!(right <= px(321.));
    for selector in [
        "back-to-graph",
        "Image",
        "Hunk",
        "Inline",
        "Split",
        "unstaged",
        "staged",
    ] {
        let bounds = ui.cx.debug_bounds(selector).unwrap();
        assert!(
            bounds.left() >= px(0.) && bounds.right() <= right,
            "{selector}: {bounds:?}"
        );
    }
    ui.click("Split");
    assert!(ui.cx.debug_bounds("discard-diff-hunk-0").unwrap().right() <= right);
    assert!(ui.cx.debug_bounds("diff-shortened-lines").is_some());
    assert!(ui.read(|app| {
        app.current()
            .unwrap()
            .patch
            .preview
            .lines
            .iter()
            .any(|line| {
                line.kind == '+'
                    && line.text.ends_with('…')
                    && line.text.len() <= 8 * 1024 + "…".len()
            })
    }));
    ui.click("apply-diff-hunk-0");
    assert_eq!(
        git::run(path, &["show", &format!(":{name}")]).unwrap(),
        svg.as_bytes()
    );
}

#[gpui::test]
fn oversized_unstaged_file_has_an_empty_staged_preview(cx: &mut TestAppContext) {
    let dir = repository();
    let path = dir.path();
    fs::OpenOptions::new()
        .write(true)
        .open(path.join("note.txt"))
        .unwrap()
        .set_len(33 * 1024 * 1024)
        .unwrap();
    let mut ui = Workspace::open(cx, &[path]);
    ui.click("inspector-file-1-unstaged-0");
    assert_eq!(
        ui.read(|app| app.current().unwrap().patch.preview.limit),
        Some(git::PreviewLimit::FileSize)
    );
    ui.click("staged");
    assert!(ui.read(|app| {
        let tab = app.current().unwrap();
        tab.staged
            && tab.show_diff
            && tab.patch.preview.limit.is_none()
            && tab.patch.preview.lines.is_empty()
    }));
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
    ui.click("file-view-tree");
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
    ui.click("Image");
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
    ui.click("file-view-list");
    assert!(
        ui.read(|app| app.session.file_view == crate::file_tree::View::List
            && !app.current().unwrap().show_diff)
    );
}

#[gpui::test]
fn markdown_preview_switches_between_rendered_markdown_and_source_diff(cx: &mut TestAppContext) {
    let dir = repository();
    let path = dir.path();
    let name = "README.md";
    fs::write(path.join(name), "# Indexed heading\n").unwrap();
    git(path, &["add", name]);
    fs::write(
        path.join(name),
        concat!(
            "# Working heading\n\n**Bold** and [link](https://example.com).\n\n",
            "- [x] Complete\n\n| Key | Value |\n| --- | --- |\n| A | B |\n\n",
            "```sh\necho test\n```\n",
        ),
    )
    .unwrap();
    let mut ui = Workspace::open(cx, &[path]);
    ui.click("inspector-file-1-unstaged-0");
    assert!(ui.cx.debug_bounds("apply-diff-hunk-0").is_some());
    ui.click("Preview");
    assert!(ui.cx.debug_bounds("markdown-preview").is_some());
    assert!(ui.cx.debug_bounds("markdown-block-4").is_some());
    ui.click("staged");
    assert!(ui.read(|app| {
        let tab = app.current().unwrap();
        tab.staged
            && tab
                .patch
                .preview
                .markdown
                .as_ref()
                .is_some_and(|preview| preview.as_ref().is_ok_and(|doc| doc.blocks.len() == 1))
    }));
    ui.click("Inline");
    assert!(ui.read(|app| {
        app.current()
            .unwrap()
            .patch
            .preview
            .lines
            .iter()
            .any(|line| line.text == "# Indexed heading")
    }));

    ui.click("open-settings");
    let settings_handle = ui.read(|app| app.settings_window.unwrap());
    let mut settings = VisualTestContext::from_window(settings_handle.into(), &ui.cx.cx);
    settings.simulate_resize(size(px(700.), px(370.)));
    click(&mut settings, "font-size-18");
    settings.simulate_keystrokes("escape");
    ui.ready();
    ui.drag_horizontally("inspector-resize", -520.);
    ui.cx.simulate_resize(size(px(1100.), px(700.)));
    let right = ui.cx.debug_bounds("inspector-resize").unwrap().center().x;
    assert!(right <= px(321.));
    for mode in ["Preview", "Hunk", "Inline", "Split"] {
        assert!(ui.cx.debug_bounds(mode).unwrap().right() <= right, "{mode}");
    }
}

#[gpui::test]
fn qa_command_left_in_commit_body_stays_on_the_current_line(cx: &mut TestAppContext) {
    let dir = repository();
    fs::write(dir.path().join("note.txt"), "work\n").unwrap();
    let mut ui = Workspace::open(cx, &[dir.path()]);
    ui.click("commit-draft-scroll");
    ui.cx.simulate_input("件名");
    ui.cx.simulate_keystrokes("enter enter");
    ui.cx.simulate_input("本文");
    ui.cx.simulate_keystrokes("cmd-left");
    ui.cx.simulate_input("追記 ");
    ui.cx.simulate_keystrokes("home cmd-right");
    ui.cx.simulate_input("！");
    ui.cx.cx.read(|cx| {
        let tab = ui.view.read(cx).current().unwrap();
        assert_eq!(
            tab.commit_input.read(cx).content.as_ref(),
            "件名！\n\n追記 本文"
        );
    });
}

#[gpui::test]
fn qa_opening_a_subdirectory_restores_the_repository_draft(cx: &mut TestAppContext) {
    let dir = repository();
    let root = dir.path().canonicalize().unwrap();
    let subdir = root.join("src");
    fs::create_dir(&subdir).unwrap();
    fs::write(subdir.join("note.txt"), "work\n").unwrap();
    let state = tempfile::tempdir().unwrap();
    let session_path = state.path().join("session.json");
    let mut session = Session::default();
    session.commit_drafts.insert(root.clone(), "下書き".into());
    session.save_to(&session_path).unwrap();

    let ui = Workspace::open_with_session(cx, &[&subdir], Some(session_path));
    ui.cx.cx.read(|cx| {
        let tab = ui.view.read(cx).current().unwrap();
        assert_eq!(tab.path, root);
        assert_eq!(tab.commit_input.read(cx).content.as_ref(), "下書き");
    });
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

#[gpui::test]
fn ai_actions_prepare_the_requested_diff_before_sending(cx: &mut TestAppContext) {
    let dir = repository();
    let path = dir.path();
    fs::write(path.join("note.txt"), "staged\n").unwrap();
    git(path, &["add", "note.txt"]);
    fs::write(path.join("note.txt"), "unstaged\n").unwrap();

    let mut ui = Workspace::open_with_session(cx, &[path], Some(path.join("session.json")));
    ui.click("ai-draft-commit");
    wait_for_ai_preview(&mut ui);

    ui.click("inspector-file-1-staged-0");
    ui.click("ai-explain-file");
    wait_for_ai_preview(&mut ui);
    ui.click("ai-explain-hunk-0");
    wait_for_ai_preview(&mut ui);

    ui.click("back-to-graph");
    ui.click("commit-1");
    ui.click("ai-explain-commit");
    wait_for_ai_preview(&mut ui);
}

fn wait_for_ai_preview(ui: &mut Workspace) {
    let handle = ui.read(|app| app.ai_window.unwrap());
    let deadline = Instant::now() + Duration::from_secs(10);
    let mut window = VisualTestContext::from_window(handle.into(), &ui.cx.cx);
    loop {
        window.run_until_parked();
        if window.debug_bounds("ai-send").is_some() {
            assert!(window.debug_bounds("ai-diff-preview").is_some());
            window.simulate_keystrokes("escape");
            return;
        }
        assert!(Instant::now() < deadline, "the AI preview did not load");
        std::thread::sleep(Duration::from_millis(10));
    }
}
