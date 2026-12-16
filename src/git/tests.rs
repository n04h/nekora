use super::*;
fn patch(path: &Path, selection: &Selection, file: &FileChange, staged: bool) -> Result<String> {
    patch_with_context(path, selection, file, staged, HUNK_CONTEXT)
}

fn fixture() -> tempfile::TempDir {
    let d = tempfile::tempdir().unwrap();
    run(d.path(), &["init", "-b", "main"]).unwrap();
    run(d.path(), &["config", "user.name", "Test User"]).unwrap();
    run(d.path(), &["config", "user.email", "test@example.invalid"]).unwrap();
    run(d.path(), &["config", "commit.gpgsign", "false"]).unwrap();
    d
}

#[test]
fn followup_stalled_fetch_times_out_and_releases_the_worker() {
    use std::os::unix::fs::PermissionsExt;
    let repo = fixture();
    let path = repo.path();
    let helper = path.join("stalled-upload-pack");
    std::fs::write(&helper, "#!/bin/sh\nsleep 10\n").unwrap();
    std::fs::set_permissions(&helper, std::fs::Permissions::from_mode(0o700)).unwrap();
    let start = Instant::now();
    let error = remote_output(
        path,
        &["fetch", "--upload-pack=./stalled-upload-pack", "."],
        Duration::from_millis(300),
    )
    .unwrap_err();
    assert!(error.to_string().contains("timed out"), "{error}");
    assert!(start.elapsed() < Duration::from_secs(5));
    run(path, &["status", "--short"]).unwrap();
}

#[test]
fn working_changes_keep_staged_and_unstaged_line_counts_separate() {
    let d = fixture();
    let p = d.path();
    let name = "file\tline\nname.txt";
    commit(p, name, "one\ntwo\nthree\n", "base");
    std::fs::write(p.join(name), "one\nthree\nstaged\nmore\n").unwrap();
    run(p, &["add", "--", name]).unwrap();
    std::fs::write(p.join(name), "one\nunstaged\nstaged\nmore\n").unwrap();

    let repo = load(p).unwrap();
    let file = &repo.changes[0];
    assert_eq!(file.path, name);
    assert_eq!(
        file.staged_stats,
        Some(DiffStats {
            added: 2,
            deleted: 1
        })
    );
    assert_eq!(
        file.unstaged_stats,
        Some(DiffStats {
            added: 1,
            deleted: 1
        })
    );
}

#[test]
fn working_rename_counts_use_the_old_and_new_paths_from_git() {
    let d = fixture();
    let p = d.path();
    let old = "old\tname.txt";
    let new = "new\nname.txt";
    commit(p, old, "one\ntwo\nthree\n", "base");
    run(p, &["config", "status.renames", "true"]).unwrap();
    run(p, &["config", "diff.renames", "false"]).unwrap();
    run(p, &["mv", "--", old, new]).unwrap();
    std::fs::write(p.join(new), "one\ntwo\nthree\nfour\n").unwrap();

    let detail = detail(p, &Selection::Working).unwrap();
    let file = &detail.files[0];
    assert_eq!(file.path, new);
    assert_eq!(file.old_path.as_deref(), Some(old));
    assert_eq!(
        file.staged_stats,
        Some(DiffStats {
            added: 0,
            deleted: 0
        })
    );
    assert_eq!(
        file.unstaged_stats,
        Some(DiffStats {
            added: 1,
            deleted: 0
        })
    );
}

#[test]
fn working_counts_include_new_text_and_skip_binary_and_oversized_files() {
    let d = fixture();
    let p = d.path();
    commit(
        p,
        ".gitattributes",
        "forced diff\nopaque -diff\ncustom diff=custom\n",
        "attributes",
    );
    run(p, &["config", "diff.custom.binary", "true"]).unwrap();
    std::fs::write(p.join("new text"), b"one\r\ntwo").unwrap();
    std::fs::write(p.join("binary"), b"\0a\n").unwrap();
    std::fs::write(p.join("forced"), b"\0a\n").unwrap();
    std::fs::write(p.join("opaque"), b"text\n").unwrap();
    std::fs::write(p.join("custom"), b"text\n").unwrap();
    std::fs::File::create(p.join("large"))
        .unwrap()
        .set_len(MAX_DIFF_FILE_BYTES + 1)
        .unwrap();
    std::os::unix::fs::symlink("missing target", p.join("link")).unwrap();

    let detail = detail(p, &Selection::Working).unwrap();
    let counts = |name| {
        detail
            .files
            .iter()
            .find(|file| file.path == name)
            .unwrap()
            .unstaged_stats
    };
    assert_eq!(
        counts("new text"),
        Some(DiffStats {
            added: 2,
            deleted: 0
        })
    );
    assert_eq!(
        counts("forced"),
        Some(DiffStats {
            added: 1,
            deleted: 0
        })
    );
    assert_eq!(
        counts("link"),
        Some(DiffStats {
            added: 1,
            deleted: 0
        })
    );
    for name in ["binary", "opaque", "custom", "large"] {
        assert_eq!(counts(name), None, "{name}");
    }
}

#[test]
fn image_preview_uses_the_selected_snapshot_and_recovers_deleted_content() {
    let d = fixture();
    let p = d.path();
    let name = "図 [1].png";
    commit(p, name, "original", "add image");
    let revision = Selection::Commit(text(p, &["rev-parse", "HEAD"]).unwrap());
    let read = |selection: &Selection, file: &FileChange, staged| {
        preview_bytes(p, selection, file, staged, crate::image_preview::MAX_BYTES)
            .unwrap()
            .unwrap()
    };
    let working = Selection::Working;
    std::fs::write(p.join(name), b"index").unwrap();
    run(p, &["add", "--", name]).unwrap();
    std::fs::write(p.join(name), b"worktree").unwrap();
    let f = status(p).unwrap().remove(0);
    assert_eq!(read(&revision, &f, false), (b"original".to_vec(), false));
    assert_eq!(read(&working, &f, true), (b"index".to_vec(), false));
    assert_eq!(read(&working, &f, false), (b"worktree".to_vec(), false));
    std::fs::remove_file(p.join(name)).unwrap();
    let f = status(p).unwrap().remove(0);
    assert_eq!(read(&working, &f, false), (b"index".to_vec(), true));
    run(p, &["add", "-u"]).unwrap();
    let f = status(p).unwrap().remove(0);
    assert_eq!(read(&working, &f, true), (b"original".to_vec(), true));
    assert!(
        preview_bytes(p, &working, &f, false, crate::image_preview::MAX_BYTES)
            .unwrap()
            .is_none()
    );
    run(p, &["commit", "-m", "delete image"]).unwrap();
    assert_eq!(
        read(&Selection::Commit("HEAD".into()), &f, false),
        (b"original".to_vec(), true)
    );
}

#[test]
fn svg_diff_switches_between_rendered_image_and_source() {
    use crate::diff::{Mode, Preview};
    let d = fixture();
    let p = d.path();
    std::fs::write(
        p.join("folders.svg"),
        include_bytes!("../../assets/icons/folders.svg"),
    )
    .unwrap();
    let file = status(p).unwrap().remove(0);
    let load = |mode| Preview::load(p, &Selection::Working, &file, false, mode).unwrap();
    let image = load(Mode::Image).image.unwrap().unwrap();
    assert_eq!(image.dimensions, (24, 24));
    assert!(
        load(Mode::Hunk)
            .lines
            .iter()
            .any(|l| l.text.contains("<svg"))
    );
    std::fs::write(p.join("folders.svg"), "invalid").unwrap();
    assert!(load(Mode::Image).image.unwrap().is_err());
}

#[test]
fn image_preview_reads_an_untracked_image_from_the_worktree_and_stash() {
    let d = fixture();
    let p = d.path();
    commit(p, "base", "base", "initial");
    std::fs::write(p.join("new.png"), [0, 1, 255]).unwrap();
    let file = status(p).unwrap().remove(0);
    let expected = Some((vec![0, 1, 255], false));
    assert_eq!(
        preview_bytes(
            p,
            &Selection::Working,
            &file,
            false,
            crate::image_preview::MAX_BYTES
        )
        .unwrap(),
        expected
    );
    run(p, &["stash", "push", "-u"]).unwrap();
    let stash = Selection::Stash(text(p, &["rev-parse", "stash"]).unwrap());
    let detail = detail(p, &stash).unwrap();
    assert_eq!(
        preview_bytes(
            p,
            &stash,
            &detail.files[0],
            false,
            crate::image_preview::MAX_BYTES
        )
        .unwrap(),
        expected
    );
}

#[test]
fn markdown_preview_reads_each_selected_snapshot_and_deleted_version() {
    use crate::{
        diff::{Mode, Preview},
        markdown_preview::Node,
    };
    use pulldown_cmark::Tag;

    let d = fixture();
    let p = d.path();
    let name = "notes.MD";
    commit(p, name, "# Original\n", "initial");
    std::fs::write(p.join(name), "# Indexed\n").unwrap();
    run(p, &["add", "--", name]).unwrap();
    std::fs::write(p.join(name), "# Working\n").unwrap();
    let check = |selection: &Selection, staged, title: &str, deleted| {
        let detail = detail(p, selection).unwrap();
        let file = detail.files.iter().find(|file| file.path == name).unwrap();
        let preview = Preview::load(p, selection, file, staged, Mode::Markdown).unwrap();
        let document = preview.markdown.unwrap().unwrap();
        assert_eq!(document.deleted, deleted);
        let [Node::Element(Tag::Heading { .. }, children)] = document.blocks.as_slice() else {
            panic!("expected a heading");
        };
        assert!(matches!(children.as_slice(), [Node::Text(value)] if value.as_ref() == title));
    };
    let working = Selection::Working;
    check(&Selection::Commit("HEAD".into()), false, "Original", false);
    check(&working, true, "Indexed", false);
    check(&working, false, "Working", false);
    std::fs::remove_file(p.join(name)).unwrap();
    check(&working, false, "Indexed", true);
    run(p, &["add", "--", name]).unwrap();
    check(&working, true, "Original", true);
    run(p, &["commit", "-m", "delete note"]).unwrap();
    check(&Selection::Commit("HEAD".into()), false, "Original", true);
    std::fs::write(p.join(name), "# Untracked stash\n").unwrap();
    run(p, &["stash", "push", "--include-untracked"]).unwrap();
    check(
        &Selection::Stash("stash".into()),
        false,
        "Untracked stash",
        false,
    );
}
fn commit_op(path: &Path, message: &str) -> Operation {
    Operation::Commit {
        message: message.into(),
        expected: staged_snapshot(path).unwrap(),
    }
}

fn commit(path: &Path, file: &str, content: &str, message: &str) {
    std::fs::write(path.join(file), content).unwrap();
    operate(path, &Operation::Stage(file.into())).unwrap();
    operate(path, &commit_op(path, message)).unwrap();
}

fn apply_test_hunk(path: &Path, name: &str, staged: bool, index: usize) {
    let file = status(path)
        .unwrap()
        .into_iter()
        .find(|f| f.path == name)
        .unwrap();
    let patch = hunk_patch(path, &file, staged).unwrap();
    operate(
        path,
        &Operation::ApplyHunk {
            file,
            staged,
            expected: patch.patch,
            index,
        },
    )
    .unwrap();
}

fn apply_test_hunk_line(path: &Path, name: &str, staged: bool, kind: char, number: usize) {
    let file = status(path)
        .unwrap()
        .into_iter()
        .find(|file| file.path == name)
        .unwrap();
    let patch = hunk_patch(path, &file, staged).unwrap();
    let mut index = None;
    let mut offset = 0;
    for line in diff_lines(&patch.patch) {
        if line.kind == '@' {
            index = Some(index.map_or(0, |index| index + 1));
            offset = 0;
        }
        if line.kind == kind && (if kind == '+' { line.new } else { line.old }) == Some(number) {
            operate(
                path,
                &Operation::ApplyHunkLine {
                    file,
                    staged,
                    expected: patch.patch,
                    index: index.unwrap(),
                    offset,
                },
            )
            .unwrap();
            return;
        }
        offset += 1;
    }
    panic!("missing {kind} line {number}");
}

#[test]
fn stages_and_unstages_one_replacement_without_moving_neighboring_lines() {
    let d = fixture();
    let p = d.path();
    let name = "同じ Hunk.txt";
    commit(p, name, "start\nA\nB\nC\nend\n", "base");
    let changed = "start\na\nb\nc\nend\n";
    std::fs::write(p.join(name), changed).unwrap();
    apply_test_hunk_line(p, name, false, '+', 3);
    assert_eq!(
        run(p, &["show", &format!(":{name}")]).unwrap(),
        b"start\nA\nb\nC\nend\n"
    );
    run(p, &["add", "--", name]).unwrap();
    apply_test_hunk_line(p, name, true, '-', 3);
    assert_eq!(
        run(p, &["show", &format!(":{name}")]).unwrap(),
        b"start\na\nB\nc\nend\n"
    );
    assert_eq!(std::fs::read_to_string(p.join(name)).unwrap(), changed);
}

#[test]
fn selected_rows_across_hunks_form_one_patch_with_adjusted_line_numbers() {
    use super::partial::HunkLines;

    let d = fixture();
    let p = d.path();
    let name = "ranges.txt";
    let base: String = (1..=40).map(|i| format!("line {i:02}\n")).collect();
    commit(p, name, &base, "base");
    let selected_result = base
        .replace("line 03\n", "line 03\nselected insert\n")
        .replace("line 25\n", "selected replacement\n");
    let work = selected_result.replace("line 26\n", "leave unstaged\n");
    std::fs::write(p.join(name), &work).unwrap();
    let selections = |patch: &HunkPatch| {
        let mut hunks = Vec::<HunkLines>::new();
        let mut index = None;
        let mut offset = 0;
        for line in diff_lines(&patch.patch) {
            if line.kind == '@' {
                index = Some(index.map_or(0, |index| index + 1));
                offset = 0;
            }
            if (line.kind == '+' && line.text.starts_with("selected "))
                || (line.kind == '-' && line.text == "line 25")
            {
                let index = index.unwrap();
                if hunks.last().is_none_or(|hunk| hunk.index != index) {
                    hunks.push(HunkLines {
                        index,
                        offsets: Vec::new(),
                    });
                }
                hunks.last_mut().unwrap().offsets.push(offset);
            }
            offset += 1;
        }
        hunks
    };
    for (staged, expected) in [(false, selected_result.as_str()), (true, base.as_str())] {
        let file = status(p).unwrap().remove(0);
        let patch = hunk_patch(p, &file, staged).unwrap();
        let rows = selections(&patch);
        assert_eq!(rows.len(), 2);
        assert_eq!(
            rows[1].offsets.len(),
            2,
            "both sides of one replacement are selected"
        );
        let patch = patch.selected_lines(&rows, staged).unwrap();
        let mut input = tempfile::NamedTempFile::new().unwrap();
        input.write_all(patch.as_bytes()).unwrap();
        run(
            p,
            &[
                "apply",
                "--cached",
                "--unidiff-zero",
                "--",
                input.path().to_str().unwrap(),
            ],
        )
        .unwrap();
        assert_eq!(
            run(p, &["show", ":ranges.txt"]).unwrap(),
            expected.as_bytes()
        );
        assert_eq!(std::fs::read_to_string(p.join(name)).unwrap(), work);
    }
}

