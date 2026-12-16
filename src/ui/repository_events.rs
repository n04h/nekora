use super::{DetailRequest, HistoryPageLoad, Message, Nekora, Notice};
use crate::i18n::{tr, tr_format};
use crate::{
    diff,
    git::{self, Detail, Operation, Repository, Selection},
};
use gpui::Context;

impl Nekora {
    pub(super) fn receive(&mut self, message: Message, cx: &mut Context<Self>) {
        match message {
            Message::Loaded(id, result) => self.repository_loaded(id, result, cx),
            Message::Detail(id, generation, result) => {
                self.detail_loaded(id, generation, result, cx)
            }
            Message::History(id, generation, result) => {
                self.history_loaded(id, generation, result, cx)
            }
            Message::OlderHistory(id, revision, result) => {
                self.older_history_loaded(id, revision, result, cx)
            }
            Message::Patch(id, generation, result) => self.patch_loaded(id, generation, result, cx),
            Message::Operated(id, op, result) => self.operation_finished(id, op, result, cx),
        }
    }
    fn repository_loaded(
        &mut self,
        id: usize,
        result: Result<Repository, String>,
        cx: &mut Context<Self>,
    ) {
        let Some(index) = self.tabs.iter().position(|tab| tab.id == id) else {
            return;
        };
        match result {
            Ok(repo) => {
                if !self.ensure_tab_trusted(id, cx) {
                    return;
                }
                // Only remember an approved identity once Git has successfully
                // opened that same worktree. A recent path alone is never consent.
                let tab = &self.tabs[index];
                if tab.repo.is_none()
                    && tab.path == repo.path
                    && let Some(identity) = &tab.identity
                {
                    self.session
                        .trusted_repositories
                        .insert(repo.path.clone(), identity.clone());
                }
                if let Some(existing) = self
                    .tabs
                    .iter()
                    .find(|t| t.id != id && t.path == repo.path)
                    .map(|t| t.id)
                {
                    self.tabs[index].patch.release_texture(cx);
                    self.tabs.retain(|t| t.id != id);
                    self.active = Some(existing);
                    self.save(cx);
                    return;
                }
                self.session.remember(
                    &repo.path,
                    &repo.branch,
                    repo.commits
                        .iter()
                        .find(|c| c.oid == repo.head)
                        .map(|c| c.subject.as_str())
                        .unwrap_or(tr!("No commits yet", "まだコミットがありません")),
                );
                let tab = &mut self.tabs[index];
                let background = std::mem::take(&mut tab.background_reload);
                if background && tab.show_diff {
                    tab.restore_file = tab
                        .detail
                        .as_ref()
                        .and_then(|d| d.files.get(tab.file))
                        .map(|file| (file.path.clone(), tab.staged));
                    tab.preserve_diff_scroll = true;
                }
                let follow_head = background
                    && !tab.show_diff
                    && tab.message_editor.is_none()
                    && tab.repo.as_ref().is_some_and(|old| {
                        tab.selection == Some(Selection::Commit(old.head.clone()))
                    });
                if tab
                    .repo
                    .as_ref()
                    .is_none_or(|old| old.branch != repo.branch)
                {
                    let mut prefix = String::new();
                    let parts: Vec<_> = repo.branch.split('/').collect();
                    for part in parts.iter().take(parts.len().saturating_sub(1)) {
                        if !prefix.is_empty() {
                            prefix.push('/');
                        }
                        prefix.push_str(part);
                        tab.expanded_branches.insert((false, prefix.clone()));
                    }
                }
                tab.loading = false;
                tab.path = repo.path.clone();
                // The folder chosen by the user can be a subdirectory of this worktree.
                if tab.repo.is_none()
                    && let Some(draft) = self.session.commit_drafts.get(&repo.path)
                {
                    tab.commit_input
                        .update(cx, |input, _| input.set_content(draft));
                }
                let selected = if follow_head
                    || (background
                        && tab.selection == Some(Selection::Working)
                        && repo.changes.is_empty())
                {
                    None
                } else {
                    tab.selection.clone()
                }
                .or_else(|| {
                    if !repo.changes.is_empty() {
                        Some(Selection::Working)
                    } else {
                        repo.commits
                            .iter()
                            .find(|c| c.oid == repo.head)
                            .map(|c| Selection::Commit(c.oid.clone()))
                    }
                })
                .unwrap_or(Selection::Working);
                tab.set_repository(repo);
                self.load_detail(id, selected, DetailRequest::Reload { background }, cx);
                self.save(cx);
            }
            Err(e) => {
                let tab = &mut self.tabs[index];
                tab.loading = false;
                tab.background_reload = false;
                self.notice = Some(Notice::new(
                    tr_format!(
                        "Could not open the repository: {e}",
                        "リポジトリを開けませんでした: {e}"
                    ),
                    true,
                    cx,
                ));
                if tab.repo.is_none() {
                    self.tabs[index].patch.release_texture(cx);
                    self.tabs.retain(|t| t.id != id);
                    if self.active == Some(id) {
                        self.active = None;
                    }
                }
            }
        }
    }

