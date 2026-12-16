use super::*;

fn bare_repository() -> tempfile::TempDir {
    let remote = tempfile::tempdir().unwrap();
    git(remote.path(), &["init", "--bare", "-b", "main"]);
    git(remote.path(), &["config", "core.hooksPath", "/dev/null"]);
    remote
}

#[gpui::test]
fn stash_and_pop_restore_untracked_and_staged_files(cx: &mut TestAppContext) {
    let dir = repository();
    let path = dir.path();
    fs::write(path.join("note.txt"), "index\n").unwrap();
    git(path, &["add", "note.txt"]);
    fs::write(path.join("new.txt"), "untracked\n").unwrap();
    let before = git(path, &["status", "--porcelain"]);
    let mut ui = Workspace::open(cx, &[path]);
    ui.click("stash");
    assert_eq!(git(path, &["status", "--porcelain"]), "");
    assert!(!git(path, &["stash", "list"]).is_empty());
    ui.click("pop");
    assert_eq!(git(path, &["stash", "list"]), "");
    assert_eq!(git(path, &["status", "--porcelain"]), before);
    assert_eq!(
        fs::read_to_string(path.join("new.txt")).unwrap(),
        "untracked\n"
    );
}

#[gpui::test]
fn fetch_pull_and_push_against_a_local_remote(cx: &mut TestAppContext) {
    let dir = repository();
    let path = dir.path();
    let remote = bare_repository();
    let peer = tempfile::tempdir().unwrap();
    let origin = remote.path().to_str().unwrap();
    git(path, &["remote", "add", "origin", origin]);
    git(path, &["push", "-u", "origin", "main"]);
    git(
        peer.path(),
        &["-c", "core.hooksPath=/dev/null", "clone", origin, "."],
    );
    git(peer.path(), &["config", "core.hooksPath", "/dev/null"]);
    git(
        peer.path(),
        &[
            "-c",
            "user.name=Test",
            "-c",
            "user.email=test@example.invalid",
            "-c",
            "commit.gpgSign=false",
            "commit",
            "--allow-empty",
            "-m",
            "remote change",
        ],
    );
    git(peer.path(), &["push"]);
    let advanced = git(peer.path(), &["rev-parse", "HEAD"]);
    let mut ui = Workspace::open(cx, &[path]);
    ui.click("fetch");
    assert_eq!(git(path, &["rev-parse", "origin/main"]), advanced);
    assert_ne!(git(path, &["rev-parse", "HEAD"]), advanced);
    ui.click("pull");
    assert_eq!(git(path, &["rev-parse", "HEAD"]), advanced);
    git(path, &["commit", "--allow-empty", "-m", "local change"]);
    ui.cx.simulate_keystrokes("cmd-r");
    ui.ready();
    ui.click("push");
    assert_eq!(
        git(remote.path(), &["rev-parse", "main"]),
        git(path, &["rev-parse", "HEAD"])
    );
}

#[gpui::test]
fn branch_tree_cherry_pick_checkout_and_delete(cx: &mut TestAppContext) {
    let dir = repository();
    let path = dir.path();
    git(path, &["switch", "-c", "feature/one"]);
    fs::write(path.join("feature.txt"), "feature\n").unwrap();
    git(path, &["add", "feature.txt"]);
    git(path, &["commit", "-m", "feature commit"]);
    git(path, &["switch", "main"]);
    let mut ui = Workspace::open(cx, &[path]);
    ui.click("branch-tree-1-false-feature");
    ui.context_menu("branch-tree-1-false-feature/one");
    ui.click("git-action-1");
    assert_eq!(git(path, &["show", "HEAD:feature.txt"]), "feature");
    assert_eq!(git(path, &["branch", "--show-current"]), "main");
    ui.context_menu("branch-tree-1-false-feature/one");
    ui.click("git-action-0");
    assert_eq!(git(path, &["branch", "--show-current"]), "feature/one");
    ui.context_menu("branch-tree-1-false-main");
    ui.click("git-action-0");
    // A merged branch can be removed only after confirmation.
    git(path, &["branch", "merged", "HEAD"]);
    ui.cx.simulate_keystrokes("cmd-r");
    ui.ready();
    ui.context_menu("branch-tree-1-false-merged");
    ui.click("delete-branch-false-merged");
    assert!(ui.cx.debug_bounds("unmerged-branch-note").is_none());
    assert_eq!(git(path, &["branch", "--list", "merged"]).trim(), "merged");
    ui.click("confirm-delete-branch");
    assert_eq!(git(path, &["branch", "--list", "merged"]), "");
}