#[test]
fn one_line_operations_preserve_file_presence_and_final_newlines() {
    let d = fixture();
    let p = d.path();
    let name = "space \"name\".txt";
    let original = "one\ntwo\n最後";
    let index_contents = || run(p, &["show", &format!(":{name}")]);
    std::fs::write(p.join(name), original).unwrap();
    apply_test_hunk_line(p, name, false, '+', 3);
    assert_eq!(index_contents().unwrap(), "最後".as_bytes());
    apply_test_hunk_line(p, name, true, '+', 1);
    assert!(index_contents().is_err());
    assert_eq!(std::fs::read_to_string(p.join(name)).unwrap(), original);

    commit(p, name, original, "base");
    std::fs::remove_file(p.join(name)).unwrap();
    apply_test_hunk_line(p, name, false, '-', 2);
    assert_eq!(index_contents().unwrap(), "one\n最後".as_bytes());
    run(p, &["add", "-u"]).unwrap();
    apply_test_hunk_line(p, name, true, '-', 2);
    assert_eq!(index_contents().unwrap(), b"two\n");
    assert!(!p.join(name).exists());
}

#[test]
fn stages_one_unpaired_insertion_after_an_unterminated_line() {
    let d = fixture();
    let p = d.path();
    let name = "no-final-newline";
    commit(p, name, "start\nold", "base");
    std::fs::write(p.join(name), "start\nchanged\nextra").unwrap();
    apply_test_hunk_line(p, name, false, '+', 3);
    assert_eq!(
        run(p, &["show", ":no-final-newline"]).unwrap(),
        b"start\nold\nextra"
    );
}

#[test]
fn staging_one_line_does_not_stage_the_executable_bit() {
    use std::os::unix::fs::PermissionsExt;

    let d = fixture();
    let p = d.path();
    let name = "script";
    commit(p, name, "one\ntwo\n", "base");
    run(p, &["config", "core.filemode", "true"]).unwrap();
    std::fs::write(p.join(name), "first\nsecond\n").unwrap();
    std::fs::set_permissions(p.join(name), std::fs::Permissions::from_mode(0o755)).unwrap();
    apply_test_hunk_line(p, name, false, '+', 1);
    assert_eq!(run(p, &["show", ":script"]).unwrap(), b"first\ntwo\n");
    assert!(
        text(p, &["ls-files", "--stage", "--", name])
            .unwrap()
            .starts_with("100644 ")
    );
    assert_ne!(
        std::fs::metadata(p.join(name))
            .unwrap()
            .permissions()
            .mode()
            & 0o100,
        0
    );
}

#[test]
fn diff_view_hunk_buttons_stage_and_unstage_the_displayed_change_in_every_mode() {
    for mode in [
        crate::diff::Mode::Hunk,
        crate::diff::Mode::Inline,
        crate::diff::Mode::Split,
    ] {
        let d = fixture();
        let p = d.path();
        let base = (1..=50).map(|i| format!("line {i}\n")).collect::<String>();
        commit(p, "a", &base, "base");
        let changed = base
            .replace("line 3\n", "first\n")
            .replace("line 40\n", "last\n");
        std::fs::write(p.join("a"), &changed).unwrap();
        let file = status(p).unwrap().remove(0);
        let canonical = hunk_patch(p, &file, false).unwrap();
        let preview =
            patch_with_context(p, &Selection::Working, &file, false, mode.context()).unwrap();
        let (lines, actions) = crate::diff::staging_lines(&preview, &canonical.patch);
        assert_eq!(
            actions.iter().flatten().copied().collect::<Vec<_>>(),
            vec![0, 1]
        );
        let header = actions.iter().position(|h| *h == Some(1)).unwrap();
        assert!(
            lines[header..]
                .iter()
                .any(|line| line.kind == '+' && line.text == "last")
        );
        operate(
            p,
            &Operation::ApplyHunk {
                file: file.clone(),
                staged: false,
                expected: canonical.patch,
                index: actions[header].unwrap(),
            },
        )
        .unwrap();
        let staged_preview =
            patch_with_context(p, &Selection::Working, &file, true, mode.context()).unwrap();
        assert!(staged_preview.contains("+last"));
        assert!(!staged_preview.contains("+first"));
        let staged = hunk_patch(p, &file, true).unwrap();
        let (_, actions) = crate::diff::staging_lines(&staged_preview, &staged.patch);
        operate(
            p,
            &Operation::ApplyHunk {
                file,
                staged: true,
                expected: staged.patch,
                index: actions.into_iter().flatten().next().unwrap(),
            },
        )
        .unwrap();
        assert!(text(p, &["diff", "--cached"]).unwrap().is_empty());
        assert_eq!(std::fs::read_to_string(p.join("a")).unwrap(), changed);
    }
}

#[test]
fn large_file_hunks_remain_independently_stageable_in_every_diff_mode() {
    for mode in [
        crate::diff::Mode::Hunk,
        crate::diff::Mode::Inline,
        crate::diff::Mode::Split,
    ] {
        let d = fixture();
        let p = d.path();
        let base = (1..=20_000)
            .map(|i| format!("let value_{i:05} = {i}; // original\n"))
            .collect::<String>();
        commit(p, "large.rs", &base, "base");
        let change = |hunk: usize| {
            let line = 400 + hunk * 800;
            (
                format!("let value_{line:05} = {line}; // original\n"),
                format!("let value_{line:05} = 0; // updated hunk {hunk}\n// extra line\n"),
            )
        };
        let mut changed = base.clone();
        for hunk in 0..24 {
            let (old, new) = change(hunk);
            changed = changed.replace(&old, &new);
        }
        std::fs::write(p.join("large.rs"), &changed).unwrap();
        let file = status(p).unwrap().remove(0);
        let apply = |staged, index, count| {
            let preview =
                crate::diff::Preview::load(p, &Selection::Working, &file, staged, mode).unwrap();
            let canonical = preview.staging.unwrap();
            let lines = preview.lines;
            let actions = preview.hunk_actions;
            assert_eq!(canonical.hunks.len(), count);
            assert_eq!(
                actions.iter().flatten().copied().collect::<Vec<_>>(),
                (0..count).collect::<Vec<_>>()
            );
            let header = actions
                .iter()
                .position(|action| *action == Some(index))
                .unwrap();
            assert_eq!(lines[header].kind, '@');
            if mode == crate::diff::Mode::Split {
                assert!(
                    preview
                        .split_rows
                        .contains(&crate::diff::SplitRow::Meta(header))
                );
            }
            operate(
                p,
                &Operation::ApplyHunk {
                    file: file.clone(),
                    staged,
                    expected: canonical.patch.clone(),
                    index: actions[header].unwrap(),
                },
            )
            .unwrap();
        };
        // Stage the middle hunk, then a distant one after the indices shift.
        apply(false, 12, 24);
        let (old, new) = change(12);
        let middle_only = base.replace(&old, &new);
        assert_eq!(
            run(p, &["show", ":large.rs"]).unwrap(),
            middle_only.as_bytes()
        );
        apply(false, 18, 23);
        let (old, new) = change(19);
        assert_eq!(
            run(p, &["show", ":large.rs"]).unwrap(),
            middle_only.replace(&old, &new).as_bytes()
        );
        // Unstage only the first staged hunk; keep all 24 working changes.
        apply(true, 0, 2);
        assert_eq!(
            run(p, &["show", ":large.rs"]).unwrap(),
            base.replace(&old, &new).as_bytes()
        );
        assert_eq!(
            std::fs::read_to_string(p.join("large.rs")).unwrap(),
            changed
        );
    }
}

#[test]
fn oversized_preview_output_is_reported_for_tracked_and_untracked_changes() {
    use crate::diff::{Mode, Preview};

    let d = fixture();
    let p = d.path();
    commit(p, "tracked.txt", "base\n", "base");
    let work = Selection::Working;
    for (name, limit, contents) in [
        (
            "new.txt",
            PreviewLimit::PatchRows,
            "\n".repeat(MAX_PREVIEW_ROWS),
        ),
        (
            "tracked.txt",
            PreviewLimit::PatchBytes,
            "x".repeat(MAX_PREVIEW_BYTES),
        ),
    ] {
        std::fs::write(p.join(name), contents).unwrap();
        let find_file = || {
            status(p)
                .unwrap()
                .into_iter()
                .find(|f| f.path == name)
                .unwrap()
        };
        for staged in [false, true] {
            let file = find_file();
            let first = Preview::load(p, &work, &file, staged, Mode::Hunk).unwrap();
            let full = Preview::load(p, &work, &file, staged, Mode::Split).unwrap();
            for preview in [first, full] {
                assert_eq!(preview.limit, Some(limit), "{name}, staged={staged}");
                assert!(preview.lines.is_empty() && preview.staging.is_none());
            }
            if !staged {
                run(p, &["add", "--", name]).unwrap();
            }
        }
    }
}

#[test]
fn full_context_row_limit_keeps_small_hunks_available_for_staging() {
    use crate::diff::{Mode, Preview};

    let d = fixture();
    let p = d.path();
    let name = "many-lines.txt";
    let before = "a\n".repeat(MAX_PREVIEW_ROWS);
    commit(p, name, &before, "base");
    std::fs::write(p.join(name), &before[..before.len() - 2]).unwrap();
    let file = status(p).unwrap().remove(0);
    let full = Preview::load(p, &Selection::Working, &file, false, Mode::Inline).unwrap();
    assert_eq!(full.limit, Some(PreviewLimit::PatchRows));
    apply_test_hunk(p, name, false, 0);
    assert_eq!(
        run(p, &["show", ":many-lines.txt"]).unwrap().len(),
        before.len() - 2
    );
}

#[test]
fn oversized_sources_are_skipped_before_diffing_worktree_index_and_history() {
    use crate::diff::{Mode, Preview};

    let d = fixture();
    let p = d.path();
    let name = "large.txt";
    // Force a text diff in Git so its own binary heuristic cannot hide the case.
    commit(p, ".gitattributes", "large.txt diff\n", "attributes");
    std::fs::File::create(p.join(name))
        .unwrap()
        .set_len(MAX_DIFF_FILE_BYTES + 1)
        .unwrap();
    let work = Selection::Working;
    let assert_limit = |selection: &Selection, file: &FileChange, staged| {
        let preview = Preview::load(p, selection, file, staged, Mode::Hunk).unwrap();
        assert_eq!(preview.limit, Some(PreviewLimit::FileSize));
    };
    let first = status(p).unwrap().remove(0);
    assert_limit(&work, &first, false);
    run(p, &["add", "--", name]).unwrap();
    assert_limit(&work, &status(p).unwrap().remove(0), true);
    run(p, &["commit", "-m", "large file"]).unwrap();
    std::fs::remove_file(p.join(name)).unwrap();
    assert_limit(&work, &status(p).unwrap().remove(0), false);
    run(p, &["add", "-u"]).unwrap();
    assert_limit(&work, &status(p).unwrap().remove(0), true);
    run(p, &["commit", "-m", "delete large file"]).unwrap();
    for revision in ["HEAD", "HEAD^1"] {
        let selection = Selection::Commit(revision.into());
        let file = detail(p, &selection).unwrap().files[0].clone();
        assert_limit(&selection, &file, false);
    }
}

#[test]
fn staging_and_unstaging_individual_hunks_preserves_other_changes_and_worktree() {
    let d = fixture();
    let p = d.path();
    let base = (1..=70).map(|i| format!("line {i}\n")).collect::<String>();
    commit(p, "a", &base, "base");
    let changed = base
        .replace("line 3\n", "first\nextra\n")
        .replace("line 35\n", "middle\n")
        .replace("line 65\n", "last\n");
    std::fs::write(p.join("a"), &changed).unwrap();
    let file = status(p).unwrap().remove(0);
    assert_eq!(hunk_patch(p, &file, false).unwrap().hunks.len(), 3);
    apply_test_hunk(p, "a", false, 1);
    let middle = base.replace("line 35\n", "middle\n");
    assert_eq!(run(p, &["show", ":a"]).unwrap(), middle.as_bytes());
    apply_test_hunk(p, "a", false, 0);
    assert_eq!(
        run(p, &["show", ":a"]).unwrap(),
        middle.replace("line 3\n", "first\nextra\n").as_bytes()
    );
    apply_test_hunk(p, "a", true, 1);
    assert_eq!(
        run(p, &["show", ":a"]).unwrap(),
        base.replace("line 3\n", "first\nextra\n").as_bytes()
    );
    assert_eq!(std::fs::read_to_string(p.join("a")).unwrap(), changed);
    let f = status(p).unwrap().remove(0);
    assert!(f.staged && f.unstaged);
}

#[test]
fn hunk_staging_handles_quoted_untracked_paths_and_missing_final_newline() {
    let d = fixture();
    let p = d.path();
    commit(p, "base", "base\n", "base");
    let name = "日本語 [file] \"quote\"\t.txt";
    std::fs::write(p.join(name), "追加\nno final newline").unwrap();
    apply_test_hunk(p, name, false, 0);
    assert_eq!(
        run(p, &["show", &format!(":{name}")]).unwrap(),
        "追加\nno final newline".as_bytes()
    );
    apply_test_hunk(p, name, true, 0);
    assert_eq!(status(p).unwrap()[0].status, "??");
    assert_eq!(
        std::fs::read(p.join(name)).unwrap(),
        "追加\nno final newline".as_bytes()
    );
}