    pub(super) fn detail_loaded(
        &mut self,
        id: usize,
        generation: u64,
        result: Result<Detail, String>,
        cx: &mut Context<Self>,
    ) {
        let Some(tab) = self
            .tabs
            .iter_mut()
            .find(|t| t.id == id && t.generation == generation)
        else {
            return;
        };
        tab.detail_loading = false;
        match result {
            Ok(detail) => {
                if matches!(
                    tab.selection,
                    Some(Selection::Commit(_) | Selection::Stash(_))
                ) {
                    // Annotated tags resolve to their commit, not the tag object.
                    let oid = detail.commit.oid.clone();
                    if let Some(menu) = &mut self.git_action_menu
                        && menu.tab_id == id
                        && matches!(&tab.selection, Some(Selection::Commit(selected)) if selected == &menu.oid)
                    {
                        menu.oid = oid.clone();
                    }
                    tab.selection = Some(if matches!(tab.selection, Some(Selection::Stash(_))) {
                        Selection::Stash(oid.clone())
                    } else {
                        Selection::Commit(oid.clone())
                    });
                    if tab.pending_reveal && !tab.reveal_commit(&oid) {
                        let path = tab.path.clone();
                        let tx = self.tx.clone();
                        std::thread::spawn(move || {
                            let _ = tx.try_send(Message::History(
                                id,
                                generation,
                                git::history_at(&path, &oid).map_err(|e| e.to_string()),
                            ));
                        });
                    }
                }
                let restore_file = tab.restore_file.take();
                let had_file = restore_file.is_some();
                let restore = restore_file.and_then(|(path, staged)| {
                    detail.files.iter().position(|f| f.path == path).map(|i| {
                        let f = &detail.files[i];
                        (
                            i,
                            if staged {
                                f.staged
                            } else {
                                !f.unstaged && f.staged
                            },
                        )
                    })
                });
                tab.detail = Some(detail);
                if let Some((index, staged)) = restore {
                    self.choose_file(id, index, staged, cx);
                } else if had_file {
                    tab.show_diff = false;
                    tab.preserve_diff_scroll = false;
                }
            }
            Err(e) => {
                tab.pending_reveal = false;
                self.notice = Some(Notice::new(e, true, cx));
            }
        }
    }

    fn history_loaded(
        &mut self,
        id: usize,
        generation: u64,
        result: Result<git::HistoryPage, String>,
        cx: &mut Context<Self>,
    ) {
        if let Some(tab) = self
            .tabs
            .iter_mut()
            .find(|t| t.id == id && t.generation == generation && t.pending_reveal)
        {
            tab.pending_reveal = false;
            match result {
                Ok(page) => {
                    let Some(mut repo) = tab.repo.take() else {
                        return;
                    };
                    repo.replace_history(page);
                    tab.set_repository(repo);
                    if let Some(Selection::Commit(oid) | Selection::Stash(oid)) =
                        tab.selection.clone()
                    {
                        tab.reveal_commit(&oid);
                    }
                    self.notice = Some(Notice::new(
                        tr!("Showing history around the selected commit. Press ⌘R to return to the latest commits.", "選択したコミット周辺の履歴を表示しています。⌘Rで最新へ戻ります。").into(),
                        false,
                        cx,
                    ));
                }
                Err(e) => self.notice = Some(Notice::new(e, true, cx)),
            }
        }
    }

    pub(super) fn request_older_history(
        &mut self,
        id: usize,
        revision: u64,
        cx: &mut Context<Self>,
    ) {
        if self.active != Some(id) || !self.query.is_empty() || !self.ensure_tab_trusted(id, cx) {
            return;
        }
        let Some(tab) = self
            .tabs
            .iter_mut()
            .find(|t| t.id == id && t.history_revision == revision)
        else {
            return;
        };
        let (Some(repo), Some(cursor)) = (&tab.repo, tab.older_history_cursor().cloned()) else {
            return;
        };
        let stashes: Vec<_> = repo
            .stashes
            .iter()
            .filter(|stash| !repo.commits.iter().any(|commit| commit.oid == stash.oid))
            .cloned()
            .collect();
        tab.older_history_load = HistoryPageLoad::Loading;
        let path = tab.path.clone();
        let tx = self.tx.clone();
        std::thread::spawn(move || {
            let result = git::older_history(&path, &stashes, cursor).map_err(|e| e.to_string());
            let _ = tx.try_send(Message::OlderHistory(id, revision, result));
        });
        cx.notify();
    }

    fn older_history_loaded(
        &mut self,
        id: usize,
        revision: u64,
        result: Result<git::HistoryPage, String>,
        cx: &mut Context<Self>,
    ) {
        let Some(tab) = self.tabs.iter_mut().find(|tab| {
            tab.id == id
                && tab.history_revision == revision
                && tab.older_history_load == HistoryPageLoad::Loading
        }) else {
            return;
        };
        match result {
            Ok(page) => tab.append_history(page),
            Err(e) => {
                tab.older_history_load = HistoryPageLoad::Failed;
                self.notice = Some(Notice::new(
                    tr_format!(
                        "Could not load older commits. Press ⌘R to retry. {e}",
                        "古い履歴を読み込めませんでした。⌘Rで再読み込みできます。{e}"
                    ),
                    true,
                    cx,
                ));
            }
        }
    }