#[gpui::test]
fn local_branch_folder_deletes_only_confirmed_unused_descendants(cx: &mut TestAppContext) {
    let dir = repository();
    let path = dir.path();
    let tree = tempfile::tempdir().unwrap();
    git(path, &["branch", "codex/merged"]);
    git(path, &["branch", "codex-old/keep"]);
    git(path, &["update-ref", "refs/remotes/codex/merged", "HEAD"]);
    git(
        path,
        &[
            "worktree",
            "add",
            "-b",
            "codex/linked",
            tree.path().to_str().unwrap(),
        ],
    );
    git(path, &["switch", "-c", "codex/nested/topic"]);
    git(path, &["commit", "--allow-empty", "-m", "unmerged"]);
    git(path, &["switch", "-c", "codex/current", "main"]);
    let mut ui = Workspace::open(cx, &[path]);

    ui.context_menu("branch-tree-1-true-codex");
    assert!(ui.cx.debug_bounds("delete-local-branches").is_none());
    ui.context_menu("branch-tree-1-false-codex");
    assert!(ui.cx.debug_bounds("git-action-0").is_none());
    ui.click("delete-local-branches");
    assert!(ui.cx.debug_bounds("unmerged-branch-note").is_some());
    ui.click("cancel-delete-local-branches");
    assert!(git::run(path, &["rev-parse", "--verify", "refs/heads/codex/merged"]).is_ok());
    assert!(
        git::run(
            path,
            &["rev-parse", "--verify", "refs/heads/codex/nested/topic"]
        )
        .is_ok()
    );

    ui.context_menu("branch-tree-1-false-codex");
    ui.click("delete-local-branches");
    git(path, &["branch", "codex/added-later"]);
    ui.click("confirm-delete-local-branches");
    assert_eq!(
        git(
            path,
            &[
                "for-each-ref",
                "--format=%(refname)",
                "refs/heads",
                "refs/remotes"
            ]
        ),
        "refs/heads/codex-old/keep\nrefs/heads/codex/added-later\nrefs/heads/codex/current\nrefs/heads/codex/linked\nrefs/heads/main\nrefs/remotes/codex/merged"
    );
}

#[gpui::test]
fn local_branch_folder_disables_deletion_when_all_in_use(cx: &mut TestAppContext) {
    let dir = repository();
    let path = dir.path();
    git(path, &["switch", "-c", "codex/current"]);
    let mut ui = Workspace::open(cx, &[path]);
    ui.context_menu("branch-tree-1-false-codex");
    ui.click("delete-local-branches");
    assert!(
        ui.cx
            .debug_bounds("confirm-delete-local-branches")
            .is_none()
    );
    ui.click("dismiss-git-actions");
    assert_eq!(git(path, &["branch", "--show-current"]), "codex/current");
}

#[gpui::test]
fn unmerged_local_branch_shows_note_and_uses_the_same_delete_button(cx: &mut TestAppContext) {
    let dir = repository();
    let path = dir.path();
    git(path, &["switch", "-c", "topic"]);
    git(path, &["commit", "--allow-empty", "-m", "topic only"]);
    let tip = git(path, &["rev-parse", "topic"]);
    git(path, &["switch", "main"]);
    let mut ui = Workspace::open(cx, &[path]);

    ui.context_menu("branch-tree-1-false-topic");
    ui.click("delete-branch-false-topic");
    assert!(ui.cx.debug_bounds("unmerged-branch-note").is_some());
    ui.click("cancel-delete-branch");
    assert_eq!(git(path, &["rev-parse", "topic"]), tip);

    ui.context_menu("branch-tree-1-false-topic");
    ui.click("delete-branch-false-topic");
    assert!(ui.cx.debug_bounds("unmerged-branch-note").is_some());
    assert_eq!(git(path, &["rev-parse", "topic"]), tip);
    ui.click("confirm-delete-branch");
    assert_eq!(git(path, &["branch", "--list", "topic"]), "");
}

#[gpui::test]
fn worktree_open_lock_detach_and_remove(cx: &mut TestAppContext) {
    let dir = repository();
    let parent = tempfile::tempdir().unwrap();
    let checkout = parent.path().join("linked");
    let path = dir.path();
    git(
        path,
        &[
            "worktree",
            "add",
            "-b",
            "linked",
            checkout.to_str().unwrap(),
        ],
    );
    let mut ui = Workspace::open(cx, &[path]);
    ui.context_menu("worktree-1");
    ui.click("open-worktree");
    assert!(ui.cx.cx.has_pending_prompt());
    assert_eq!(ui.read(|app| app.tabs.len()), 1);
    ui.cx.cx.simulate_prompt_answer("Trust and Open");
    ui.ready();
    assert!(
        ui.read(
            |app| app.tabs.len() == 2 && git::same_path(&app.current().unwrap().path, &checkout)
        )
    );
    ui.cx.simulate_keystrokes("cmd-w");
    ui.ready();
    ui.context_menu("worktree-1");
    ui.click("worktree-action-1");
    assert!(git(path, &["worktree", "list", "--porcelain"]).contains("locked"));
    ui.context_menu("worktree-1");
    ui.click("worktree-action-1");
    assert!(!git(path, &["worktree", "list", "--porcelain"]).contains("locked"));
    ui.context_menu("worktree-1");
    ui.click("worktree-action-0");
    ui.click("confirm-worktree-action");
    assert_eq!(git(&checkout, &["branch", "--show-current"]), "");
    ui.context_menu("worktree-1");
    ui.click("worktree-action-2");
    ui.click("confirm-worktree-action");
    assert!(!checkout.exists());
    assert_eq!(git(path, &["branch", "--list", "linked"]).trim(), "linked");
}