#[test]
fn hunk_staging_rejects_stale_diff_and_invalid_selection_without_changing_index() {
    let d = fixture();
    let p = d.path();
    commit(p, "a", "base\n", "base");
    std::fs::write(p.join("a"), "first\n").unwrap();
    let file = status(p).unwrap().remove(0);
    let snapshot = hunk_patch(p, &file, false).unwrap();
    let tree = text(p, &["write-tree"]).unwrap();
    assert!(
        operate(
            p,
            &Operation::ApplyHunk {
                file: file.clone(),
                staged: false,
                expected: snapshot.patch.clone(),
                index: 99
            }
        )
        .is_err()
    );
    std::fs::write(p.join("a"), "second\n").unwrap();
    assert!(
        operate(
            p,
            &Operation::ApplyHunk {
                file,
                staged: false,
                expected: snapshot.patch,
                index: 0
            }
        )
        .unwrap_err()
        .to_string()
        .contains("The diff changed")
    );
    assert_eq!(text(p, &["write-tree"]).unwrap(), tree);
    assert_eq!(std::fs::read_to_string(p.join("a")).unwrap(), "second\n");
}

#[test]
fn discarding_one_hunk_preserves_the_index_other_hunks_and_file_mode() {
    use std::os::unix::fs::PermissionsExt;

    let d = fixture();
    let p = d.path();
    let base: String = (1..=50).map(|n| format!("line {n}\n")).collect();
    let name = "note.txt";
    commit(p, name, &base, "base");
    run(p, &["config", "core.filemode", "true"]).unwrap();
    let file_path = p.join(name);
    let staged = base.replace("line 3\n", "staged\n");
    std::fs::write(&file_path, &staged).unwrap();
    run(p, &["add", "--", name]).unwrap();
    let remaining = staged.replace("line 42\n", "remaining\n");
    let changed = remaining.replace("staged\n", "unstaged on the same line\n");
    std::fs::write(&file_path, changed).unwrap();
    std::fs::set_permissions(&file_path, std::fs::Permissions::from_mode(0o755)).unwrap();
    let file = status(p).unwrap().remove(0);
    let snapshot = hunk_patch(p, &file, false).unwrap();
    let tree = text(p, &["write-tree"]).unwrap();
    assert_eq!(snapshot.hunks.len(), 2);
    operate(
        p,
        &Operation::DiscardHunk {
            file,
            expected: snapshot.patch,
            index: 0,
        },
    )
    .unwrap();
    assert_eq!(std::fs::read_to_string(&file_path).unwrap(), remaining);
    assert_eq!(text(p, &["write-tree"]).unwrap(), tree);
    assert_ne!(
        std::fs::metadata(&file_path).unwrap().permissions().mode() & 0o100,
        0
    );
}

#[test]
fn discarding_file_additions_and_deletions_rechecks_the_preview() {
    let d = fixture();
    let p = d.path();
    commit(p, "deleted", "original\n", "base");
    std::fs::remove_file(p.join("deleted")).unwrap();
    let name = "new \"file\".txt";
    std::fs::write(p.join(name), "before").unwrap();
    let operation = |name: &str| {
        let file = status(p)
            .unwrap()
            .into_iter()
            .find(|f| f.path == name)
            .unwrap();
        let snapshot = hunk_patch(p, &file, false).unwrap();
        Operation::DiscardHunk {
            file,
            expected: snapshot.patch,
            index: 0,
        }
    };
    let tree = text(p, &["write-tree"]).unwrap();
    let stale = operation(name);
    std::fs::write(p.join(name), "after").unwrap();
    assert!(
        operate(p, &stale)
            .unwrap_err()
            .to_string()
            .contains("The diff changed")
    );
    assert_eq!(std::fs::read_to_string(p.join(name)).unwrap(), "after");
    operate(p, &operation(name)).unwrap();
    assert!(!p.join(name).exists());
    operate(p, &operation("deleted")).unwrap();
    assert_eq!(
        std::fs::read_to_string(p.join("deleted")).unwrap(),
        "original\n"
    );
    assert_eq!(text(p, &["write-tree"]).unwrap(), tree);
}

#[test]
fn replacing_a_binary_file_with_a_symlink_has_no_independent_hunk() {
    let d = fixture();
    let p = d.path();
    std::fs::write(p.join("link"), [0, 1, 2]).unwrap();
    run(p, &["add", "--", "link"]).unwrap();
    run(p, &["commit", "-m", "binary"]).unwrap();
    std::fs::remove_file(p.join("link")).unwrap();
    std::os::unix::fs::symlink("missing-target", p.join("link")).unwrap();
    let file = status(p).unwrap().remove(0);
    assert!(hunk_patch(p, &file, false).unwrap().hunks.is_empty());
}

#[test]
fn gitlink_diffs_cannot_be_discarded_as_file_content() {
    let patch = HunkPatch::parse(concat!(
        "diff --git a/module b/module\nindex 123..456 160000\n",
        "--- a/module\n+++ b/module\n@@ -1 +1 @@\n-Subproject commit 123\n+Subproject commit 456\n",
    ).into());
    assert_eq!(patch.hunks.len(), 1);
    assert!(!patch.can_discard());
}

#[test]
fn bulk_staging_handles_many_files_renames_deletions_and_literal_names() {
    let d = fixture();
    let p = d.path();
    commit(p, ".gitignore", "ignored/\n", "ignore rules");
    commit(p, "tracked.txt", "base\n", "tracked");
    commit(p, "deleted.txt", "delete me\n", "deleted");
    commit(p, "old name.txt", "rename me\n", "rename");
    let head = text(p, &["rev-parse", "HEAD"]).unwrap();
    std::fs::write(p.join("tracked.txt"), "staged\n").unwrap();
    operate(p, &Operation::Stage("tracked.txt".into())).unwrap();
    std::fs::write(p.join("tracked.txt"), "latest working version\n").unwrap();
    std::fs::remove_file(p.join("deleted.txt")).unwrap();
    run(p, &["mv", "old name.txt", "renamed file.txt"]).unwrap();
    let mut snapshots = vec![
        (
            "tracked.txt".to_owned(),
            b"latest working version\n".to_vec(),
        ),
        ("renamed file.txt".to_owned(), b"rename me\n".to_vec()),
    ];
    for name in [
        "--option.txt",
        ":(glob)*[1]\n.txt",
        "日本語 file.txt",
        "binary.dat",
    ] {
        let content = vec![0, 1, 255, 10];
        std::fs::write(p.join(name), &content).unwrap();
        snapshots.push((name.into(), content));
    }
    for i in 0..512 {
        let name = format!("nested/group{}/file {i}.rs", i % 8);
        let content = format!("let value = {i};\n").into_bytes();
        std::fs::create_dir_all(p.join(&name).parent().unwrap()).unwrap();
        std::fs::write(p.join(&name), &content).unwrap();
        snapshots.push((name, content));
    }
    std::fs::create_dir(p.join("ignored")).unwrap();
    std::fs::write(p.join("ignored/keep.txt"), "ignored\n").unwrap();
    // Both bulk operations cover the whole repository even from a subdirectory.
    operate(&p.join("nested"), &Operation::StageAll).unwrap();
    assert!(status(p).unwrap().iter().all(|f| f.staged && !f.unstaged));
    let exported = tempfile::tempdir().unwrap();
    run(
        p,
        &[
            "checkout-index",
            "--all",
            &format!("--prefix={}/", exported.path().display()),
        ],
    )
    .unwrap();
    for (name, bytes) in &snapshots {
        assert_eq!(std::fs::read(exported.path().join(name)).unwrap(), *bytes);
    }
    assert!(run(p, &["show", ":deleted.txt"]).is_err());
    assert!(run(p, &["show", ":old name.txt"]).is_err());
    assert!(run(p, &["show", ":ignored/keep.txt"]).is_err());
    operate(&p.join("nested"), &Operation::UnstageAll).unwrap();
    assert!(status(p).unwrap().iter().all(|f| !f.staged));
    assert_eq!(
        text(p, &["write-tree"]).unwrap(),
        text(p, &["rev-parse", "HEAD^{tree}"]).unwrap()
    );
    assert_eq!(text(p, &["rev-parse", "HEAD"]).unwrap(), head);
    for (name, bytes) in &snapshots {
        assert_eq!(std::fs::read(p.join(name)).unwrap(), *bytes);
    }
    assert!(!p.join("deleted.txt").exists());
    assert!(!p.join("old name.txt").exists());
    assert_eq!(
        std::fs::read_to_string(p.join("ignored/keep.txt")).unwrap(),
        "ignored\n"
    );
    operate(p, &Operation::UnstageAll).unwrap();
}

#[test]
fn bulk_unstage_before_first_commit_preserves_edits_and_deleted_files() {
    let d = fixture();
    let p = d.path();
    std::fs::create_dir(p.join("nested")).unwrap();
    std::fs::write(p.join("nested/new.txt"), "initial\n").unwrap();
    std::fs::write(p.join("deleted.txt"), "initial\n").unwrap();
    operate(p, &Operation::StageAll).unwrap();
    std::fs::write(p.join("nested/new.txt"), "later edit\n").unwrap();
    std::fs::remove_file(p.join("deleted.txt")).unwrap();
    operate(&p.join("nested"), &Operation::UnstageAll).unwrap();
    assert!(run(p, &["ls-files", "-z"]).unwrap().is_empty());
    assert!(!has_head(p));
    assert!(!p.join("deleted.txt").exists());
    assert_eq!(
        std::fs::read_to_string(p.join("nested/new.txt")).unwrap(),
        "later edit\n"
    );
    operate(p, &Operation::UnstageAll).unwrap();
    operate(p, &Operation::StageAll).unwrap();
    assert_eq!(
        run(p, &["show", ":nested/new.txt"]).unwrap(),
        b"later edit\n"
    );
}

#[test]
fn bulk_staging_lock_failures_preserve_index_and_working_files() {
    let d = fixture();
    let p = d.path();
    commit(p, "a", "base\n", "base");
    std::fs::write(p.join("a"), "staged\n").unwrap();
    operate(p, &Operation::StageAll).unwrap();
    std::fs::write(p.join("a"), "working\n").unwrap();
    let tree = text(p, &["write-tree"]).unwrap();
    std::fs::write(p.join(".git/index.lock"), "test lock").unwrap();
    for op in [Operation::StageAll, Operation::UnstageAll] {
        assert!(operate(p, &op).is_err());
        assert_eq!(run(p, &["show", ":a"]).unwrap(), b"staged\n");
        assert_eq!(std::fs::read_to_string(p.join("a")).unwrap(), "working\n");
    }
    std::fs::remove_file(p.join(".git/index.lock")).unwrap();
    assert_eq!(text(p, &["write-tree"]).unwrap(), tree);
}

#[test]
fn initial_commit_and_deletion_support_staging_without_touching_worktree() {
    let d = fixture();
    let p = d.path();
    std::fs::write(p.join("a"), "first\n").unwrap();
    apply_test_hunk(p, "a", false, 0);
    std::fs::write(p.join("a"), "later\n").unwrap();
    operate(p, &Operation::Unstage("a".into())).unwrap();
    assert_eq!(status(p).unwrap()[0].status, "??");
    apply_test_hunk(p, "a", false, 0);
    operate(p, &commit_op(p, "最初のコミット\n\n本文")).unwrap();
    assert_eq!(
        text(p, &["show", "-s", "--format=%B", "HEAD"]).unwrap(),
        "最初のコミット\n\n本文"
    );
    std::fs::remove_file(p.join("a")).unwrap();
    apply_test_hunk(p, "a", false, 0);
    assert!(status(p).unwrap()[0].staged);
    apply_test_hunk(p, "a", true, 0);
    assert!(!p.join("a").exists());
    assert_eq!(run(p, &["show", ":a"]).unwrap(), b"later\n");
}

#[test]
fn commit_uses_only_staged_content_and_binary_files_use_whole_file_actions() {
    let d = fixture();
    let p = d.path();
    commit(p, "a", "base\n", "base");
    std::fs::write(p.join("a"), "staged\n").unwrap();
    operate(p, &Operation::Stage("a".into())).unwrap();
    std::fs::write(p.join("a"), "working\n").unwrap();
    std::fs::write(p.join("binary"), [0, 1, 255]).unwrap();
    let file = status(p)
        .unwrap()
        .into_iter()
        .find(|f| f.path == "binary")
        .unwrap();
    assert!(hunk_patch(p, &file, false).unwrap().hunks.is_empty());
    operate(p, &Operation::Stage("binary".into())).unwrap();
    operate(p, &commit_op(p, "staged only")).unwrap();
    assert_eq!(run(p, &["show", "HEAD:a"]).unwrap(), b"staged\n");
    assert_eq!(std::fs::read(p.join("a")).unwrap(), b"working\n");
    assert_eq!(run(p, &["show", "HEAD:binary"]).unwrap(), [0, 1, 255]);
    assert_eq!(status(p).unwrap()[0].status, " M");
}

#[test]
fn unstage_rename_restores_both_index_paths_and_keeps_renamed_worktree_file() {
    let d = fixture();
    let p = d.path();
    commit(p, "old", "content\n", "base");
    run(p, &["mv", "old", "new"]).unwrap();
    operate(p, &Operation::Unstage("new".into())).unwrap();
    assert_eq!(run(p, &["show", ":old"]).unwrap(), b"content\n");
    assert!(run(p, &["show", ":new"]).is_err());
    assert!(!p.join("old").exists());
    assert_eq!(std::fs::read(p.join("new")).unwrap(), b"content\n");
}