    fn patch_loaded(
        &mut self,
        id: usize,
        generation: u64,
        result: Result<diff::Preview, String>,
        cx: &mut Context<Self>,
    ) {
        if let Some(tab) = self.tabs.iter_mut().find(|t| t.id == id)
            && tab.patch.complete(generation)
        {
            match result {
                Ok(preview) => {
                    tab.patch.preview = preview;
                    tab.split_scroll.reset(tab.patch.preview.list_len());
                    if let Some(offset) = tab.restore_split_scroll.take() {
                        tab.split_scroll.scroll_to(offset);
                    }
                    if !tab.reveal_ai_line() {
                        self.notice = Some(Notice::new(
                            tr!(
                                "The cited line has changed or is unavailable in this diff.",
                                "参照先の行は変更されたか、この差分では表示できません。"
                            )
                            .into(),
                            true,
                            cx,
                        ));
                    }
                }
                Err(e) => self.notice = Some(Notice::new(e, true, cx)),
            }
        }
    }

    fn operation_finished(
        &mut self,
        id: usize,
        op: Operation,
        result: Result<(String, Option<git::CommitEdit>), String>,
        cx: &mut Context<Self>,
    ) {
        #[cfg(feature = "sparkle")]
        crate::updater::git_busy(self.tabs.iter().any(|tab| tab.id != id && tab.busy));
        if let Some(tab) = self.tabs.iter_mut().find(|t| t.id == id) {
            tab.busy = false;
            match result {
                Ok((output, edit)) => {
                    match &op {
                        Operation::Undo(record) => {
                            tab.undo = None;
                            tab.redo = Some(record.clone());
                            tab.selection = Some(Selection::Working);
                        }
                        Operation::Redo(record) => {
                            tab.redo = None;
                            tab.undo = Some(record.clone());
                            tab.selection = None;
                        }
                        Operation::Commit { .. } => {
                            tab.undo = edit;
                            tab.redo = None;
                        }
                        Operation::Fetch | Operation::Push => {}
                        _ => {
                            tab.undo = None;
                            tab.redo = None;
                        }
                    }
                    let staging = op.is_staging();
                    if (staging || matches!(op, Operation::DiscardHunk { .. })) && tab.show_diff {
                        tab.restore_file = tab
                            .detail
                            .as_ref()
                            .and_then(|d| d.files.get(tab.file))
                            .map(|f| (f.path.clone(), tab.staged));
                    }
                    if !staging {
                        self.notice = Some(Notice::new(
                            match op {
                                Operation::Undo(_) => {
                                    tr!("Undid the commit. The changes are still staged.", "コミットを取り消しました。変更内容はステージに残っています。")
                                }
                                Operation::Redo(_) => tr!("Restored the commit.", "コミットを復元しました。"),
                                Operation::UpdateLocalFromRemote(_)
                                | Operation::DeleteBranch { .. }
                                | Operation::DeleteLocalBranches(_)
                                | Operation::Worktree { .. }
                                | Operation::DiscardHunk { .. } => &output,
                                _ => tr!("Done", "完了しました"),
                            }
                            .into(),
                            false,
                            cx,
                        ));
                    }
                    if let Operation::Commit { message, .. } = &op {
                        tab.commit_input.update(cx, |input, cx| {
                            if input.content.as_ref() == message {
                                input.reset();
                            }
                            cx.notify();
                        });
                    }
                    if matches!(op, Operation::AmendMessage { .. }) {
                        tab.message_editor = None;
                    }
                    if matches!(
                        op,
                        Operation::Commit { .. }
                            | Operation::AmendMessage { .. }
                            | Operation::Rebase { .. }
                            | Operation::ContinueRebase
                            | Operation::AbortRebase
                            | Operation::UpdateLocalFromRemote(_)
                    ) {
                        tab.selection = None;
                        tab.detail = None;
                        tab.patch.release_texture(cx);
                        tab.patch.invalidate();
                    }
                }
                Err(e) => self.notice = Some(Notice::new(e, true, cx)),
            };
            self.reload(id, cx);
            if let Operation::Worktree { target, .. } = &op {
                let affected: Vec<_> = self
                    .tabs
                    .iter()
                    .filter(|tab| {
                        tab.id != id
                            && tab.repo.as_ref().is_some_and(|repo| {
                                repo.worktrees
                                    .iter()
                                    .any(|tree| git::same_path(&tree.path, &target.path))
                            })
                    })
                    .map(|tab| tab.id)
                    .collect();
                for other in affected {
                    if let Some(tab) = self.tabs.iter_mut().find(|tab| tab.id == other) {
                        tab.undo = None;
                        tab.redo = None;
                    }
                    self.reload(other, cx);
                }
            }
        }
    }
}