#[gpui::test]
fn stash_inspector_applies_without_dropping_the_entry(cx: &mut TestAppContext) {
    let dir = repository();
    let path = dir.path();
    fs::write(path.join("new.txt"), "saved\n").unwrap();
    git(path, &["stash", "push", "-u", "-m", "saved work"]);
    let stash = git(path, &["rev-parse", "stash"]);
    let mut ui = Workspace::open(cx, &[path]);
    ui.click("stash-0");
    ui.click("apply-stash");
    assert_eq!(fs::read_to_string(path.join("new.txt")).unwrap(), "saved\n");
    assert_eq!(git(path, &["rev-parse", "stash"]), stash);
}

#[gpui::test]
fn cherry_pick_conflict_can_be_aborted_or_resolved(cx: &mut TestAppContext) {
    let dir = repository();
    let path = dir.path();
    git(path, &["switch", "-c", "topic"]);
    fs::write(path.join("note.txt"), "topic\n").unwrap();
    git(path, &["commit", "-am", "topic edit"]);
    git(path, &["switch", "main"]);
    fs::write(path.join("note.txt"), "main\n").unwrap();
    git(path, &["commit", "-am", "main edit"]);
    let original = git(path, &["rev-parse", "HEAD"]);
    let mut ui = Workspace::open(cx, &[path]);
    ui.context_menu("branch-tree-1-false-topic");
    ui.click("git-action-1");
    assert!(!git(path, &["ls-files", "-u"]).is_empty());
    ui.click("cherry-pick-progress");
    ui.click("git-action-3");
    assert_eq!(git(path, &["rev-parse", "HEAD"]), original);
    assert_eq!(git(path, &["status", "--porcelain"]), "");
    ui.context_menu("branch-tree-1-false-topic");
    ui.click("git-action-1");
    fs::write(path.join("note.txt"), "resolved\n").unwrap();
    ui.click("working-tree");
    ui.click("stage-all-files");
    ui.click("cherry-pick-progress");
    ui.click("git-action-2");
    assert_eq!(git(path, &["show", "HEAD:note.txt"]), "resolved");
    assert_eq!(git(path, &["rev-parse", "HEAD^"]), original);
    assert!(!path.join(".git/CHERRY_PICK_HEAD").exists());
}

#[gpui::test]
fn rebase_from_branch_menu_can_be_cancelled_aborted_and_continued(cx: &mut TestAppContext) {
    let dir = repository();
    let path = dir.path();
    git(path, &["switch", "-c", "topic"]);
    fs::write(path.join("note.txt"), "topic\n").unwrap();
    git(path, &["commit", "-am", "topic edit"]);
    let target = git(path, &["rev-parse", "HEAD"]);
    git(path, &["switch", "main"]);
    fs::write(path.join("note.txt"), "main\n").unwrap();
    git(path, &["commit", "-am", "main edit"]);
    let original = git(path, &["rev-parse", "HEAD"]);
    let mut ui = Workspace::open(cx, &[path]);
    ui.context_menu("branch-tree-1-false-topic");
    ui.click("git-action-2");
    ui.click("cancel-rebase");
    assert_eq!(git(path, &["rev-parse", "HEAD"]), original);

    ui.context_menu("branch-tree-1-false-topic");
    ui.click("git-action-2");
    ui.click("confirm-rebase");
    assert!(!git(path, &["ls-files", "-u"]).is_empty());
    ui.click("rebase-progress");
    ui.click("git-action-3");
    assert_eq!(git(path, &["rev-parse", "HEAD"]), original);
    assert_eq!(git(path, &["status", "--porcelain"]), "");

    ui.context_menu("branch-tree-1-false-topic");
    ui.click("git-action-2");
    ui.click("confirm-rebase");
    fs::write(path.join("note.txt"), "resolved\n").unwrap();
    ui.click("working-tree");
    ui.click("stage-all-files");
    ui.click("rebase-progress");
    ui.click("git-action-2");
    assert_eq!(git(path, &["branch", "--show-current"]), "main");
    assert_eq!(git(path, &["rev-parse", "HEAD^"]), target);
    assert_eq!(git(path, &["rev-parse", "topic"]), target);
    assert_eq!(git(path, &["show", "HEAD:note.txt"]), "resolved");
    assert_eq!(git(path, &["log", "-1", "--format=%s"]), "main edit");
    // GPUI keeps debug bounds for previously rendered controls.
    ui.read(|app| {
        let repo = app.current().unwrap().repo.as_ref().unwrap();
        assert!(!repo.rebase_in_progress);
        assert_eq!(repo.branch, "main");
    });
}