#[test]
fn individual_stage_preserves_unselected_files_across_file_directory_changes() {
    let d = fixture();
    let p = d.path();
    commit(p, "entry", "original\n", "base");
    std::fs::remove_file(p.join("entry")).unwrap();
    std::fs::create_dir(p.join("entry")).unwrap();
    std::fs::write(p.join("entry/notes"), "local notes\n").unwrap();
    operate(p, &Operation::Stage("entry".into())).unwrap();
    assert!(run(p, &["ls-files", "-z"]).unwrap().is_empty());
    operate(p, &Operation::Unstage("entry".into())).unwrap();
    assert_eq!(run(p, &["show", ":entry"]).unwrap(), b"original\n");

    operate(p, &Operation::Stage("entry".into())).unwrap();
    operate(p, &Operation::Stage("entry/notes".into())).unwrap();
    // Restoring the old file would evict the staged child. Keep both sides intact.
    let index = run(p, &["write-tree"]).unwrap();
    assert!(operate(p, &Operation::Unstage("entry".into())).is_err());
    assert_eq!(run(p, &["write-tree"]).unwrap(), index);
    assert_eq!(
        std::fs::read(p.join("entry/notes")).unwrap(),
        b"local notes\n"
    );
}

#[test]
fn individual_stage_of_modified_rename_destination_preserves_recreated_source() {
    let d = fixture();
    let p = d.path();
    commit(p, "old", "version one\n", "base");
    run(p, &["mv", "--", "old", "new"]).unwrap();
    std::fs::write(p.join("new"), "version two\n").unwrap();
    std::fs::write(p.join("old"), "new local file\n").unwrap();
    operate(p, &Operation::Stage("new".into())).unwrap();
    assert_eq!(run(p, &["show", ":new"]).unwrap(), b"version two\n");
    assert!(run(p, &["show", ":old"]).is_err());
    assert_eq!(std::fs::read(p.join("old")).unwrap(), b"new local file\n");
}

#[test]
fn status_preserves_utf8_path_identity_and_rejects_unrepresentable_names() {
    use std::{ffi::OsStr, os::unix::ffi::OsStrExt};

    let valid = "変更多様�.txt";
    let data = format!(" M {valid}\0");
    assert_eq!(parse_status(data.as_bytes()).unwrap()[0].path, valid);
    assert!(parse_status(b" M raw\xff\0").is_err());
    assert!(parse_status(b"R  new\0old\xff\0").is_err());

    // The Git index can hold byte paths independently of filesystem encoding.
    let d = fixture();
    let p = d.path();
    commit(p, valid, "base\n", "base");
    std::fs::write(p.join(valid), "working\n").unwrap();
    let blob = text(p, &["rev-parse", &format!("HEAD:{valid}")]).unwrap();
    let out = command(
        p,
        &["update-index", "--add", "--cacheinfo", "100644", &blob],
    )
    .arg(OsStr::from_bytes(b"raw\xff"))
    .output()
    .unwrap();
    checked_stdout(out).unwrap();
    let index = text(p, &["write-tree"]).unwrap();
    assert!(status(p).is_err());
    assert!(changed_files(p, "HEAD", &index, false).is_err());
    assert!(operate(p, &Operation::Stage(valid.into())).is_err());
    assert_eq!(text(p, &["write-tree"]).unwrap(), index);
}

#[test]
fn repository_root_preserves_trailing_whitespace_for_load_and_bulk_unstage() {
    let d = fixture();
    let first = d.path().join("work");
    let second = d.path().join("work \n");
    for directory in [&first, &second] {
        std::fs::create_dir(directory).unwrap();
        run(directory, &["init", "-b", "main"]).unwrap();
        std::fs::write(directory.join("note"), "staged\n").unwrap();
        operate(directory, &Operation::Stage("note".into())).unwrap();
    }
    assert_eq!(load(&second).unwrap().path, second.canonicalize().unwrap());
    operate(&second, &Operation::UnstageAll).unwrap();
    assert!(run(&second, &["ls-files", "-z"]).unwrap().is_empty());
    assert_eq!(run(&first, &["show", ":note"]).unwrap(), b"staged\n");
}

#[test]
fn amend_message_preserves_committed_tree_index_worktree_and_author() {
    let d = fixture();
    let p = d.path();
    commit(p, "a", "base\n", "base");
    commit(p, "b", "original\n", "old subject\n\nold body");
    let head = load(p).unwrap().head;
    let tree = text(p, &["rev-parse", "HEAD^{tree}"]).unwrap();
    let author_and_parents =
        text(p, &["show", "-s", "--format=%an%n%ae%n%aI%n%P", "HEAD"]).unwrap();
    std::fs::write(p.join("a"), "staged\n").unwrap();
    operate(p, &Operation::Stage("a".into())).unwrap();
    let index = text(p, &["write-tree"]).unwrap();
    std::fs::write(p.join("a"), "unstaged\n").unwrap();
    std::fs::write(p.join("untracked"), "keep\n").unwrap();
    let message = "fix: 日本語の件名\n\n本文の1行目\n本文の2行目";
    operate(
        p,
        &Operation::AmendMessage {
            expected_head: head.clone(),
            expected_branch: "main".into(),
            message: message.into(),
        },
    )
    .unwrap();
    let repo = load(p).unwrap();
    assert_ne!(repo.head, head);
    assert_eq!(text(p, &["rev-parse", "HEAD^{tree}"]).unwrap(), tree);
    assert_eq!(text(p, &["write-tree"]).unwrap(), index);
    assert_eq!(
        text(p, &["show", "-s", "--format=%an%n%ae%n%aI%n%P", "HEAD"]).unwrap(),
        author_and_parents
    );
    assert_eq!(std::fs::read_to_string(p.join("a")).unwrap(), "unstaged\n");
    assert_eq!(
        std::fs::read_to_string(p.join("untracked")).unwrap(),
        "keep\n"
    );
    assert_eq!(
        detail(p, &Selection::Commit(repo.head)).unwrap().message,
        message
    );
}

#[test]
fn amend_message_rejects_stale_head_branch_empty_subject_and_in_progress_operations() {
    let d = fixture();
    let p = d.path();
    commit(p, "a", "base\n", "base");
    let old = load(p).unwrap().head;
    let amend = |head: &str, message: &str| Operation::AmendMessage {
        expected_head: head.into(),
        expected_branch: "main".into(),
        message: message.into(),
    };
    run(p, &["switch", "-c", "other"]).unwrap();
    assert!(operate(p, &amend(&old, "changed")).is_err());
    operate(p, &Operation::Checkout("main".into())).unwrap();
    commit(p, "a", "new\n", "external");
    let current = load(p).unwrap().head;
    assert!(operate(p, &amend(&old, "changed")).is_err());
    assert!(operate(p, &amend(&current, "\nbody only")).is_err());
    let marker = text(p, &["rev-parse", "--git-path", "MERGE_HEAD"]).unwrap();
    std::fs::write(p.join(&marker), &old).unwrap();
    assert!(operate(p, &amend(&current, "changed")).is_err());
    std::fs::remove_file(p.join(marker)).unwrap();
    assert_eq!(load(p).unwrap().head, current);
}

#[test]
fn amend_message_supports_root_and_merge_commits_without_changing_parents() {
    let d = fixture();
    let p = d.path();
    commit(p, "a", "base\n", "root");
    for message in ["root renamed", "merge renamed"] {
        let before = load(p).unwrap().head;
        let parents = text(p, &["show", "-s", "--format=%P", "HEAD"]).unwrap();
        operate(
            p,
            &Operation::AmendMessage {
                expected_head: before,
                expected_branch: "main".into(),
                message: message.into(),
            },
        )
        .unwrap();
        assert_eq!(
            text(p, &["show", "-s", "--format=%P", "HEAD"]).unwrap(),
            parents
        );
        if parents.is_empty() {
            run(p, &["switch", "-c", "feature"]).unwrap();
            commit(p, "feature", "feature\n", "feature");
            operate(p, &Operation::Checkout("main".into())).unwrap();
            run(p, &["merge", "--no-ff", "feature", "-m", "merge"]).unwrap();
        }
    }
}

#[test]
fn unsigned_commit_and_working_tree_have_distinct_signature_states() {
    let d = fixture();
    let p = d.path();
    commit(
        p,
        "a",
        "base\n",
        "unsigned\n\ngpgsig -----BEGIN SSH SIGNATURE-----",
    );
    let selection = Selection::Commit(load(p).unwrap().head);
    let signature = detail(p, &selection).unwrap().signature.unwrap();
    assert_eq!(signature.status, SignatureStatus::Unsigned);
    assert!(signature.signer.is_empty());
    assert!(detail(p, &Selection::Working).unwrap().signature.is_none());
}

#[test]
fn ssh_signatures_report_verification_trust_failures_and_tampering() {
    let d = fixture();
    let p = d.path();
    let keys = tempfile::tempdir().unwrap();
    let key = keys.path().join("signing-key");
    let allowed = keys.path().join("allowed-signers");
    let generated = Command::new("ssh-keygen")
        .args(["-q", "-t", "ed25519", "-N", "", "-f"])
        .arg(&key)
        .output()
        .unwrap();
    assert!(generated.status.success());
    let public = std::fs::read_to_string(key.with_extension("pub")).unwrap();
    let trusted = format!("test@example.invalid namespaces=\"git\" {public}");
    std::fs::write(&allowed, &trusted).unwrap();
    for (name, value) in [
        ("gpg.format", "ssh"),
        ("gpg.ssh.program", "ssh-keygen"),
        ("commit.gpgsign", "true"),
        ("user.signingkey", key.to_str().unwrap()),
        ("gpg.ssh.allowedSignersFile", allowed.to_str().unwrap()),
    ] {
        run(p, &["config", name, value]).unwrap();
    }
    commit(p, "a", "signed\n", "signed subject");
    let oid = load(p).unwrap().head;
    let signed = detail(p, &Selection::Commit(oid.clone()))
        .unwrap()
        .signature
        .unwrap();
    assert_eq!(signed.status, SignatureStatus::Verified);
    assert_eq!(signed.format, "SSH");
    assert_eq!(signed.signer, "test@example.invalid");
    assert!(signed.fingerprint.starts_with("SHA256:"));
    assert!(!signed.details.is_empty());

    std::fs::write(&allowed, "").unwrap();
    let untrusted = signature(p, &oid).unwrap();
    assert_ne!(untrusted.status, SignatureStatus::Unsigned);
    assert_ne!(untrusted.status, SignatureStatus::Verified);
    std::fs::write(&allowed, trusted).unwrap();

    let raw = text(p, &["cat-file", "commit", &oid]).unwrap();
    let tampered = keys.path().join("tampered-commit");
    std::fs::write(
        &tampered,
        raw.replace("signed subject", "tampered subject") + "\n",
    )
    .unwrap();
    let tampered_oid = text(
        p,
        &[
            "hash-object",
            "-t",
            "commit",
            "-w",
            tampered.to_str().unwrap(),
        ],
    )
    .unwrap();
    assert_eq!(
        signature(p, &tampered_oid).unwrap().status,
        SignatureStatus::Bad
    );

    run(
        p,
        &[
            "config",
            "gpg.ssh.program",
            keys.path().join("missing-verifier").to_str().unwrap(),
        ],
    )
    .unwrap();
    let unavailable = detail(p, &Selection::Commit(oid))
        .unwrap()
        .signature
        .unwrap();
    assert_eq!(
        unavailable.status,
        SignatureStatus::Unverifiable,
        "{unavailable:?}"
    );
    assert_eq!(unavailable.format, "SSH");
    assert!(!unavailable.details.is_empty());
    run(p, &["config", "gpg.ssh.program", "ssh-keygen"]).unwrap();
    let old = load(p).unwrap().head;
    operate(
        p,
        &Operation::AmendMessage {
            expected_head: old.clone(),
            expected_branch: "main".into(),
            message: "signed amended subject\n\n本文".into(),
        },
    )
    .unwrap();
    let amended = load(p).unwrap().head;
    assert_ne!(amended, old);
    assert_eq!(
        signature(p, &amended).unwrap().status,
        SignatureStatus::Verified
    );
}
#[test]
fn cherry_pick_rechecks_head_after_the_menu_opens() {
    let repo = fixture();
    let p = repo.path();
    commit(p, "file", "one", "first");
    let target = resolve_commit(p, "HEAD").unwrap();
    let op = Operation::CherryPick(target.clone());
    assert!(operate(p, &op).is_err());
    assert_eq!(resolve_commit(p, "HEAD").unwrap(), target);
    assert!(!cherry_pick_in_progress(p));
}

#[test]
fn cherry_pick_applies_a_selected_commit_without_switching_branch() {
    let d = fixture();
    let p = d.path();
    commit(p, "base", "base\n", "base");
    run(p, &["switch", "-c", "feature/pick"]).unwrap();
    commit(p, "feature", "picked\n", "feature change");
    let picked = load(p).unwrap().head;
    operate(p, &Operation::Checkout("main".into())).unwrap();
    commit(p, "main", "main\n", "main change");
    operate(p, &Operation::CherryPick(picked)).unwrap();
    let repo = load(p).unwrap();
    assert_eq!(repo.branch, "main");
    assert_eq!(
        repo.commits
            .iter()
            .find(|c| c.oid == repo.head)
            .unwrap()
            .subject,
        "feature change"
    );
    assert_eq!(
        std::fs::read_to_string(p.join("feature")).unwrap(),
        "picked\n"
    );
    assert!(!repo.cherry_pick_in_progress);
}

#[test]
fn cherry_pick_conflict_can_be_aborted_or_resolved_and_continued() {
    let d = fixture();
    let p = d.path();
    commit(p, "shared", "base\n", "base");
    run(p, &["switch", "-c", "feature"]).unwrap();
    commit(p, "shared", "feature\n", "feature change");
    let picked = load(p).unwrap().head;
    operate(p, &Operation::Checkout("main".into())).unwrap();
    commit(p, "shared", "main\n", "main change");
    let before = load(p).unwrap().head;
    assert!(operate(p, &Operation::CherryPick(picked.clone())).is_err());
    assert!(load(p).unwrap().cherry_pick_in_progress);
    operate(p, &Operation::AbortCherryPick).unwrap();
    assert_eq!(load(p).unwrap().head, before);
    assert_eq!(std::fs::read_to_string(p.join("shared")).unwrap(), "main\n");
    assert!(!load(p).unwrap().cherry_pick_in_progress);
    assert!(operate(p, &Operation::CherryPick(picked)).is_err());
    std::fs::write(p.join("shared"), "resolved\n").unwrap();
    operate(p, &Operation::Stage("shared".into())).unwrap();
    operate(p, &Operation::ContinueCherryPick).unwrap();
    assert!(!load(p).unwrap().cherry_pick_in_progress);
    assert_eq!(text(p, &["show", "HEAD:shared"]).unwrap(), "resolved");
}

