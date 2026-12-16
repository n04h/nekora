use super::{
    CONTROL, GitActionMenu, LINE, MINT, Nekora, Notice, PANEL, ToolbarHint, branch_label, button,
    button_control, column, icon, muted, row, shorten_path,
};
use crate::git::{self, BranchDeletion, Operation};
use crate::i18n::{tr, tr_format};
use gpui::{prelude::*, *};

#[derive(Default)]
pub(super) struct LocalBranchFolder {
    targets: Vec<git::LocalBranchDeletion>,
    in_use: Vec<String>,
}

impl Nekora {
    pub(super) fn open_worktree_actions(
        &mut self,
        tab_id: usize,
        target: git::Worktree,
        position: Point<Pixels>,
        cx: &mut Context<Self>,
    ) {
        self.branch_menu = false;
        self.hovered_graph_ref = None;
        self.git_action_menu = Some(GitActionMenu {
            tab_id,
            position,
            title: target.path.display().to_string(),
            oid: target.head.clone(),
            branch: None,
            delete_branches: vec![],
            local_folder: None,
            confirmation: None,
            merge_check: None,
            worktree: Some(target),
            diff_hunk: None,
        });
        cx.notify();
    }

    pub(super) fn worktree_actions(
        &self,
        menu: &GitActionMenu,
        target: &git::Worktree,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        use git::WorktreeAction;
        let id = menu.tab_id;
        let Some(owner) = self.current().filter(|tab| tab.id == id) else {
            return div().into_any_element();
        };
        let opened = self
            .tabs
            .iter()
            .find(|tab| git::same_path(&tab.path, &target.path));
        let ready =
            !owner.busy && !owner.loading && !opened.is_some_and(|tab| tab.busy || tab.loading);
        let exists = !target.prunable && target.path.is_dir();
        if let Some(op @ Operation::Worktree { action, .. }) = &menu.confirmation {
            let remove = matches!(action, WorktreeAction::Remove);
            let op = op.clone();
            let can_run =
                ready && (!remove || (opened.is_none() && !target.main && !target.locked));
            return div().id("worktree-confirmation-overlay").absolute().inset_0().occlude()
                .flex().items_center().justify_center().bg(rgba(0x00000080))
                .on_click(cx.listener(|this, _, window, cx| { this.git_action_menu = None; window.focus(&this.focus); cx.notify(); }))
                .child(column().id("worktree-confirmation").w(px(500.)).max_w_full().max_h_full().overflow_y_scroll()
                    .p(px(24.)).gap(rems(1.)).bg(rgb(PANEL)).border_1().border_color(rgb(LINE)).rounded(px(10.)).shadow_lg().occlude()
                    .on_click(|_, _, cx| cx.stop_propagation())
                    .child(div().font_weight(FontWeight::SEMIBOLD).text_size(rems(1.)).child(if remove { tr!("Remove this worktree?", "ワークツリーを削除しますか？") } else { tr!("Release this branch?", "ブランチを解放しますか？") }))
                    .child(div().child(target.path.display().to_string()))
                    .child(muted(format!("{} · {}", branch_label(&target.branch), &target.head[..target.head.len().min(7)])))
                    .child(div().child(if remove {
                        if target.prunable { tr!("This removes the entry for the missing worktree. The branch is kept.", "フォルダが存在しないワークツリーの登録を削除します。ブランチは残ります。") }
                        else { tr!("This removes the worktree folder and keeps the branch. Removal requires a clean working tree.", "このワークツリーのフォルダを削除します。ブランチは残ります。変更や未追跡ファイルがある場合は削除しません。") }
                    } else { tr!("This detaches HEAD and releases the branch. The current commit, working files, and staged changes are kept.", "このワークツリーをdetached HEADにして、ブランチを解放します。同じコミットに留まり、作業中のファイルやステージは保持します。") }))
                    .child(row().justify_end().gap(rems(8. / 16.))
                        .child(button("cancel-worktree-action", tr!("Cancel", "キャンセル"), "x").on_click(cx.listener(|this, _, window, cx| {
                            this.git_action_menu = None; window.focus(&this.focus); cx.notify();
                        })))
                        .child(button("confirm-worktree-action", if remove { tr!("Delete", "削除する") } else { tr!("Release Branch", "ブランチを解放") }, if remove { "x" } else { "git-branch" })
                            .text_color(rgb(if remove { 0xff9292 } else { MINT }))
                            .when(!can_run, |s| s.opacity(0.4).cursor_default().tab_index(-1))
                            .on_click(cx.listener(move |this, _, window, cx| {
                                cx.stop_propagation(); window.focus(&this.focus);
                                if can_run { this.operate(id, op.clone(), cx); }
                            }))))
                ).into_any_element();
        }
        let target_open = target.clone();
        let target_reveal = target.path.clone();
        let target_copy = target.path.clone();
        let oid = target.head.clone();
        let mut actions = vec![(
            tr!(
                "Release Branch (detach HEAD)",
                "ブランチを解放（detached HEAD）"
            ),
            "git-branch",
            WorktreeAction::Detach,
            ready && exists && !target.branch.is_empty() && target.branch != "detached HEAD",
        )];
        if target.locked {
            actions.push((
                tr!("Unlock Worktree", "ロックを解除"),
                "lock-open",
                WorktreeAction::Unlock,
                ready && !target.main,
            ));
        } else {
            actions.push((
                tr!("Lock Worktree", "ワークツリーをロック"),
                "lock",
                WorktreeAction::Lock,
                ready && exists && !target.main,
            ));
        }
        actions.push((
            if target.main {
                tr!(
                    "Remove Worktree (main worktree)",
                    "ワークツリーを削除（メインは削除不可）"
                )
            } else if opened.is_some() {
                tr!(
                    "Remove Worktree (close the tab first)",
                    "ワークツリーを削除（先にタブを閉じてください）"
                )
            } else if target.locked {
                tr!("Remove Worktree (locked)", "ワークツリーを削除（ロック中）")
            } else if target.prunable {
                tr!(
                    "Remove Missing Worktree Entry",
                    "存在しないワークツリーの登録を削除"
                )
            } else {
                tr!("Remove Worktree", "ワークツリーを削除")
            },
            "x",
            WorktreeAction::Remove,
            ready && !target.main && opened.is_none() && !target.locked,
        ));
        let viewport = window.viewport_size();
        let scale = f32::from(window.rem_size()) / 16.;
        let width = 410_f32.min(f32::from(viewport.width) - 24.);
        let x = f32::from(menu.position.x)
            .clamp(12., (f32::from(viewport.width) - width - 12.).max(12.));
        let y = f32::from(menu.position.y).clamp(
            50.,
            (f32::from(viewport.height) - 430. * scale - 12.).max(50.),
        );
        div()
            .id("worktree-actions-overlay")
            .absolute()
            .inset_0()
            .occlude()
            .on_click(cx.listener(|this, event: &ClickEvent, window, cx| {
                if event.standard_click() {
                    this.git_action_menu = None;
                    window.focus(&this.focus);
                    cx.notify();
                }
            }))
            .on_scroll_wheel(|_, _, cx| cx.stop_propagation())
            .child(
                column()
                    .id("worktree-actions")
                    .absolute()
                    .left(px(x))
                    .top(px(y))
                    .w(px(width))
                    .max_h(px((f32::from(viewport.height) - y - 12.).max(100.)))
                    .overflow_y_scroll()
                    .p(px(8.))
                    .gap(rems(4. / 16.))
                    .bg(rgb(CONTROL))
                    .border_1()
                    .border_color(rgb(LINE))
                    .rounded(px(8.))
                    .shadow_lg()
                    .occlude()
                    .on_click(|_, _, cx| cx.stop_propagation())
                    .child(
                        column()
                            .px(px(10.))
                            .py(rems(8. / 16.))
                            .gap(rems(4. / 16.))
                            .child(muted(if target.main {
                                tr!("Worktree · Main", "ワークツリー · メイン")
                            } else if target.locked {
                                tr!("Worktree · Locked", "ワークツリー · ロック中")
                            } else if target.prunable {
                                tr!("Worktree · Folder Missing", "ワークツリー · フォルダなし")
                            } else {
                                tr!("Worktree", "ワークツリー")
                            }))
                            .child(
                                div()
                                    .font_weight(FontWeight::MEDIUM)
                                    .child(branch_label(&target.branch).to_owned()),
                            )
                            .child(muted(target.path.display().to_string())),
                    )
                    .child(div().h(px(1.)).bg(rgb(LINE)))
                    .child(
                        button(
                            "open-worktree",
                            tr!("Open This Worktree", "このワークツリーを開く"),
                            "folder",
                        )
                        .when(!exists, |s| s.opacity(0.4).cursor_default().tab_index(-1))
                        .on_click(cx.listener(
                            move |this, _, window, cx| {
                                if exists {
                                    this.request_open([target_open.path.clone()], window, cx);
                                    window.focus(&this.focus);
                                }
                            },
                        )),
                    )
                    .child(
                        button(
                            "reveal-worktree-head",
                            tr!("Show in Graph", "グラフで表示"),
                            "git-branch",
                        )
                        .when(oid.is_empty(), |s| {
                            s.opacity(0.4).cursor_default().tab_index(-1)
                        })
                        .on_click(cx.listener(
                            move |this, _, window, cx| {
                                if !oid.is_empty() {
                                    this.git_action_menu = None;
                                    this.jump_to_commit(id, oid.clone(), cx);
                                    window.focus(&this.focus);
                                }
                            },
                        )),
                    )
                    .child(
                        button(
                            "reveal-worktree",
                            tr!("Reveal in Finder", "Finderで表示"),
                            "folder",
                        )
                        .when(!exists, |s| s.opacity(0.4).cursor_default().tab_index(-1))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if exists {
                                cx.reveal_path(&target_reveal);
                                this.git_action_menu = None;
                                cx.notify();
                            }
                        })),
                    )
                    .child(
                        button(
                            "copy-worktree-path",
                            tr!("Copy Path", "パスをコピー"),
                            "copy",
                        )
                        .on_click(cx.listener(
                            move |this, _, window, cx| {
                                cx.write_to_clipboard(ClipboardItem::new_string(
                                    target_copy.display().to_string(),
                                ));
                                this.git_action_menu = None;
                                window.focus(&this.focus);
                                cx.notify();
                            },
                        )),
                    )
                    .child(div().h(px(1.)).bg(rgb(LINE)))
                    .children(actions.into_iter().enumerate().map(
                        |(index, (label, icon, action, enabled))| {
                            let confirm =
                                matches!(action, WorktreeAction::Detach | WorktreeAction::Remove);
                            let remove = matches!(action, WorktreeAction::Remove);
                            let op = Operation::Worktree {
                                target: target.clone(),
                                action,
                            };
                            button(("worktree-action", index), label, icon)
                                .h_auto()
                                .min_h(rems(28. / 16.))
                                .py(rems(4. / 16.))
                                .when(remove, |s| s.text_color(rgb(0xff9292)))
                                .when(!enabled, |s| s.opacity(0.4).cursor_default().tab_index(-1))
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    cx.stop_propagation();
                                    window.focus(&this.focus);
                                    if enabled {
                                        if confirm {
                                            if let Some(menu) = &mut this.git_action_menu {
                                                menu.confirmation = Some(op.clone());
                                                cx.notify();
                                            }
                                        } else {
                                            this.operate(id, op.clone(), cx);
                                        }
                                    }
                                }))
                        },
                    ))
                    .child(
                        button("close-worktree-actions", tr!("Close", "閉じる"), "x").on_click(
                            cx.listener(|this, _, window, cx| {
                                this.git_action_menu = None;
                                window.focus(&this.focus);
                                cx.notify();
                            }),
                        ),
                    ),
            )
            .into_any_element()
    }

    pub(super) fn open_git_actions(
        &mut self,
        tab_id: usize,
        title: String,
        oid: String,
        branch: Option<(String, bool)>,
        position: Point<Pixels>,
        cx: &mut Context<Self>,
    ) {
        self.branch_menu = false;
        self.hovered_graph_ref = None;
        self.git_action_menu = Some(GitActionMenu {
            tab_id,
            position,
            title,
            oid,
            delete_branches: branch.clone().into_iter().collect(),
            local_folder: None,
            branch,
            confirmation: None,
            merge_check: None,
            worktree: None,
            diff_hunk: None,
        });
        cx.notify();
    }

    pub(super) fn open_graph_git_actions(
        &mut self,
        tab_id: usize,
        title: String,
        oid: String,
        branch: Option<(String, bool)>,
        position: Point<Pixels>,
        cx: &mut Context<Self>,
    ) {
        let branches = self
            .tabs
            .iter()
            .find(|tab| tab.id == tab_id)
            .and_then(|tab| tab.repo.as_ref())
            .map(|repo| {
                repo.branches
                    .iter()
                    .filter(|branch| branch.oid == oid)
                    .map(|branch| (branch.name.clone(), branch.remote))
                    .collect()
            })
            .unwrap_or_default();
        self.open_git_actions(tab_id, title, oid, branch, position, cx);
        if let Some(menu) = &mut self.git_action_menu {
            menu.delete_branches = branches;
        }
    }

    pub(super) fn open_local_folder_actions(
        &mut self,
        tab_id: usize,
        folder: &str,
        position: Point<Pixels>,
        cx: &mut Context<Self>,
    ) {
        let Some(repo) = self
            .current()
            .filter(|tab| tab.id == tab_id)
            .and_then(|tab| tab.repo.as_ref())
        else {
            return;
        };
        let prefix = format!("{folder}/");
        let mut selection = LocalBranchFolder::default();
        for branch in &repo.branches {
            if branch.remote || !branch.name.starts_with(&prefix) {
                continue;
            }
            if branch.name == repo.branch
                || repo.worktrees.iter().any(|tree| tree.branch == branch.name)
            {
                selection.in_use.push(branch.name.clone());
            } else {
                selection.targets.push(git::LocalBranchDeletion {
                    name: branch.name.clone(),
                    expected_oid: branch.oid.clone(),
                    unmerged: false,
                });
            }
        }
        self.open_git_actions(tab_id, prefix, String::new(), None, position, cx);
        if let Some(menu) = &mut self.git_action_menu {
            menu.local_folder = Some(selection);
        }
    }

    fn prepare_branch_deletion(&mut self, mut op: Operation, cx: &mut Context<Self>) {
        if !self
            .active
            .is_some_and(|id| self.ensure_tab_trusted(id, cx))
        {
            return;
        }
        let Some(repo) = self.current().and_then(|tab| tab.repo.as_ref()) else {
            return;
        };
        let path = repo.path.clone();
        let Some(menu) = &mut self.git_action_menu else {
            return;
        };
        if matches!(
            op,
            Operation::DeleteBranch {
                mode: BranchDeletion::Remote,
                ..
            }
        ) {
            menu.confirmation = Some(op);
            return;
        }
        menu.confirmation = Some(op.clone());
        let check = cx.background_executor().spawn(async move {
            match &mut op {
                Operation::DeleteBranch {
                    name,
                    expected_oid,
                    mode,
                } => {
                    *mode = git::local_branch_deletion_mode(&path, name, expected_oid)?;
                }
                Operation::DeleteLocalBranches(branches) => {
                    for branch in branches {
                        branch.unmerged = git::local_branch_deletion_mode(
                            &path,
                            &branch.name,
                            &branch.expected_oid,
                        )? == BranchDeletion::ForceLocal;
                    }
                }
                _ => unreachable!(),
            }
            Ok::<_, anyhow::Error>(op)
        });
        // Closing the menu drops the task, so its result cannot affect another dialog.
        menu.merge_check = Some(cx.spawn(async move |weak, cx| {
            let result = check.await;
            let _ = weak.update(cx, |this, cx| {
                let Some(menu) = &mut this.git_action_menu else {
                    return;
                };
                menu.merge_check = None;
                match result {
                    Ok(checked) => menu.confirmation = Some(checked),
                    Err(error) => {
                        this.git_action_menu = None;
                        this.notice = Some(Notice::new(error.to_string(), true, cx));
                    }
                }
                cx.notify();
            });
        }));
    }

    fn branch_confirmation(
        &self,
        menu: &GitActionMenu,
        op: &Operation,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let (title, details, action, confirm_label) = match op {
            Operation::Rebase {
                expected_branch,
                expected_head,
                onto,
                ..
            } => {
                let details = column().gap(rems(0.5))
                    .child(tr_format!(
                        "Current branch: {expected_branch} ({})",
                        "現在のブランチ: {expected_branch}（{}）",
                        &expected_head[..expected_head.len().min(7)]
                    ))
                    .child(tr_format!(
                        "Rebase onto: {} ({})",
                        "リベース先: {}（{}）",
                        menu.title, &onto[..onto.len().min(7)]
                    ))
                    .child(muted(tr!(
                        "This replays the current branch’s commits on the selected commit. Rewritten commits get new IDs. Take care with shared branches.",
                        "選択したコミットの上に現在のブランチのコミットを積み直します。書き換えたコミットのIDが変わるため、共有ブランチではご注意ください。"
                    )));
                (
                    tr!(
                        "Rebase the current branch?",
                        "現在のブランチをリベースしますか？"
                    ),
                    details,
                    "rebase",
                    tr!("Rebase", "リベースする"),
                )
            }
            Operation::DeleteLocalBranches(branches) => {
                let mut list = column()
                    .id("folder-branch-list")
                    .max_h(rems(16.))
                    .overflow_y_scroll()
                    .gap(rems(0.5))
                    .children(branches.iter().map(|branch| {
                        let oid = &branch.expected_oid;
                        column().flex_none().child(branch.name.clone()).child(
                            row()
                                .gap(rems(0.5))
                                .child(muted(oid[..oid.len().min(7)].to_owned()))
                                .when(branch.unmerged, |s| {
                                    s.child(
                                        muted(tr!("Unmerged", "未マージ"))
                                            .text_color(rgb(0xff9292)),
                                    )
                                }),
                        )
                    }));
                if let Some(folder) = &menu.local_folder {
                    list = list.children(folder.in_use.iter().map(|name| {
                        muted(tr_format!(
                            "{name} (checked out, kept)",
                            "{name}（使用中のため除外）"
                        ))
                        .flex_none()
                    }));
                }
                let details = column().gap(rems(0.75))
                    .child(tr_format!(
                        "Local branches to delete under {}: {}",
                        "{} 配下のローカルブランチを{}件削除します。",
                        menu.title, branches.len()
                    ))
                    .child(list)
                    .when(menu.merge_check.is_some(), |s| s.child(muted(tr!("Checking merge status…", "マージ状態を確認中…"))))
                    .when(branches.iter().any(|b| b.unmerged), |s| s.child(
                        super::identified(div(), "unmerged-branch-note").child(tr!(
                            "Deleting unmerged branches may make their commits unreachable.",
                            "未マージのブランチを削除すると、そのコミットを参照できなくなる場合があります。"
                        ))
                    ));
                (
                    tr!(
                        "Delete local branches?",
                        "ローカルブランチを一括削除しますか？"
                    ),
                    details,
                    "delete-local-branches",
                    tr!("Delete", "削除する"),
                )
            }
            Operation::DeleteBranch {
                name,
                mode,
                expected_oid,
            } => {
                let title = if *mode == BranchDeletion::Remote {
                    tr!(
                        "Delete this remote branch?",
                        "リモートブランチを削除しますか？"
                    )
                } else {
                    tr!(
                        "Delete this local branch?",
                        "ローカルブランチを削除しますか？"
                    )
                };
                let details = column().gap(rems(1.))
                    .child(
                        row()
                            .gap(rems(8. / 16.))
                            .child(icon(if *mode == BranchDeletion::Remote {
                                "cloud"
                            } else {
                                "git-branch"
                            }))
                            .child(div().min_w_0().child(name.clone())),
                    )
                    .child(muted(tr_format!(
                        "Commit {}",
                        "コミット {}",
                        &expected_oid[..expected_oid.len().min(7)]
                    )))
                    .when(menu.merge_check.is_some(), |s| s.child(muted(tr!("Checking merge status…", "マージ状態を確認中…"))))
                    .when(*mode == BranchDeletion::ForceLocal, |s| s.child(
                        super::identified(div(), "unmerged-branch-note").child(tr!(
                            "This branch has unmerged commits. Deleting it may make those commits unreachable.",
                            "未マージのコミットがあります。削除すると、そのコミットを参照できなくなる場合があります。"
                        ))
                    ))
                    .when(*mode == BranchDeletion::Remote, |s| s.child(div().child(tr!(
                        "This deletes the branch from the server for everyone using this remote. The local branch is kept.",
                        "サーバー上のブランチを削除します。このリモートを利用する他の人にも反映されます。ローカルブランチは残ります。"
                    ))));
                (title, details, "delete-branch", tr!("Delete", "削除する"))
            }
            _ => return div().into_any_element(),
        };
        let id = menu.tab_id;
        let op = op.clone();
        let ready = menu.merge_check.is_none()
            && self
                .tabs
                .iter()
                .find(|tab| tab.id == id)
                .is_some_and(|tab| !tab.busy && !tab.loading);
        div()
            .id("branch-action-overlay")
            .absolute()
            .inset_0()
            .occlude()
            .flex()
            .items_center()
            .justify_center()
            .bg(rgba(0x00000080))
            .on_click(cx.listener(|this, _, window, cx| {
                this.git_action_menu = None;
                window.focus(&this.focus);
                cx.notify();
            }))
            .child(
                column()
                    .id("branch-action-confirmation")
                    .w(px(460.))
                    .max_w_full()
                    .max_h_full()
                    .overflow_y_scroll()
                    .p(px(24.))
                    .gap(rems(1.))
                    .bg(rgb(PANEL))
                    .border_1()
                    .border_color(rgb(LINE))
                    .rounded(px(10.))
                    .shadow_lg()
                    .occlude()
                    .on_click(|_, _, cx| cx.stop_propagation())
                    .child(
                        div()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_size(rems(1.))
                            .child(title),
                    )
                    .child(details)
                    .child(
                        row()
                            .justify_end()
                            .gap(rems(8. / 16.))
                            .child(
                                button_control(SharedString::from(format!("cancel-{action}")))
                                    .child(tr!("Cancel", "キャンセル"))
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.git_action_menu = None;
                                        window.focus(&this.focus);
                                        cx.notify();
                                    })),
                            )
                            .child(
                                button_control(SharedString::from(format!("confirm-{action}")))
                                    .child(confirm_label)
                                    .text_color(rgb(if matches!(op, Operation::Rebase { .. }) {
                                        MINT
                                    } else {
                                        0xff9292
                                    }))
                                    .when(!ready, |s| s.opacity(0.4).cursor_default().tab_index(-1))
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        cx.stop_propagation();
                                        window.focus(&this.focus);
                                        if ready {
                                            this.operate(id, op.clone(), cx);
                                        }
                                    })),
                            ),
                    ),
            )
            .into_any_element()
    }

    pub(super) fn git_actions(
        &self,
        menu: &GitActionMenu,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        if let Some(target) = menu.diff_hunk {
            return self.diff_hunk_actions(target, menu.position, window, cx);
        }
        if let Some(target) = &menu.worktree {
            return self.worktree_actions(menu, target, window, cx);
        }
        if let Some(op) = &menu.confirmation {
            return self.branch_confirmation(menu, op, cx);
        }
        let Some(tab) = self.current().filter(|tab| tab.id == menu.tab_id) else {
            return div().into_any_element();
        };
        let Some(repo) = &tab.repo else {
            return div().into_any_element();
        };
        let ready = !tab.busy && !tab.loading;
        let progress = repo.cherry_pick_in_progress || repo.rebase_in_progress;
        if let Some(folder) = &menu.local_folder {
            let count = folder.targets.len();
            let enabled = ready && !progress && count > 0;
            let targets = folder.targets.clone();
            let contents = column()
                .flex_none()
                .gap(rems(4. / 16.))
                .child(
                    column()
                        .px(px(10.))
                        .py(rems(0.5))
                        .gap(rems(0.25))
                        .child(muted(tr!(
                            "Local Branch Folder",
                            "ローカルブランチのフォルダ"
                        )))
                        .child(
                            div()
                                .font_weight(FontWeight::MEDIUM)
                                .child(menu.title.clone()),
                        )
                        .when(!folder.in_use.is_empty(), |s| {
                            s.child(muted(tr_format!(
                                "Checked out and excluded: {}",
                                "使用中の{}件は削除対象外です",
                                folder.in_use.len()
                            )))
                        }),
                )
                .child(div().h(px(1.)).bg(rgb(LINE)))
                .child(
                    button(
                        "delete-local-branches",
                        &tr_format!(
                            "Delete Branches in Folder ({count})…",
                            "配下のブランチを一括削除（{count}件）…"
                        ),
                        "git-branch",
                    )
                    .text_color(rgb(0xff9292))
                    .h_auto()
                    .min_h(rems(28. / 16.))
                    .py(rems(4. / 16.))
                    .when(!enabled, |s| s.opacity(0.4).cursor_default().tab_index(-1))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        cx.stop_propagation();
                        if enabled {
                            this.prepare_branch_deletion(
                                Operation::DeleteLocalBranches(targets.clone()),
                                cx,
                            );
                            window.focus(&this.focus);
                            cx.notify();
                        }
                    })),
                );
            return self.git_action_popup(menu, window, 166., contents, cx);
        }
        let stash = repo.stashes.iter().find(|stash| stash.oid == menu.oid);
        let search_results = self
            .history_search
            .as_ref()
            .map_or(&[][..], |search| search.commits());
        let commit = repo
            .commits
            .iter()
            .chain(search_results)
            .chain(tab.detail.iter().map(|d| &d.commit))
            .find(|c| c.oid == menu.oid);
        let merge = commit.is_some_and(|c| c.parents.len() > 1);
        let show_in_graph = !self.query.is_empty();
        let (checkout_label, checkout, current) = match &menu.branch {
            Some((name, true)) => (
                tr!(
                    "Check Out Local Branch",
                    "チェックアウト（ローカルブランチに切り替え）"
                ),
                Operation::CheckoutRemote(name.clone()),
                false,
            ),
            Some((name, false)) => (
                tr!("Check Out", "チェックアウト"),
                Operation::Checkout(name.clone()),
                name == &repo.branch,
            ),
            None => (
                tr!(
                    "Check Out (detached HEAD)",
                    "チェックアウト（detached HEAD）"
                ),
                Operation::CheckoutCommit(menu.oid.clone()),
                false,
            ),
        };
        let mut actions = vec![
            (
                checkout_label,
                "git-branch",
                checkout,
                ready && !progress && !current,
            ),
            (
                if merge {
                    tr!(
                        "Cherry-pick (unavailable for merge commits)",
                        "チェリーピック（マージコミットは対象外）"
                    )
                } else {
                    tr!("Cherry-pick onto HEAD", "チェリーピック → 現在のHEAD")
                },
                "copy",
                Operation::CherryPick(menu.oid.clone()),
                ready && !progress && commit.is_some() && !merge && menu.oid != repo.head,
            ),
        ];
        if let Some((name, true)) = &menu.branch {
            actions.insert(
                1,
                (
                    tr!(
                        "Update and Check Out Local Branch",
                        "ローカルを更新してチェックアウト"
                    ),
                    "arrow-down",
                    Operation::UpdateLocalFromRemote(name.clone()),
                    ready && !progress,
                ),
            );
        }
        if repo.rebase_in_progress {
            actions.push((
                tr!("Continue Rebase", "リベースを続行"),
                "circle-check",
                Operation::ContinueRebase,
                ready && !repo.changes.iter().any(|file| file.conflicted()),
            ));
            actions.push((
                tr!("Abort Rebase", "リベースを中断"),
                "x",
                Operation::AbortRebase,
                ready,
            ));
        } else if repo.cherry_pick_in_progress {
            actions.push((
                tr!("Continue Cherry-pick", "チェリーピックを続行"),
                "circle-check",
                Operation::ContinueCherryPick,
                ready,
            ));
            actions.push((
                tr!("Abort Cherry-pick", "チェリーピックを中断"),
                "x",
                Operation::AbortCherryPick,
                ready,
            ));
        } else {
            actions.push((
                tr!(
                    "Rebase Current Branch onto This…",
                    "現在のブランチをここにリベース…"
                ),
                "git-branch",
                Operation::Rebase {
                    expected_branch: repo.branch.clone(),
                    expected_head: repo.head.clone(),
                    onto: menu.oid.clone(),
                    target_branch: menu.branch.clone(),
                },
                ready
                    && !current
                    && !repo.head.is_empty()
                    && repo.branch != "detached HEAD"
                    && menu.oid != repo.head,
            ));
        }
        if stash.is_some() {
            actions = vec![(
                tr!("Apply Stash", "スタッシュを適用"),
                "archive",
                Operation::ApplyStash(menu.oid.clone()),
                ready && !progress,
            )];
        }
        let delete_actions: Vec<_> = menu
            .delete_branches
            .iter()
            .filter_map(|(name, remote)| {
                let branch = repo
                    .branches
                    .iter()
                    .find(|branch| branch.name == *name && branch.remote == *remote)?;
                let used = !remote && repo.worktrees.iter().any(|tree| tree.branch == *name);
                let enabled = ready && !progress && !used;
                let op = Operation::DeleteBranch {
                    name: branch.name.clone(),
                    expected_oid: branch.oid.clone(),
                    mode: if branch.remote {
                        BranchDeletion::Remote
                    } else {
                        BranchDeletion::Local
                    },
                };
                Some(
                    button(
                        SharedString::from(format!("delete-branch-{remote}-{name}")),
                        &tr_format!(
                            "Delete {}: {name}{}",
                            "{}を削除: {name}{}",
                            if *remote {
                                tr!("Remote Branch", "リモートブランチ")
                            } else {
                                tr!("Local Branch", "ローカルブランチ")
                            },
                            if used {
                                tr!(" (checked out)", "（使用中）")
                            } else {
                                ""
                            }
                        ),
                        if *remote { "cloud" } else { "git-branch" },
                    )
                    .text_color(rgb(0xff9292))
                    .min_h(rems(28. / 16.))
                    .h_auto()
                    .py(rems(4. / 16.))
                    .when(!enabled, |s| s.opacity(0.4).cursor_default().tab_index(-1))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        cx.stop_propagation();
                        if enabled {
                            this.prepare_branch_deletion(op.clone(), cx);
                            window.focus(&this.focus);
                            cx.notify();
                        }
                    })),
                )
            })
            .collect();
        let worktree_buttons: Vec<_> = repo
            .worktrees
            .iter()
            .filter(|tree| !tree.prunable && tree.head == menu.oid)
            .enumerate()
            .map(|(index, tree)| {
                let target = tree.clone();
                let tab_id = menu.tab_id;
                let hint: SharedString =
                    format!("{}\n{}", branch_label(&tree.branch), tree.path.display()).into();
                button(
                    ("graph-worktree-action", index),
                    &tr_format!(
                        "Worktree Actions: {}",
                        "ワークツリーを操作: {}",
                        shorten_path(&tree.path)
                    ),
                    "folders",
                )
                .h_auto()
                .min_h(rems(28. / 16.))
                .py(rems(4. / 16.))
                .tooltip(move |_, cx| cx.new(|_| ToolbarHint(hint.clone())).into())
                .on_click(cx.listener(
                    move |this, event: &ClickEvent, window, cx| {
                        cx.stop_propagation();
                        this.open_worktree_actions(tab_id, target.clone(), event.position(), cx);
                        window.focus(&this.focus);
                    },
                ))
            })
            .collect();
        let height = 166.
            + actions.len() as f32 * 32.
            + delete_actions.len() as f32 * 36.
            + if show_in_graph { 32. } else { 0. }
            + worktree_buttons.len() as f32 * 52.;
        let id = menu.tab_id;
        let oid = menu.oid.clone();
        let reveal_oid = oid.clone();
        let contents = column()
            .flex_none()
            .gap(rems(4. / 16.))
            .child(
                column()
                    .px(px(10.))
                    .py(rems(8. / 16.))
                    .gap(rems(4. / 16.))
                    .child(muted(if stash.is_some() {
                        tr!("Stash", "スタッシュ")
                    } else {
                        match menu.branch {
                            Some((_, true)) => tr!("Remote Branch", "リモートブランチ"),
                            Some((_, false)) => tr!("Local Branch", "ローカルブランチ"),
                            None => tr!("Commit / Tag", "コミット / タグ"),
                        }
                    }))
                    .child(
                        div()
                            .font_weight(FontWeight::MEDIUM)
                            .child(menu.title.clone()),
                    )
                    .child(muted(tr_format!(
                        "{} · Apply to: {}",
                        "{} · 適用先: {}",
                        &menu.oid[..menu.oid.len().min(7)],
                        branch_label(&repo.branch)
                    ))),
            )
            .child(div().h(px(1.)).bg(rgb(LINE)))
            .when(show_in_graph, |menu| {
                menu.child(
                    button(
                        "reveal-search-result",
                        tr!("Show in Graph", "グラフで表示"),
                        "git-branch",
                    )
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.git_action_menu = None;
                        this.jump_to_commit(id, reveal_oid.clone(), cx);
                        window.focus(&this.focus);
                    })),
                )
            })
            .children(
                actions
                    .into_iter()
                    .enumerate()
                    .map(|(index, (label, icon, op, enabled))| {
                        button(("git-action", index), label, icon)
                            .min_h(rems(28. / 16.))
                            .h_auto()
                            .py(rems(4. / 16.))
                            .when(!enabled, |s| s.opacity(0.4).cursor_default().tab_index(-1))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                cx.stop_propagation();
                                if enabled {
                                    if matches!(op, Operation::Rebase { .. }) {
                                        if let Some(menu) = &mut this.git_action_menu {
                                            menu.confirmation = Some(op.clone());
                                            cx.notify();
                                        }
                                    } else {
                                        this.operate(id, op.clone(), cx);
                                    }
                                }
                            }))
                    }),
            )
            .when(!delete_actions.is_empty(), |s| {
                s.child(div().h(px(1.)).bg(rgb(LINE)))
            })
            .children(delete_actions)
            .when(!worktree_buttons.is_empty(), |s| {
                s.child(div().h(px(1.)).bg(rgb(LINE)))
            })
            .children(worktree_buttons)
            .child(
                button(
                    "copy-action-oid",
                    tr!("Copy Commit SHA", "コミットSHAをコピー"),
                    "copy",
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    cx.stop_propagation();
                    cx.write_to_clipboard(ClipboardItem::new_string(oid.clone()));
                    this.git_action_menu = None;
                    cx.notify();
                })),
            );
        self.git_action_popup(menu, window, height, contents, cx)
    }

    fn git_action_popup(
        &self,
        menu: &GitActionMenu,
        window: &Window,
        height: f32,
        contents: Div,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let scale = f32::from(window.rem_size()) / 16.;
        let viewport = window.viewport_size();
        let width = 380_f32.min(f32::from(viewport.width) - 24.);
        let x = f32::from(menu.position.x)
            .clamp(12., (f32::from(viewport.width) - width - 12.).max(12.));
        let y = f32::from(menu.position.y).clamp(
            50.,
            (f32::from(viewport.height) - height * scale - 12.).max(50.),
        );
        div()
            .id("git-actions-dismiss-layer")
            .absolute()
            .inset_0()
            .occlude()
            .on_click(cx.listener(|this, event: &ClickEvent, _, cx| {
                if event.standard_click() {
                    this.git_action_menu = None;
                    cx.notify();
                }
            }))
            .on_scroll_wheel(|_: &ScrollWheelEvent, _, cx| {
                // Trackpads may deliver momentum/ended events after the menu
                // opens. Consume them without dismissing or scrolling history.
                cx.stop_propagation();
            })
            .child(
                column()
                    .id("git-action-menu")
                    .absolute()
                    .left(px(x))
                    .top(px(y))
                    .w(px(width))
                    .max_h(px((f32::from(viewport.height) - y - 12.).max(100.)))
                    .overflow_y_scroll()
                    .p(px(8.))
                    .gap(rems(4. / 16.))
                    .bg(rgb(CONTROL))
                    .border_1()
                    .border_color(rgb(LINE))
                    .rounded(px(8.))
                    .shadow_lg()
                    .occlude()
                    .on_click(|_, _, cx| cx.stop_propagation())
                    .child(contents)
                    .child(
                        button("dismiss-git-actions", tr!("Close", "閉じる"), "x").on_click(
                            cx.listener(|this, _, _, cx| {
                                cx.stop_propagation();
                                this.git_action_menu = None;
                                cx.notify();
                            }),
                        ),
                    ),
            )
            .into_any_element()
    }
}