#[gpui::test]
fn graph_hover_lists_an_annotated_tag_below_local_and_remote_branches(cx: &mut TestAppContext) {
    let dir = repository();
    let path = dir.path();
    git(path, &["update-ref", "refs/remotes/origin/main", "HEAD"]);
    git(path, &["tag", "-a", "v0.2.0", "-m", "release"]);
    let mut ui = Workspace::open(cx, &[path]);
    let chip = ui.cx.debug_bounds("graph-branch-0").unwrap();
    assert!(ui.cx.debug_bounds("graph-tag-0").is_none());
    ui.cx
        .simulate_mouse_move(chip.center(), None, Modifiers::default());
    ui.cx.executor().advance_clock(Duration::from_millis(600));
    ui.ready();
    let remote = ui.cx.debug_bounds("graph-branch-1").unwrap();
    let tag = ui.cx.debug_bounds("graph-tag-0").unwrap();
    assert!(tag.top() >= remote.bottom());
    ui.context_menu("graph-tag-0");
    ui.read(|app| {
        let menu = app.git_action_menu.as_ref().unwrap();
        assert_eq!(menu.title, "v0.2.0");
        assert!(menu.branch.is_none());
        assert!(menu.delete_branches.is_empty());
    });
}

#[gpui::test]
fn tag_menu_copies_sha_and_checks_out_detached(cx: &mut TestAppContext) {
    let dir = repository();
    let path = dir.path();
    git(path, &["tag", "v1"]);
    let tagged = git(path, &["rev-parse", "HEAD"]);
    git(path, &["commit", "--allow-empty", "-m", "next"]);
    let mut ui = Workspace::open(cx, &[path]);
    ui.context_menu("tag-0");
    ui.click("copy-action-oid");
    assert_eq!(
        ui.cx.read_from_clipboard().unwrap().text().as_deref(),
        Some(tagged.as_str())
    );
    ui.context_menu("tag-0");
    ui.click("git-action-0");
    assert_eq!(git(path, &["branch", "--show-current"]), "");
    assert_eq!(git(path, &["rev-parse", "HEAD"]), tagged);
}

#[gpui::test]
fn qa_sidebar_copies_the_annotated_tags_commit_sha(cx: &mut TestAppContext) {
    let dir = repository();
    let path = dir.path();
    let tagged = git(path, &["rev-parse", "HEAD"]);
    git(path, &["tag", "-a", "v1", "-m", "release"]);
    git(path, &["commit", "--allow-empty", "-m", "next"]);
    let mut ui = Workspace::open(cx, &[path]);
    ui.context_menu("tag-0");
    ui.click("copy-action-oid");
    assert_eq!(
        ui.cx.read_from_clipboard().unwrap().text().as_deref(),
        Some(tagged.as_str()),
        "Copy Commit SHA returned the tag object {}",
        git(path, &["rev-parse", "refs/tags/v1"])
    );
}

#[gpui::test]
fn remote_branch_update_and_confirmed_deletion_preserve_local_branch(cx: &mut TestAppContext) {
    let dir = repository();
    let remote = bare_repository();
    let path = dir.path();
    git(
        path,
        &["remote", "add", "origin", remote.path().to_str().unwrap()],
    );
    git(path, &["push", "origin", "main", "HEAD:refs/heads/topic"]);
    let mut ui = Workspace::open(cx, &[path]);
    ui.click("branch-tree-1-true-origin");
    ui.context_menu("branch-tree-1-true-origin/topic");
    ui.click("git-action-1"); // Update and check out the selected remote branch.
    assert_eq!(git(path, &["branch", "--show-current"]), "topic");
    assert_eq!(
        git(path, &["rev-parse", "--abbrev-ref", "@{upstream}"]),
        "origin/topic"
    );
    ui.context_menu("branch-tree-1-true-origin/topic");
    ui.click("delete-branch-true-origin/topic");
    assert!(ui.cx.debug_bounds("unmerged-branch-note").is_none());
    assert!(!git(remote.path(), &["branch", "--list", "topic"]).is_empty());
    ui.click("confirm-delete-branch");
    assert_eq!(git(remote.path(), &["branch", "--list", "topic"]), "");
    assert_eq!(git(path, &["branch", "--show-current"]), "topic");
}