#[test]
fn checkout_remote_tracks_branch_and_commit_checkout_is_detached() {
    let d = fixture();
    let p = d.path();
    commit(p, "a", "base\n", "base");
    let oid = load(p).unwrap().head;
    run(
        p,
        &[
            "remote",
            "add",
            "origin",
            "https://example.invalid/repo.git",
        ],
    )
    .unwrap();
    run(p, &["update-ref", "refs/remotes/origin/feature/ui", &oid]).unwrap();
    operate(p, &Operation::CheckoutRemote("origin/feature/ui".into())).unwrap();
    assert_eq!(load(p).unwrap().branch, "feature/ui");
    assert_eq!(
        text(p, &["rev-parse", "--abbrev-ref", "@{upstream}"]).unwrap(),
        "origin/feature/ui"
    );
    operate(p, &Operation::CheckoutCommit(oid.clone())).unwrap();
    assert_eq!(load(p).unwrap().branch, "detached HEAD");
    assert_eq!(load(p).unwrap().head, oid);
    assert!(operate(p, &Operation::CheckoutCommit("--help".into())).is_err());
    assert!(operate(p, &Operation::CherryPick("--help".into())).is_err());
}

fn remote_update_fixture() -> (tempfile::TempDir, tempfile::TempDir, tempfile::TempDir) {
    let server = tempfile::tempdir().unwrap();
    run(server.path(), &["init", "--bare"]).unwrap();
    let seed = fixture();
    commit(seed.path(), "shared", "base\n", "base");
    run(
        seed.path(),
        &["remote", "add", "origin", server.path().to_str().unwrap()],
    )
    .unwrap();
    run(seed.path(), &["push", "origin", "main"]).unwrap();
    run(seed.path(), &["switch", "-c", "feature/ui"]).unwrap();
    run(seed.path(), &["push", "origin", "feature/ui"]).unwrap();
    let client = tempfile::tempdir().unwrap();
    run(
        client.path(),
        &["clone", "-b", "main", server.path().to_str().unwrap(), "."],
    )
    .unwrap();
    for (key, value) in [
        ("user.name", "Test User"),
        ("user.email", "test@example.invalid"),
        ("commit.gpgsign", "false"),
    ] {
        run(client.path(), &["config", key, value]).unwrap();
    }
    (server, seed, client)
}

#[test]
fn remote_checkout_prefers_the_same_name_over_other_tracking_branches() {
    let (_server, seed, client) = remote_update_fixture();
    let p = client.path();
    let remote = "origin/feature/ui";
    let base = resolve_commit(p, remote).unwrap();
    run(p, &["branch", "--track", "alias", remote]).unwrap();
    run(p, &["branch", "--no-track", "feature/ui", remote]).unwrap();
    commit(seed.path(), "next", "new", "advance remote");
    run(seed.path(), &["push", "origin", "feature/ui"]).unwrap();

    operate(p, &Operation::CheckoutRemote(remote.into())).unwrap();
    assert_eq!(
        text(p, &["branch", "--show-current"]).unwrap(),
        "feature/ui"
    );
    assert_eq!(
        text(p, &["rev-parse", "--abbrev-ref", "@{upstream}"]).unwrap(),
        remote
    );
    assert_eq!(resolve_commit(p, remote).unwrap(), base);
    run(p, &["switch", "main"]).unwrap();

    operate(p, &Operation::UpdateLocalFromRemote(remote.into())).unwrap();
    assert_eq!(
        text(p, &["branch", "--show-current"]).unwrap(),
        "feature/ui"
    );
    assert_eq!(
        resolve_commit(p, "HEAD").unwrap(),
        resolve_commit(seed.path(), "HEAD").unwrap()
    );
    assert_eq!(resolve_commit(p, "alias").unwrap(), base);
}

#[test]
fn remote_checkout_without_the_same_name_requires_a_unique_tracking_branch() {
    let (_server, _seed, client) = remote_update_fixture();
    let p = client.path();
    let remote = "origin/feature/ui";
    run(p, &["branch", "--track", "alias", remote]).unwrap();
    run(p, &["branch", "--track", "second", remote]).unwrap();
    for op in [
        Operation::CheckoutRemote(remote.into()),
        Operation::UpdateLocalFromRemote(remote.into()),
    ] {
        assert!(
            operate(p, &op)
                .unwrap_err()
                .to_string()
                .contains("Multiple local branches")
        );
        assert_eq!(text(p, &["branch", "--show-current"]).unwrap(), "main");
    }
    run(p, &["branch", "-d", "second"]).unwrap();
    operate(p, &Operation::CheckoutRemote(remote.into())).unwrap();
    assert_eq!(text(p, &["branch", "--show-current"]).unwrap(), "alias");
}

#[test]
fn remote_double_click_creates_fetches_and_fast_forwards_tracking_branch() {
    let (_server, seed, client) = remote_update_fixture();
    let p = client.path();
    let op = Operation::UpdateLocalFromRemote("origin/feature/ui".into());
    let main = resolve_commit(p, "main").unwrap();
    operate(p, &op).unwrap();
    assert_eq!(load(p).unwrap().branch, "feature/ui");
    assert_eq!(
        text(p, &["rev-parse", "--abbrev-ref", "@{upstream}"]).unwrap(),
        "origin/feature/ui"
    );
    commit(seed.path(), "shared", "remote update\n", "remote update");
    run(seed.path(), &["push", "origin", "feature/ui"]).unwrap();
    std::fs::write(p.join("untracked"), "preserve").unwrap();
    operate(p, &op).unwrap();
    assert_eq!(load(p).unwrap().head, load(seed.path()).unwrap().head);
    assert_eq!(
        std::fs::read_to_string(p.join("shared")).unwrap(),
        "remote update\n"
    );
    assert_eq!(
        std::fs::read_to_string(p.join("untracked")).unwrap(),
        "preserve"
    );
    assert_eq!(resolve_commit(p, "main").unwrap(), main);
    operate(p, &Operation::Checkout("main".into())).unwrap();
    commit(seed.path(), "next", "next\n", "next remote update");
    run(seed.path(), &["push", "origin", "feature/ui"]).unwrap();
    operate(p, &op).unwrap();
    assert_eq!(load(p).unwrap().branch, "feature/ui");
    assert_eq!(load(p).unwrap().head, load(seed.path()).unwrap().head);
    // A differently named tracking branch is preferred; local-only commits are retained.
    run(p, &["branch", "-m", "custom-local"]).unwrap();
    commit(p, "local", "keep\n", "local only");
    let ahead = load(p).unwrap().head;
    operate(p, &Operation::Checkout("main".into())).unwrap();
    operate(p, &op).unwrap();
    assert_eq!(load(p).unwrap().branch, "custom-local");
    assert_eq!(load(p).unwrap().head, ahead);
}

#[test]
fn remote_update_rejects_divergence_and_unrelated_upstream_without_switching() {
    let (_server, seed, client) = remote_update_fixture();
    let p = client.path();
    let op = Operation::UpdateLocalFromRemote("origin/feature/ui".into());
    operate(p, &op).unwrap();
    commit(p, "local", "keep\n", "local only");
    let local = load(p).unwrap().head;
    operate(p, &Operation::Checkout("main".into())).unwrap();
    let head = load(p).unwrap().head;
    commit(seed.path(), "remote", "new\n", "remote only");
    run(seed.path(), &["push", "origin", "feature/ui"]).unwrap();
    assert!(
        operate(p, &op)
            .unwrap_err()
            .to_string()
            .contains("have diverged")
    );
    assert_eq!(load(p).unwrap().branch, "main");
    assert_eq!(load(p).unwrap().head, head);
    assert_eq!(resolve_commit(p, "feature/ui").unwrap(), local);
    run(
        p,
        &["branch", "--set-upstream-to=origin/main", "feature/ui"],
    )
    .unwrap();
    assert!(
        operate(p, &op)
            .unwrap_err()
            .to_string()
            .contains("a different remote")
    );
    assert_eq!(resolve_commit(p, "feature/ui").unwrap(), local);
}

#[test]
fn remote_update_accepts_timestamp_only_changes() {
    let (_server, seed, client) = remote_update_fixture();
    let p = client.path();
    run(p, &["branch", "feature/ui"]).unwrap();
    commit(seed.path(), "shared", "remote\n", "advance remote");
    run(seed.path(), &["push", "origin", "feature/ui"]).unwrap();
    std::fs::File::open(p.join("shared"))
        .unwrap()
        .set_modified(
            std::time::SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(1_700_000_000),
        )
        .unwrap();
    assert!(load(p).unwrap().changes.is_empty());

    operate(
        p,
        &Operation::UpdateLocalFromRemote("origin/feature/ui".into()),
    )
    .unwrap();
    assert_eq!(
        text(p, &["branch", "--show-current"]).unwrap(),
        "feature/ui"
    );
    assert_eq!(
        resolve_commit(p, "HEAD").unwrap(),
        resolve_commit(seed.path(), "HEAD").unwrap()
    );
    assert_eq!(
        std::fs::read_to_string(p.join("shared")).unwrap(),
        "remote\n"
    );
}

#[test]
fn qa_failed_remote_update_leaves_dirty_work_on_the_original_branch() {
    let (_server, seed, client) = remote_update_fixture();
    let p = client.path();
    run(p, &["branch", "feature/ui"]).unwrap();
    std::fs::write(p.join("shared"), "unfinished work\n").unwrap();
    commit(seed.path(), "shared", "remote\n", "remote change");
    run(seed.path(), &["push", "origin", "feature/ui"]).unwrap();

    let op = Operation::UpdateLocalFromRemote("origin/feature/ui".into());
    assert!(operate(p, &op).is_err());
    assert_eq!(
        resolve_commit(p, "origin/feature/ui").unwrap(),
        resolve_commit(seed.path(), "HEAD").unwrap()
    );
    assert_eq!(
        std::fs::read_to_string(p.join("shared")).unwrap(),
        "unfinished work\n"
    );
    assert_eq!(text(p, &["branch", "--show-current"]).unwrap(), "main");
}

#[test]
fn remote_update_restores_branch_or_detached_head_on_late_merge_failure() {
    let (_server, seed, client) = remote_update_fixture();
    let p = client.path();
    let original = resolve_commit(p, "HEAD").unwrap();
    run(p, &["branch", "feature/ui"]).unwrap();
    // Git reads the destination branch's merge options only after switching.
    run(
        p,
        &[
            "config",
            "branch.feature/ui.mergeOptions",
            "--invalid-merge-option",
        ],
    )
    .unwrap();
    commit(seed.path(), "shared", "remote\n", "advance remote");
    run(seed.path(), &["push", "origin", "feature/ui"]).unwrap();
    let op = Operation::UpdateLocalFromRemote("origin/feature/ui".into());
    for branch in ["main", ""] {
        if branch.is_empty() {
            run(p, &["switch", "--detach", &original]).unwrap();
        }
        let error = operate(p, &op).unwrap_err().to_string();
        assert!(error.contains("invalid-merge-option"), "{error}");
        assert_eq!(text(p, &["branch", "--show-current"]).unwrap(), branch);
        assert_eq!(resolve_commit(p, "HEAD").unwrap(), original);
        assert_eq!(resolve_commit(p, "feature/ui").unwrap(), original);
    }
}

#[test]
fn remote_update_preserves_dirty_files_and_blocks_in_progress_operations() {
    let (_server, seed, client) = remote_update_fixture();
    let p = client.path();
    let op = Operation::UpdateLocalFromRemote("origin/feature/ui".into());
    // Existing same-name branch without an upstream is adopted after a successful update.
    run(p, &["branch", "feature/ui"]).unwrap();
    operate(p, &op).unwrap();
    assert_eq!(
        text(p, &["rev-parse", "--abbrev-ref", "@{upstream}"]).unwrap(),
        "origin/feature/ui"
    );
    let before = load(p).unwrap().head;
    std::fs::write(p.join("shared"), "staged\n").unwrap();
    operate(p, &Operation::Stage("shared".into())).unwrap();
    std::fs::write(p.join("shared"), "working\n").unwrap();
    let index = text(p, &["write-tree"]).unwrap();
    commit(seed.path(), "shared", "remote\n", "remote change");
    run(seed.path(), &["push", "origin", "feature/ui"]).unwrap();
    assert!(operate(p, &op).is_err());
    assert_eq!(load(p).unwrap().head, before);
    assert_eq!(text(p, &["write-tree"]).unwrap(), index);
    assert_eq!(
        std::fs::read_to_string(p.join("shared")).unwrap(),
        "working\n"
    );
    std::fs::write(p.join(".git/CHERRY_PICK_HEAD"), &before).unwrap();
    assert!(
        operate(p, &op)
            .unwrap_err()
            .to_string()
            .contains("operation in progress")
    );
    assert!(operate(p, &Operation::UpdateLocalFromRemote("--help".into())).is_err());
}

#[test]
fn remote_update_does_not_change_branch_checked_out_in_another_worktree() {
    let (_server, seed, client) = remote_update_fixture();
    let p = client.path();
    let op = Operation::UpdateLocalFromRemote("origin/feature/ui".into());
    operate(p, &op).unwrap();
    let before = load(p).unwrap().head;
    operate(p, &Operation::Checkout("main".into())).unwrap();
    let tree = tempfile::tempdir().unwrap();
    run(
        p,
        &[
            "worktree",
            "add",
            tree.path().to_str().unwrap(),
            "feature/ui",
        ],
    )
    .unwrap();
    commit(seed.path(), "next", "next\n", "next remote update");
    run(seed.path(), &["push", "origin", "feature/ui"]).unwrap();
    assert!(operate(p, &op).is_err());
    assert_eq!(load(p).unwrap().branch, "main");
    assert_eq!(resolve_commit(p, "feature/ui").unwrap(), before);
    assert_eq!(load(tree.path()).unwrap().head, before);
}

#[test]
fn delete_local_branch_preserves_files_and_rejects_current_unmerged_and_stale_refs() {
    let d = fixture();
    let p = d.path();
    commit(p, "base", "base\n", "base");
    let base = load(p).unwrap().head;
    let deletion = |name: &str, oid: &str, mode| Operation::DeleteBranch {
        name: name.into(),
        mode,
        expected_oid: oid.into(),
    };
    assert!(
        operate(p, &deletion("main", &base, BranchDeletion::Local))
            .unwrap_err()
            .to_string()
            .contains("checked out in a worktree")
    );
    run(p, &["branch", "merged"]).unwrap();
    std::fs::write(p.join("base"), "staged\n").unwrap();
    operate(p, &Operation::Stage("base".into())).unwrap();
    std::fs::write(p.join("base"), "working\n").unwrap();
    let index = text(p, &["write-tree"]).unwrap();
    operate(p, &deletion("merged", &base, BranchDeletion::Local)).unwrap();
    assert!(resolve_commit(p, "refs/heads/merged").is_err());
    assert_eq!(text(p, &["write-tree"]).unwrap(), index);
    assert_eq!(
        std::fs::read_to_string(p.join("base")).unwrap(),
        "working\n"
    );
    run(
        p,
        &[
            "restore",
            "--source=HEAD",
            "--staged",
            "--worktree",
            "--",
            "base",
        ],
    )
    .unwrap();
    run(p, &["switch", "-c", "unmerged"]).unwrap();
    commit(p, "feature", "feature\n", "unmerged feature");
    let feature = load(p).unwrap().head;
    operate(p, &Operation::Checkout("main".into())).unwrap();
    assert!(
        operate(p, &deletion("unmerged", &base, BranchDeletion::Local))
            .unwrap_err()
            .to_string()
            .contains("The branch moved")
    );
    assert!(operate(p, &deletion("unmerged", &feature, BranchDeletion::Local)).is_err());
    assert_eq!(resolve_commit(p, "refs/heads/unmerged").unwrap(), feature);
    assert!(operate(p, &deletion("--help", &base, BranchDeletion::Local)).is_err());
    assert!(operate(p, &deletion("unmerged", &base, BranchDeletion::ForceLocal)).is_err());
    assert_eq!(resolve_commit(p, "refs/heads/unmerged").unwrap(), feature);
    operate(
        p,
        &deletion("unmerged", &feature, BranchDeletion::ForceLocal),
    )
    .unwrap();
    assert!(resolve_commit(p, "refs/heads/unmerged").is_err());
}

#[test]
fn local_branch_folder_validates_all_tips_and_worktrees_before_deleting() {
    let dir = fixture();
    let path = dir.path();
    commit(path, "base", "base", "base");
    let original = resolve_commit(path, "HEAD").unwrap();
    let mut targets = Vec::new();
    for name in ["codex/first", "codex/second"] {
        run(path, &["branch", name]).unwrap();
        targets.push(LocalBranchDeletion {
            name: name.into(),
            expected_oid: original.clone(),
            unmerged: false,
        });
    }
    let op = Operation::DeleteLocalBranches(targets);
    commit(path, "next", "next", "next");
    run(path, &["branch", "-f", "codex/second", "HEAD"]).unwrap();
    assert!(operate(path, &op).is_err());
    assert_eq!(resolve_commit(path, "codex/first").unwrap(), original);
    assert_eq!(
        resolve_commit(path, "codex/second").unwrap(),
        resolve_commit(path, "HEAD").unwrap()
    );

    run(path, &["branch", "-f", "codex/second", &original]).unwrap();
    run(path, &["switch", "codex/second"]).unwrap();
    assert!(operate(path, &op).is_err());
    assert_eq!(resolve_commit(path, "codex/first").unwrap(), original);
    assert_eq!(resolve_commit(path, "codex/second").unwrap(), original);
}

#[test]
fn branch_deletion_checks_the_upstream_then_falls_back_to_head() {
    let d = fixture();
    let p = d.path();
    commit(p, "base", "base", "base");
    run(p, &["branch", "upstream"]).unwrap();
    commit(p, "feature", "feature", "feature");
    run(p, &["branch", "topic"]).unwrap();
    let tip = resolve_commit(p, "topic").unwrap();
    let mode = || local_branch_deletion_mode(p, "topic", &tip).unwrap();

    assert_eq!(mode(), BranchDeletion::Local);
    run(p, &["branch", "--set-upstream-to=upstream", "topic"]).unwrap();
    assert_eq!(mode(), BranchDeletion::ForceLocal);
    run(p, &["branch", "-d", "upstream"]).unwrap();
    assert_eq!(mode(), BranchDeletion::Local);
    run(p, &["branch", "upstream", "topic"]).unwrap();
    run(p, &["switch", "--detach", "HEAD~1"]).unwrap();
    assert_eq!(mode(), BranchDeletion::Local);
    run(p, &["branch", "--unset-upstream", "topic"]).unwrap();
    run(p, &["switch", "--orphan", "empty"]).unwrap();
    assert_eq!(mode(), BranchDeletion::ForceLocal);
}

#[test]
fn rebase_replays_only_the_current_branch_onto_a_remote_tip() {
    let d = fixture();
    let p = d.path();
    commit(p, "base", "base", "base");
    run(p, &["branch", "topic"]).unwrap();
    commit(p, "upstream", "new", "upstream");
    let onto = resolve_commit(p, "HEAD").unwrap();
    run(p, &["update-ref", "refs/remotes/origin/main", &onto]).unwrap();
    run(p, &["switch", "topic"]).unwrap();
    commit(p, "one", "1", "first");
    let first = resolve_commit(p, "HEAD").unwrap();
    run(p, &["branch", "other"]).unwrap();
    commit(p, "two", "2", "second");
    run(p, &["config", "rebase.updateRefs", "true"]).unwrap();
    let op = Operation::Rebase {
        expected_branch: "topic".into(),
        expected_head: resolve_commit(p, "HEAD").unwrap(),
        onto: onto.clone(),
        target_branch: Some(("origin/main".into(), true)),
    };
    operate(p, &op).unwrap();
    assert_eq!(resolve_commit(p, "topic~2").unwrap(), onto);
    assert_eq!(resolve_commit(p, "other").unwrap(), first);
    assert_eq!(
        text(p, &["log", "-2", "--format=%s"]).unwrap(),
        "second\nfirst"
    );
    assert!(!load(p).unwrap().rebase_in_progress);
    assert!(operate(p, &Operation::ContinueRebase).is_err());
    assert!(operate(p, &Operation::AbortRebase).is_err());
}

#[test]
fn rebase_checks_branch_head_target_and_working_tree_before_rewriting() {
    let d = fixture();
    let p = d.path();
    commit(p, "base", "base", "base");
    run(p, &["branch", "topic"]).unwrap();
    commit(p, "target", "target", "target");
    let onto = resolve_commit(p, "HEAD").unwrap();
    run(p, &["switch", "topic"]).unwrap();
    commit(p, "local", "local", "local");
    let tip = resolve_commit(p, "HEAD").unwrap();
    let op = Operation::Rebase {
        expected_branch: "topic".into(),
        expected_head: tip.clone(),
        onto: onto.clone(),
        target_branch: Some(("main".into(), false)),
    };
    run(p, &["switch", "-c", "same-tip"]).unwrap();
    assert!(operate(p, &op).is_err());
    run(p, &["switch", "--detach"]).unwrap();
    assert!(operate(p, &op).is_err());
    run(p, &["switch", "topic"]).unwrap();
    run(p, &["branch", "-f", "main", "HEAD~1"]).unwrap();
    assert!(operate(p, &op).is_err());
    run(p, &["branch", "-f", "main", &onto]).unwrap();
    run(p, &["config", "rebase.autoStash", "true"]).unwrap();
    std::fs::write(p.join("local"), "dirty").unwrap();
    assert!(operate(p, &op).is_err());
    assert_eq!(resolve_commit(p, "HEAD").unwrap(), tip);
    assert_eq!(std::fs::read_to_string(p.join("local")).unwrap(), "dirty");
    commit(p, "local", "updated", "another commit");
    assert!(operate(p, &op).is_err());
    assert_eq!(resolve_commit(p, "HEAD^").unwrap(), tip);
}

#[test]
fn delete_local_branch_rejects_other_worktree() {
    let d = fixture();
    let p = d.path();
    commit(p, "base", "base\n", "base");
    let oid = load(p).unwrap().head;
    let tree = tempfile::tempdir().unwrap();
    run(
        p,
        &[
            "worktree",
            "add",
            "-b",
            "other",
            tree.path().to_str().unwrap(),
        ],
    )
    .unwrap();
    let op = Operation::DeleteBranch {
        name: "other".into(),
        mode: BranchDeletion::ForceLocal,
        expected_oid: oid.clone(),
    };
    assert!(
        operate(p, &op)
            .unwrap_err()
            .to_string()
            .contains("checked out in a worktree")
    );
    assert_eq!(load(tree.path()).unwrap().head, oid);
    assert_eq!(resolve_commit(p, "refs/heads/other").unwrap(), oid);
}

#[test]
fn delete_remote_branch_deletes_server_ref_and_retains_local_branch() {
    let (server, _seed, client) = remote_update_fixture();
    let p = client.path();
    operate(p, &Operation::CheckoutRemote("origin/feature/ui".into())).unwrap();
    let oid = load(p).unwrap().head;
    operate(
        p,
        &Operation::DeleteBranch {
            name: "origin/feature/ui".into(),
            mode: BranchDeletion::Remote,
            expected_oid: oid.clone(),
        },
    )
    .unwrap();
    assert!(resolve_commit(server.path(), "refs/heads/feature/ui").is_err());
    assert!(resolve_commit(p, "refs/remotes/origin/feature/ui").is_err());
    assert_eq!(resolve_commit(p, "refs/heads/feature/ui").unwrap(), oid);
    assert_eq!(load(p).unwrap().branch, "feature/ui");
    assert_eq!(load(p).unwrap().head, oid);
}

#[test]
fn delete_remote_branch_lease_rejects_new_server_commit() {
    let (server, seed, client) = remote_update_fixture();
    let p = client.path();
    let old = resolve_commit(p, "refs/remotes/origin/feature/ui").unwrap();
    commit(seed.path(), "next", "next\n", "another user pushed");
    run(seed.path(), &["push", "origin", "feature/ui"]).unwrap();
    let latest = load(seed.path()).unwrap().head;
    let op = Operation::DeleteBranch {
        name: "origin/feature/ui".into(),
        mode: BranchDeletion::Remote,
        expected_oid: old.clone(),
    };
    assert!(operate(p, &op).is_err());
    assert_eq!(
        resolve_commit(server.path(), "refs/heads/feature/ui").unwrap(),
        latest
    );
    assert_eq!(
        resolve_commit(p, "refs/remotes/origin/feature/ui").unwrap(),
        old
    );
    run(p, &["fetch", "origin"]).unwrap();
    assert!(
        operate(p, &op)
            .unwrap_err()
            .to_string()
            .contains("The branch moved")
    );
    assert_eq!(
        resolve_commit(server.path(), "refs/heads/feature/ui").unwrap(),
        latest
    );
}
#[test]
fn graph_history_includes_detached_worktree_heads_without_duplicate_commits() {
    let d = fixture();
    let p = d.path();
    commit(p, "base", "base\n", "base");
    let base = load(p).unwrap().head;
    let outer = tempfile::tempdir().unwrap();
    let first = outer.path().join("first");
    let second = outer.path().join("second");
    for tree in [&first, &second] {
        run(
            p,
            &[
                "worktree",
                "add",
                "--detach",
                tree.to_str().unwrap(),
                "HEAD",
            ],
        )
        .unwrap();
    }
    let repo = load(p).unwrap();
    assert_eq!(repo.worktrees.len(), 3);
    assert_eq!(repo.commits.len(), 1);
    assert!(repo.worktrees.iter().all(|tree| tree.head == base));
    commit(
        &first,
        "detached",
        "worktree only\n",
        "detached worktree commit",
    );
    let head = load(&first).unwrap().head;
    let repo = load(p).unwrap();
    assert_eq!(repo.head, base);
    assert_eq!(repo.commits.len(), 2);
    assert_eq!(
        repo.commits
            .iter()
            .filter(|commit| commit.oid == head)
            .count(),
        1
    );
    assert!(!repo.branches.iter().any(|branch| branch.oid == head));
    assert!(
        repo.worktrees
            .iter()
            .any(|tree| tree.head == head && tree.branch == "detached HEAD")
    );
    assert!(
        history_at(p, &head)
            .unwrap()
            .commits
            .iter()
            .any(|commit| commit.oid == head)
    );
}

#[test]
fn worktree_detach_releases_branch_and_preserves_index_and_working_files() {
    let d = fixture();
    let p = d.path();
    commit(p, "file", "base\n", "base");
    let outer = tempfile::tempdir().unwrap();
    let linked = outer.path().join("linked worktree");
    run(
        p,
        &["worktree", "add", "-b", "feature", linked.to_str().unwrap()],
    )
    .unwrap();
    let target = worktrees(p)
        .unwrap()
        .into_iter()
        .find(|tree| !tree.main)
        .unwrap();
    let before = load(p).unwrap().head;
    std::fs::write(linked.join("file"), "staged\n").unwrap();
    operate(&linked, &Operation::Stage("file".into())).unwrap();
    std::fs::write(linked.join("file"), "working\n").unwrap();
    std::fs::write(linked.join("untracked"), "keep\n").unwrap();
    let index = text(&linked, &["write-tree"]).unwrap();
    operate(
        p,
        &Operation::Worktree {
            target: target.clone(),
            action: WorktreeAction::Detach,
        },
    )
    .unwrap();
    let updated = load(&linked).unwrap();
    assert_eq!(updated.branch, "detached HEAD");
    assert_eq!(updated.head, target.head);
    assert_eq!(text(&linked, &["write-tree"]).unwrap(), index);
    assert_eq!(
        std::fs::read_to_string(linked.join("file")).unwrap(),
        "working\n"
    );
    assert_eq!(
        std::fs::read_to_string(linked.join("untracked")).unwrap(),
        "keep\n"
    );
    assert_eq!(load(p).unwrap().head, before);
    operate(
        p,
        &Operation::DeleteBranch {
            name: "feature".into(),
            mode: BranchDeletion::Local,
            expected_oid: target.head,
        },
    )
    .unwrap();
    assert!(resolve_commit(p, "refs/heads/feature").is_err());
    assert_eq!(load(&linked).unwrap().branch, "detached HEAD");
}

#[test]
fn worktree_lock_unlock_and_remove_keep_the_branch() {
    let d = fixture();
    let p = d.path();
    commit(p, "file", "base\n", "base");
    let outer = tempfile::tempdir().unwrap();
    let linked = outer.path().join("linked");
    run(
        p,
        &["worktree", "add", "-b", "feature", linked.to_str().unwrap()],
    )
    .unwrap();
    let list = worktrees(p).unwrap();
    let main = list[0].clone();
    let original = list[1].clone();
    assert!(main.main && !original.main);
    assert!(
        operate(
            p,
            &Operation::Worktree {
                target: main.clone(),
                action: WorktreeAction::Remove
            }
        )
        .is_err()
    );
    assert!(
        operate(
            p,
            &Operation::Worktree {
                target: main,
                action: WorktreeAction::Lock
            }
        )
        .is_err()
    );
    assert!(
        operate(
            &linked,
            &Operation::Worktree {
                target: original.clone(),
                action: WorktreeAction::Remove
            }
        )
        .is_err()
    );
    operate(
        p,
        &Operation::Worktree {
            target: original.clone(),
            action: WorktreeAction::Lock,
        },
    )
    .unwrap();
    let locked = worktrees(p).unwrap().remove(1);
    assert!(locked.locked);
    assert!(
        operate(
            p,
            &Operation::Worktree {
                target: locked.clone(),
                action: WorktreeAction::Remove
            }
        )
        .is_err()
    );
    // A stale snapshot must not silently unlock a lock created by someone else.
    assert!(
        operate(
            p,
            &Operation::Worktree {
                target: original,
                action: WorktreeAction::Unlock
            }
        )
        .unwrap_err()
        .to_string()
        .contains("The worktree state changed")
    );
    operate(
        p,
        &Operation::Worktree {
            target: locked,
            action: WorktreeAction::Unlock,
        },
    )
    .unwrap();
    let unlocked = worktrees(p).unwrap().remove(1);
    assert!(!unlocked.locked);
    let head = unlocked.head.clone();
    operate(
        p,
        &Operation::Worktree {
            target: unlocked,
            action: WorktreeAction::Remove,
        },
    )
    .unwrap();
    assert!(!linked.exists());
    assert_eq!(worktrees(p).unwrap().len(), 1);
    assert_eq!(resolve_commit(p, "refs/heads/feature").unwrap(), head);
}

#[test]
fn worktree_operations_reject_dirty_removal_stale_head_and_in_progress_detach() {
    let d = fixture();
    let p = d.path();
    commit(p, "file", "base\n", "base");
    let outer = tempfile::tempdir().unwrap();
    let linked = outer.path().join("linked");
    run(
        p,
        &["worktree", "add", "-b", "feature", linked.to_str().unwrap()],
    )
    .unwrap();
    let target = worktrees(p).unwrap().remove(1);
    std::fs::write(linked.join("file"), "dirty\n").unwrap();
    std::fs::write(linked.join("untracked"), "keep\n").unwrap();
    assert!(
        operate(
            p,
            &Operation::Worktree {
                target: target.clone(),
                action: WorktreeAction::Remove
            }
        )
        .is_err()
    );
    assert_eq!(
        std::fs::read_to_string(linked.join("file")).unwrap(),
        "dirty\n"
    );
    assert_eq!(
        std::fs::read_to_string(linked.join("untracked")).unwrap(),
        "keep\n"
    );
    let marker = text(&linked, &["rev-parse", "--git-path", "MERGE_HEAD"]).unwrap();
    std::fs::write(linked.join(&marker), &target.head).unwrap();
    assert!(
        operate(
            p,
            &Operation::Worktree {
                target: target.clone(),
                action: WorktreeAction::Detach
            }
        )
        .unwrap_err()
        .to_string()
        .contains("operation in progress")
    );
    std::fs::remove_file(linked.join(marker)).unwrap();
    run(&linked, &["config", "user.name", "Test User"]).unwrap();
    run(&linked, &["config", "user.email", "test@example.invalid"]).unwrap();
    run(&linked, &["config", "commit.gpgsign", "false"]).unwrap();
    commit(&linked, "next", "next\n", "new head");
    let head = load(&linked).unwrap().head;
    for action in [WorktreeAction::Detach, WorktreeAction::Remove] {
        assert!(
            operate(
                p,
                &Operation::Worktree {
                    target: target.clone(),
                    action
                }
            )
            .unwrap_err()
            .to_string()
            .contains("The worktree state changed")
        );
        assert_eq!(load(&linked).unwrap().head, head);
        assert_eq!(load(&linked).unwrap().branch, "feature");
    }
}

#[test]
fn missing_worktree_registration_can_be_removed_individually() {
    let d = fixture();
    let p = d.path();
    commit(p, "file", "base\n", "base");
    let outer = tempfile::tempdir().unwrap();
    let linked = outer.path().join("gone");
    run(
        p,
        &["worktree", "add", "-b", "feature", linked.to_str().unwrap()],
    )
    .unwrap();
    let other = outer.path().join("keep");
    run(
        p,
        &["worktree", "add", "-b", "other", other.to_str().unwrap()],
    )
    .unwrap();
    let linked = linked.canonicalize().unwrap();
    std::fs::remove_dir_all(&linked).unwrap();
    let target = worktrees(p)
        .unwrap()
        .into_iter()
        .find(|tree| tree.path == linked)
        .unwrap();
    assert!(target.prunable);
    operate(
        p,
        &Operation::Worktree {
            target,
            action: WorktreeAction::Remove,
        },
    )
    .unwrap();
    assert_eq!(worktrees(p).unwrap().len(), 2);
    assert!(other.exists());
    assert!(resolve_commit(p, "refs/heads/feature").is_ok());
}

#[test]
fn undo_redo_preserves_staged_and_unstaged_content() {
    let d = fixture();
    let p = d.path();
    commit(p, "a", "base\n", "base");
    let before = text(p, &["rev-parse", "HEAD"]).unwrap();
    std::fs::write(p.join("a"), "committed\n").unwrap();
    operate(p, &Operation::Stage("a".into())).unwrap();
    let (_, edit) = operate_recorded(p, &commit_op(p, "next")).unwrap();
    let edit = edit.unwrap();
    std::fs::write(p.join("a"), "unfinished\n").unwrap();
    std::fs::write(p.join("untracked"), "keep me").unwrap();
    operate(p, &Operation::Undo(edit.clone())).unwrap();
    assert_eq!(text(p, &["rev-parse", "HEAD"]).unwrap(), before);
    assert_eq!(text(p, &["show", ":a"]).unwrap(), "committed");
    assert_eq!(
        std::fs::read_to_string(p.join("a")).unwrap(),
        "unfinished\n"
    );
    operate(p, &Operation::Redo(edit.clone())).unwrap();
    assert_eq!(text(p, &["rev-parse", "HEAD"]).unwrap(), edit.after);
    assert_eq!(text(p, &["show", ":a"]).unwrap(), "committed");
    assert_eq!(
        std::fs::read_to_string(p.join("a")).unwrap(),
        "unfinished\n"
    );
    assert_eq!(
        std::fs::read_to_string(p.join("untracked")).unwrap(),
        "keep me"
    );
    assert!(operate(p, &Operation::Redo(edit)).is_err());
}

#[test]
fn undo_rejects_external_branch_index_and_head_changes() {
    let d = fixture();
    let p = d.path();
    commit(p, "a", "base\n", "base");
    std::fs::write(p.join("a"), "next\n").unwrap();
    operate(p, &Operation::Stage("a".into())).unwrap();
    let (_, edit) = operate_recorded(p, &commit_op(p, "next")).unwrap();
    let edit = edit.unwrap();
    run(p, &["switch", "-c", "other"]).unwrap();
    assert!(operate(p, &Operation::Undo(edit.clone())).is_err());
    run(p, &["switch", "main"]).unwrap();
    std::fs::write(p.join("a"), "external staged change\n").unwrap();
    operate(p, &Operation::Stage("a".into())).unwrap();
    assert!(operate(p, &Operation::Undo(edit.clone())).is_err());
    assert_eq!(text(p, &["show", ":a"]).unwrap(), "external staged change");
    operate(p, &commit_op(p, "external")).unwrap();
    let head = text(p, &["rev-parse", "HEAD"]).unwrap();
    assert!(operate(p, &Operation::Undo(edit)).is_err());
    assert_eq!(text(p, &["rev-parse", "HEAD"]).unwrap(), head);
}

#[test]
fn pop_restores_index_worktree_and_untracked_files() {
    let d = fixture();
    let p = d.path();
    commit(p, "a", "base\n", "base");
    std::fs::write(p.join("a"), "staged\n").unwrap();
    operate(p, &Operation::Stage("a".into())).unwrap();
    std::fs::write(p.join("a"), "unstaged\n").unwrap();
    std::fs::write(p.join("new"), "untracked\n").unwrap();
    operate(p, &Operation::Stash).unwrap();
    assert!(load(p).unwrap().changes.is_empty());
    operate(p, &Operation::PopStash).unwrap();
    assert!(load(p).unwrap().stashes.is_empty());
    assert_eq!(text(p, &["show", ":a"]).unwrap(), "staged");
    assert_eq!(std::fs::read_to_string(p.join("a")).unwrap(), "unstaged\n");
    assert_eq!(
        std::fs::read_to_string(p.join("new")).unwrap(),
        "untracked\n"
    );
    assert!(operate(p, &Operation::PopStash).is_err());
}

#[test]
fn conflicting_pop_keeps_stash() {
    let d = fixture();
    let p = d.path();
    commit(p, "a", "base\n", "base");
    std::fs::write(p.join("a"), "stashed\n").unwrap();
    operate(p, &Operation::Stash).unwrap();
    let oid = load(p).unwrap().stashes[0].oid.clone();
    commit(p, "a", "conflicting\n", "conflict");
    assert!(operate(p, &Operation::PopStash).is_err());
    assert_eq!(load(p).unwrap().stashes[0].oid, oid);
}

#[test]
fn reveal_old_branch_remote_and_annotated_tag() {
    use std::io::Write;
    let d = fixture();
    let p = d.path();
    let mut import = command(p, &["fast-import", "--quiet"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut input = import.stdin.take().unwrap();
    for i in 0..620 {
        let message = format!("commit {i}");
        writeln!(
            input,
            "commit refs/heads/main\ncommitter Test <test@example.invalid> {} +0000\ndata {}\n{}\n",
            1_700_000_000 + i,
            message.len(),
            message
        )
        .unwrap();
    }
    drop(input);
    let output = import.wait_with_output().unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let target = text(p, &["rev-parse", "HEAD~510"]).unwrap();
    run(p, &["branch", "old", &target]).unwrap();
    run(p, &["update-ref", "refs/remotes/origin/old", &target]).unwrap();
    run(
        p,
        &[
            "-c",
            "tag.gpgsign=false",
            "tag",
            "-a",
            "old-tag",
            "-m",
            "old tag",
            &target,
        ],
    )
    .unwrap();
    let repo = load(p).unwrap();
    assert_eq!(repo.commits.len(), 500);
    assert!(!repo.commits.iter().any(|c| c.oid == target));
    assert!(repo.branches.iter().any(|b| b.remote && b.oid == target));
    let tag_oid = &repo.tags[0].oid;
    assert_eq!(repo.tags[0].target, target);
    assert_ne!(tag_oid, &target);
    assert_eq!(
        detail(p, &Selection::Commit(tag_oid.clone()))
            .unwrap()
            .commit
            .oid,
        target
    );
    for reference in ["old", "origin/old", tag_oid.as_str()] {
        let history = history_at(p, reference).unwrap().commits;
        assert!(history.len() <= 500);
        assert_eq!(history[100].oid, target);
        assert_eq!(history[100].parents[0], history[101].oid);
        assert_eq!(history.last().unwrap().subject, "commit 0");
    }
    // Moving back to a newer ref restores the initial portion of the graph.
    assert_eq!(history_at(p, "main").unwrap().commits[0].oid, repo.head);
    assert!(history_at(p, "missing-ref").is_err());
    operate(p, &Operation::Checkout("old".into())).unwrap();
    std::fs::write(p.join("saved.txt"), "old stash\n").unwrap();
    let dirty_old = load(p).unwrap();
    assert_eq!(dirty_old.head, target);
    assert!(dirty_old.commits.iter().any(|c| c.oid == target));
    operate(p, &Operation::Stash).unwrap();
    operate(p, &Operation::Checkout("main".into())).unwrap();
    let repo = load(p).unwrap();
    let stash = &repo.stashes[0];
    assert!(!repo.commits.iter().any(|commit| commit.oid == stash.oid));
    let history = history_at(p, &stash.oid).unwrap().commits;
    let snapshot = history
        .iter()
        .position(|commit| commit.oid == stash.oid)
        .unwrap();
    let base = history
        .iter()
        .position(|commit| commit.oid == target)
        .unwrap();
    assert!(snapshot < base);
    assert_eq!(history[snapshot].stash.as_deref(), Some("stash@{0}"));

    let after_jump = history_at(p, "old").unwrap();
    assert!(after_jump.cursor.range.start > 0);
    let search = |query: &str| {
        search_history(
            p,
            &after_jump.cursor,
            &repo.stashes,
            query,
            &AtomicBool::new(false),
        )
        .unwrap()
    };
    let oldest = text(p, &["rev-parse", "main~619"]).unwrap();
    for (query, oid) in [
        ("commit 619", repo.head.as_str()),
        ("commit 0", oldest.as_str()),
        (&target[..12], target.as_str()),
        ("stash@{0}", stash.oid.as_str()),
    ] {
        let matches = search(query);
        assert_eq!(matches.len(), 1, "{query}");
        assert_eq!(matches[0].oid, oid, "{query}");
    }
    assert!(search(&history[snapshot].parents[1]).is_empty());

    // Advancing a ref must not move the boundary of a page already on screen.
    let expected = text(p, &["rev-list", "main"]).unwrap();
    commit(p, "new.txt", "new\n", "new HEAD");
    let cursor = repo.history_cursor.unwrap();
    assert!(cursor.has_older);
    let page = older_history(p, &repo.stashes, cursor).unwrap();
    assert_eq!(page.cursor.range, 0..620);
    assert!(!page.cursor.has_older);
    assert_eq!(
        repo.commits
            .iter()
            .chain(&page.commits)
            .filter(|commit| commit.stash.is_none())
            .map(|commit| commit.oid.as_str())
            .collect::<Vec<_>>(),
        expected.lines().collect::<Vec<_>>()
    );
    assert_eq!(
        page.commits
            .iter()
            .find(|commit| commit.oid == stash.oid)
            .unwrap()
            .stash
            .as_deref(),
        Some("stash@{0}")
    );
}
#[test]
fn empty_repository_and_initial_commit() {
    let d = fixture();
    let p = d.path();
    let repo = load(p).unwrap();
    assert_eq!(repo.branch, "main");
    assert!(repo.commits.is_empty());
    std::fs::write(p.join("first.txt"), "こんにちは\n").unwrap();
    operate(p, &Operation::Stage("first.txt".into())).unwrap();
    operate(p, &Operation::Unstage("first.txt".into())).unwrap();
    assert_eq!(status(p).unwrap()[0].status, "??");
    assert!(p.join("first.txt").exists());
    commit(
        p,
        "first.txt",
        "こんにちは\n",
        "feat: 最初のコミット\n\n日本語の本文",
    );
    let repo = load(p).unwrap();
    assert_eq!(repo.commits.len(), 1);
    assert!(repo.commits[0].body.is_empty());
    let sel = Selection::Commit(repo.commits[0].oid.clone());
    let detail = detail(p, &sel).unwrap();
    assert_eq!(detail.commit.body, "日本語の本文");
    assert_eq!(detail.files.len(), 1);
    assert_eq!(
        detail.files[0].commit_stats,
        Some(DiffStats {
            added: 1,
            deleted: 0
        })
    );
    assert!(
        patch(p, &sel, &detail.files[0], false)
            .unwrap()
            .contains("+こんにちは")
    );
}
#[test]
fn history_lists_large_messages_without_loading_the_body() {
    let repo = fixture();
    let message = repo.path().join(".git/test-message");
    std::fs::write(
        &message,
        format!("summary\n\n{}", "a".repeat(MAX_COMMIT_BYTES)),
    )
    .unwrap();
    run(
        repo.path(),
        &["commit", "--allow-empty", "-F", message.to_str().unwrap()],
    )
    .unwrap();
    let loaded = load(repo.path()).unwrap();
    assert_eq!(loaded.commits[0].subject, "summary");
    assert!(loaded.commits[0].body.is_empty());
    let detail = detail(repo.path(), &Selection::Commit(loaded.head));
    assert!(
        detail
            .err()
            .unwrap()
            .to_string()
            .contains(&history_size_error().to_string())
    );
    assert!(history_bytes(repo.path(), &["rev-parse", "HEAD"], None, 8).is_err());
}

#[test]
fn literal_paths_staging_and_rename() {
    let d = fixture();
    let p = d.path();
    let name = "$(touch danger) [abc]\n日本語.txt";
    commit(p, name, "one\n", "initial");
    std::fs::write(p.join(name), "two\n").unwrap();
    let f = status(p).unwrap().remove(0);
    assert_eq!(f.path, name);
    assert!(f.unstaged);
    assert!(!f.staged);
    assert!(
        patch(p, &Selection::Working, &f, false)
            .unwrap()
            .contains("+two")
    );
    operate(p, &Operation::Stage(name.into())).unwrap();
    let f = status(p).unwrap().remove(0);
    assert!(f.staged);
    assert!(
        patch(p, &Selection::Working, &f, true)
            .unwrap()
            .contains("+two")
    );
    operate(p, &Operation::Unstage(name.into())).unwrap();
    assert!(status(p).unwrap()[0].unstaged);
    assert!(!p.join("danger").exists());
    operate(p, &Operation::Stage(name.into())).unwrap();
    operate(p, &commit_op(p, "update")).unwrap();
    run(p, &["mv", "--", name, "renamed.txt"]).unwrap();
    let f = status(p).unwrap().remove(0);
    assert_eq!(f.path, "renamed.txt");
    assert_eq!(f.old_path.as_deref(), Some(name));
    assert!(
        patch(p, &Selection::Working, &f, true)
            .unwrap()
            .contains("rename")
    );
}
#[test]
fn graph_contains_all_stashes_once_and_omits_internal_snapshots() {
    let d = fixture();
    let p = d.path();
    commit(p, "tracked", "base\n", "base");
    let base = load(p).unwrap().head;
    for n in 0..2 {
        std::fs::write(p.join("tracked"), format!("stash {n}\n")).unwrap();
        operate(p, &Operation::Stage("tracked".into())).unwrap();
        std::fs::write(p.join("untracked"), format!("new {n}\n")).unwrap();
        operate(p, &Operation::Stash).unwrap();
    }
    let repo = load(p).unwrap();
    assert_eq!(repo.commits.len(), 3);
    assert_eq!(repo.commits[0].stash.as_deref(), Some("stash@{0}"));
    assert_eq!(repo.commits[1].stash.as_deref(), Some("stash@{1}"));
    assert_eq!(repo.commits[2].oid, base);
    for stash in &repo.stashes {
        let snapshot = repo
            .commits
            .iter()
            .find(|commit| commit.oid == stash.oid)
            .unwrap();
        assert_eq!(snapshot.stash.as_deref(), Some(stash.name.as_str()));
        assert_eq!(snapshot.parents[0], base);
        assert_eq!(snapshot.parents.len(), 3);
        for internal in snapshot.parents.iter().skip(1) {
            assert!(!repo.commits.iter().any(|commit| commit.oid == *internal));
        }
        let history = history_at(p, &stash.oid).unwrap().commits;
        assert!(history.iter().any(|commit| commit.oid == stash.oid));
        let detail = detail(p, &Selection::Stash(stash.oid.clone())).unwrap();
        assert!(detail.files.iter().any(|file| file.path == "untracked"));
    }
    let dropped = repo.stashes[0].oid.clone();
    run(p, &["stash", "drop", "stash@{0}"]).unwrap();
    let repo = load(p).unwrap();
    assert_eq!(repo.commits.len(), 2);
    assert!(!repo.commits.iter().any(|commit| commit.oid == dropped));
    assert_eq!(repo.commits[0].stash.as_deref(), Some("stash@{0}"));
}

#[test]
fn stash_graph_keeps_base_after_source_branch_is_deleted() {
    let d = fixture();
    let p = d.path();
    commit(p, "base", "base\n", "main base");
    run(p, &["switch", "-c", "temporary"]).unwrap();
    commit(p, "feature", "feature\n", "feature base");
    let base = load(p).unwrap().head;
    std::fs::write(p.join("feature"), "saved\n").unwrap();
    operate(p, &Operation::Stash).unwrap();
    operate(p, &Operation::Checkout("main".into())).unwrap();
    run(p, &["branch", "-D", "temporary"]).unwrap();
    let repo = load(p).unwrap();
    assert_eq!(repo.commits.len(), 3);
    let snapshot = repo
        .commits
        .iter()
        .position(|commit| commit.stash.is_some())
        .unwrap();
    let base = repo
        .commits
        .iter()
        .position(|commit| commit.oid == base)
        .unwrap();
    assert!(snapshot < base);
}

#[test]
fn branches_merge_stash_and_worktree() {
    let d = fixture();
    let p = d.path();
    commit(p, "a", "a\n", "initial");
    run(p, &["switch", "-c", "feature"]).unwrap();
    commit(p, "b", "b\n", "feature");
    operate(p, &Operation::Checkout("main".into())).unwrap();
    commit(p, "c", "c\n", "main");
    run(p, &["merge", "--no-ff", "feature", "-m", "merge feature"]).unwrap();
    std::fs::write(p.join("untracked.txt"), "saved untracked\n").unwrap();
    std::fs::write(p.join("a"), "stashed\n").unwrap();
    operate(p, &Operation::Stash).unwrap();
    let outer = tempfile::tempdir().unwrap();
    let wt = outer.path().join("linked");
    run(p, &["worktree", "add", wt.to_str().unwrap(), "feature"]).unwrap();
    let repo = load(p).unwrap();
    assert_eq!(repo.worktrees.len(), 2);
    assert_eq!(repo.stashes.len(), 1);
    assert!(
        repo.commits
            .iter()
            .any(|c| c.parents.len() == 2 && c.subject == "merge feature")
    );
    let stash = &repo.stashes[0];
    let sel = Selection::Stash(stash.oid.clone());
    let detail = detail(p, &sel).unwrap();
    assert_eq!(detail.files[0].path, "a");
    assert!(
        patch(p, &sel, &detail.files[0], false)
            .unwrap()
            .contains("+stashed")
    );
    let extra = detail
        .files
        .iter()
        .find(|f| f.path == "untracked.txt")
        .unwrap();
    assert!(
        patch(p, &sel, extra, false)
            .unwrap()
            .contains("+saved untracked")
    );
    operate(p, &Operation::ApplyStash(stash.oid.clone())).unwrap();
    assert!(!status(p).unwrap().is_empty());
    assert_eq!(load(p).unwrap().stashes.len(), 1, "apply must retain stash");
    assert_eq!(load(&wt).unwrap().path, wt.canonicalize().unwrap());
}
#[test]
fn full_context_diff_keeps_unchanged_lines_and_header_like_content() {
    let d = fixture();
    let p = d.path();
    let mut before: Vec<String> = (0..100).map(|n| format!("line {n}")).collect();
    before[20] = "-- old text".into();
    commit(p, "file.txt", &before.join("\n"), "initial");
    let mut after = before.clone();
    after[20] = "++ new text".into();
    after[80] = "changed 80".into();
    commit(p, "file.txt", &after.join("\n"), "two separated changes");
    let selection = Selection::Commit("HEAD".into());
    let file = detail(p, &selection).unwrap().files[0].clone();
    let hunks = diff_lines(&patch(p, &selection, &file, false).unwrap());
    assert_eq!(hunks.iter().filter(|l| l.kind == '@').count(), 2);
    assert!(!hunks.iter().any(|l| l.text == "line 0"));
    assert!(
        hunks
            .iter()
            .any(|l| l.kind == '-' && l.text == "-- old text" && l.old == Some(21))
    );
    assert!(
        hunks
            .iter()
            .any(|l| l.kind == '+' && l.text == "++ new text" && l.new == Some(21))
    );
    let full = diff_lines(&patch_with_context(p, &selection, &file, false, 1_000_000).unwrap());
    assert_eq!(full.iter().filter(|l| l.kind == '@').count(), 1);
    assert!(
        full.iter()
            .any(|l| l.text == "line 0" && l.old == Some(1) && l.new == Some(1))
    );
    assert!(
        full.iter()
            .any(|l| l.text == "line 99" && l.new == Some(100))
    );
    assert!(full.iter().any(|l| l.kind == '\\'));
    after[50] = "working change".into();
    std::fs::write(p.join("file.txt"), after.join("\n")).unwrap();
    let file = status(p).unwrap().remove(0);
    let working = patch_with_context(p, &Selection::Working, &file, false, 1_000_000).unwrap();
    assert!(working.contains(" line 0\n"));
    operate(p, &Operation::Stage("file.txt".into())).unwrap();
    let staged = patch_with_context(p, &Selection::Working, &file, true, 1_000_000).unwrap();
    assert_eq!(working, staged);
}
#[test]
fn binary_untracked_and_diff_line_numbers() {
    let d = fixture();
    std::fs::write(d.path().join("binary"), [0, 1, 2]).unwrap();
    let f = status(d.path()).unwrap().remove(0);
    assert!(
        patch(d.path(), &Selection::Working, &f, false)
            .unwrap()
            .contains("Untracked binary file")
    );
    let lines = diff_lines("@@ -4,2 +4,2 @@\n context\n-old\n+new\n");
    assert_eq!((lines[1].old, lines[1].new), (Some(4), Some(4)));
    assert_eq!((lines[2].old, lines[2].new), (Some(5), None));
    assert_eq!((lines[3].old, lines[3].new), (None, Some(5)));
}

#[test]
fn multiple_file_patches_reset_line_numbers_and_keep_metadata_out_of_hunks() {
    let lines = diff_lines(concat!(
        "diff --git a/old b/old\n--- a/old\n+++ /dev/null\n@@ -20 +0,0 @@\n-deleted\n",
        "diff --git a/new b/new\nindex 000..123\n--- /dev/null\n+++ b/new\n@@ -0,0 +1 @@\n+added\n",
    ));
    assert_eq!(lines.len(), 4);
    assert_eq!((lines[1].old, lines[1].new), (Some(20), None));
    assert_eq!((lines[3].old, lines[3].new), (None, Some(1)));
}

#[test]
fn untracked_symlinks_and_invalid_utf8_use_git_preview_semantics() {
    use crate::diff::{Mode, Preview};

    let d = fixture();
    let p = d.path();
    std::os::unix::fs::symlink("missing-target", p.join("link")).unwrap();
    std::fs::write(p.join("non-utf8"), b"before\n\xff\n").unwrap();
    for file in status(p).unwrap() {
        let preview = Preview::load(p, &Selection::Working, &file, false, Mode::Split).unwrap();
        let added = preview.lines.iter().find(|line| line.kind == '+').unwrap();
        if file.path == "link" {
            assert_eq!(added.text, "missing-target");
        } else {
            assert!(preview.lines.iter().any(|line| line.text == "�"));
            assert!(preview.staging.is_none());
        }
    }
}

#[test]
fn local_remote_fetch_pull_push() {
    let d = fixture();
    let p = d.path();
    commit(p, "a", "one\n", "initial");
    let remote = tempfile::tempdir().unwrap();
    run(remote.path(), &["init", "--bare", "-b", "main"]).unwrap();
    run(
        p,
        &["remote", "add", "origin", remote.path().to_str().unwrap()],
    )
    .unwrap();
    run(p, &["push", "-u", "origin", "main"]).unwrap();
    commit(p, "a", "two\n", "second");
    operate(p, &Operation::Push).unwrap();
    operate(p, &Operation::Fetch).unwrap();
    operate(p, &Operation::Pull).unwrap();
    let repo = load(p).unwrap();
    assert!(
        repo.branches
            .iter()
            .any(|b| b.remote && b.name == "origin/main")
    );
}
