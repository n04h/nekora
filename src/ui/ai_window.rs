use super::*;
use crate::ai::{self, Evidence, Input, Output, Task as AiTask};
use std::sync::Arc;

#[derive(Clone, Copy)]
pub(super) enum Scope {
    Draft,
    Commit,
    File,
    Hunk { generation: u64, header: usize },
}

impl Scope {
    fn title(self) -> &'static str {
        match self {
            Self::Draft => tr!("Draft Commit Message", "コミット文の下書き"),
            Self::Commit => tr!("Explain Commit", "コミットを解説"),
            Self::File => tr!("Explain File Diff", "ファイル差分を解説"),
            Self::Hunk { .. } => tr!("Explain Hunk", "ハンクを解説"),
        }
    }

    fn task(self) -> AiTask {
        match self {
            Self::Draft => AiTask::Draft,
            _ => AiTask::Explain,
        }
    }
}

enum Source {
    Staged,
    Files(Arc<[git::FileChange]>, Option<usize>, bool),
    Hunk(anyhow::Result<Input>),
}

#[derive(Clone)]
struct Origin {
    tab: usize,
    path: PathBuf,
    selection: Selection,
    staged: bool,
    draft: String,
}

impl Origin {
    fn matches(&self, tab: &Tab) -> bool {
        self.tab == tab.id
            && self.path == tab.path
            && tab.selection.as_ref() == Some(&self.selection)
            && !tab.busy
            && !tab.loading
    }
}

enum Phase {
    Preparing,
    Review(Arc<Input>, Option<String>),
    Requesting,
    Draft {
        text: String,
        patch: Arc<Input>,
        error: Option<String>,
    },
    Applying,
    Explanation(String, Vec<(String, Evidence)>),
    Error(String),
}

pub(super) struct AiWindow {
    workspace: WeakEntity<Nekora>,
    workspace_window: AnyWindowHandle,
    origin: Origin,
    scope: Scope,
    label: String,
    phase: Phase,
    focus: FocusHandle,
    jump_failed: bool,
}

impl Nekora {
    pub(super) fn ai_button(
        &self,
        id: impl Into<ElementId>,
        label: &'static str,
        enabled: bool,
        scope: Scope,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        button_control(id)
            .flex_none()
            .text_size(rems(11. / 16.))
            .text_color(rgb(MINT))
            .child(label)
            .when_else(
                enabled,
                |button| {
                    button.on_click(cx.listener(move |this, _, window, cx| {
                        cx.stop_propagation();
                        this.open_ai(scope, window, cx);
                    }))
                },
                |button| button.opacity(0.45).cursor_default().tab_stop(false),
            )
    }

    fn open_ai(&mut self, scope: Scope, window: &mut Window, cx: &mut Context<Self>) {
        if self.session_path.is_none()
            || !self
                .active
                .is_some_and(|id| self.ensure_tab_trusted(id, cx))
        {
            return;
        }
        let previous = self.ai_window;
        if previous.is_some_and(|handle| {
            handle
                .update(cx, |view, window, _| {
                    let busy = matches!(
                        view.phase,
                        Phase::Preparing | Phase::Requesting | Phase::Applying
                    );
                    if busy {
                        window.activate_window();
                    }
                    busy
                })
                .unwrap_or(false)
        }) {
            return;
        }
        let Some(tab) = self.current().filter(|tab| !tab.busy && !tab.loading) else {
            return;
        };
        let Some((selection, detail)) = tab.selection.as_ref().zip(tab.detail.as_ref()) else {
            return;
        };
        let selected_file = || tab.show_diff.then(|| detail.files.get(tab.file)).flatten();
        let (source, label) = match scope {
            Scope::Draft
                if selection == &Selection::Working
                    && detail.files.iter().any(|file| file.staged)
                    && !detail.files.iter().any(|file| file.conflicted()) =>
            {
                (
                    Source::Staged,
                    tr!("Staged changes", "ステージ済みの変更").into(),
                )
            }
            Scope::Commit if matches!(selection, Selection::Commit(_)) => (
                Source::Files(detail.files.clone(), None, false),
                format!(
                    "{} · {}",
                    &detail.commit.oid[..detail.commit.oid.len().min(7)],
                    detail.commit.subject
                ),
            ),
            Scope::File => {
                let Some(file) = selected_file().filter(|f| !f.conflicted()) else {
                    return;
                };
                (
                    Source::Files(detail.files.clone(), Some(tab.file), tab.staged),
                    file.path.clone(),
                )
            }
            Scope::Hunk { generation, header } => {
                let Some(file) = selected_file().filter(|f| !f.conflicted()) else {
                    return;
                };
                if generation != tab.patch.generation || tab.patch.loading {
                    return;
                }
                let preview = &tab.patch.preview;
                let Some(section) = preview
                    .sections
                    .iter()
                    .position(|item| item.start == header)
                else {
                    return;
                };
                let section_end = preview
                    .sections
                    .get(section + 1)
                    .map_or(preview.lines.len(), |item| item.start);
                let end = preview
                    .hunk_actions
                    .get(header)
                    .copied()
                    .flatten()
                    .and_then(|index| preview.staging.as_ref()?.hunks.get(index))
                    .map_or(section_end, |hunk| {
                        (header + hunk.line_count).min(section_end)
                    });
                let lines = &preview.lines[header..end];
                if lines.first().is_none_or(|line| line.kind != '@') {
                    return;
                }
                (Source::Hunk(Input::hunk(file, lines)), file.path.clone())
            }
            _ => return,
        };
        let origin = Origin {
            tab: tab.id,
            path: tab.path.clone(),
            selection: selection.clone(),
            staged: tab.staged,
            draft: if scope.task() == AiTask::Draft {
                tab.commit_input.read(cx).content.to_string()
            } else {
                String::new()
            },
        };
        let workspace = cx.weak_entity();
        let workspace_window = window.window_handle();
        let display = window.display(cx).map(|display| display.id());
        let bounds = Bounds::centered(display, size(px(650.), px(510.)), cx);
        window.defer(cx, move |_, cx| {
            let Some(owner) = workspace.upgrade() else {
                return;
            };
            let result = cx.open_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(bounds)),
                    window_min_size: Some(size(px(430.), px(320.))),
                    display_id: display,
                    titlebar: Some(TitlebarOptions {
                        title: Some(scope.title().into()),
                        ..Default::default()
                    }),
                    ..Default::default()
                },
                move |window, cx| {
                    cx.new(|cx| {
                        let focus = cx.focus_handle();
                        window.focus(&focus);
                        let mut view = AiWindow {
                            workspace,
                            workspace_window,
                            origin,
                            scope,
                            label,
                            phase: Phase::Preparing,
                            focus,
                            jump_failed: false,
                        };
                        view.prepare(source, cx);
                        view
                    })
                },
            );
            owner.update(cx, |owner, cx| match result {
                Ok(window) => {
                    if let Some(previous) = previous {
                        let _ = previous.update(cx, |_, window, _| window.remove_window());
                    }
                    owner.ai_window = Some(window);
                }
                Err(_) => {
                    owner.notice = Some(Notice::new(
                        tr!(
                            "Could not open the AI window.",
                            "AIウインドウを開けませんでした。"
                        )
                        .into(),
                        true,
                        cx,
                    ));
                    cx.notify();
                }
            });
        });
    }

    fn jump_to_ai_evidence(
        &mut self,
        origin: &Origin,
        evidence: &Evidence,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(tab) = self.current().filter(|tab| origin.matches(tab)) else {
            return false;
        };
        let Some(file) = tab.detail.as_ref().and_then(|detail| {
            detail.files.iter().position(|file| {
                file.path == *evidence.path && file.stash_untracked == evidence.stash_untracked
            })
        }) else {
            return false;
        };
        let id = tab.id;
        let staged = origin.selection == Selection::Working && origin.staged;
        if origin.selection == Selection::Working
            && tab.detail.as_ref().is_some_and(|detail| {
                let file = &detail.files[file];
                !(if staged { file.staged } else { file.unstaged })
            })
        {
            return false;
        }
        let tab = self
            .tabs
            .iter_mut()
            .find(|tab| tab.id == id)
            .expect("current tab");
        let file_kind = DiffMode::preview_for(&evidence.path);
        if tab.diff_mode_for(file_kind).is_preview() {
            match file_kind {
                Some(DiffMode::Image) => tab.image_diff_mode = DiffMode::Hunk,
                Some(DiffMode::Markdown) => tab.markdown_diff_mode = DiffMode::Hunk,
                _ => {}
            }
        }
        self.choose_file(id, file, staged, cx);
        let Some(tab) = self.tabs.iter_mut().find(|tab| tab.id == id) else {
            return false;
        };
        tab.patch.ai_evidence = Some(evidence.clone());
        true
    }
}

impl AiWindow {
    fn work<R: Send + 'static>(
        task: impl FnOnce() -> R + Send + 'static,
        done: impl FnOnce(&mut Self, R, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) {
        let (tx, rx) = async_channel::bounded(1);
        std::thread::spawn(move || {
            let _ = tx.try_send(task());
        });
        cx.spawn(async move |weak, cx| {
            if let Ok(result) = rx.recv().await {
                let _ = weak.update(cx, |this, cx| {
                    done(this, result, cx);
                    cx.notify();
                });
            }
        })
        .detach();
    }

    fn prepare(&mut self, source: Source, cx: &mut Context<Self>) {
        let origin = self.origin.clone();
        Self::work(
            move || match source {
                Source::Staged => Input::staged(&origin.path),
                Source::Files(files, file, staged) => Input::files(
                    &origin.path,
                    &origin.selection,
                    file.map_or(&*files, |index| &files[index..=index]),
                    staged,
                ),
                Source::Hunk(result) => result,
            },
            |this, result, _| {
                this.phase = match result {
                    Ok(input) => Phase::Review(Arc::new(input), None),
                    Err(error) => Phase::Error(error.to_string()),
                };
            },
            cx,
        );
    }

    fn send(&mut self, cx: &mut Context<Self>) {
        let Phase::Review(input, _) = &self.phase else {
            return;
        };
        let input = input.clone();
        let task = self.scope.task();
        self.phase = Phase::Requesting;
        Self::work(
            move || (task.run(&input), input),
            |this, (result, input), _| {
                this.phase = match result {
                    Ok(Output::Draft(text)) => Phase::Draft {
                        text,
                        patch: input,
                        error: None,
                    },
                    Ok(Output::Explanation { summary, findings }) => {
                        Phase::Explanation(summary, findings)
                    }
                    Err(error) => Phase::Review(input, Some(error.to_string())),
                };
            },
            cx,
        );
        cx.notify();
    }

    fn apply(&mut self, window: &Window, cx: &mut Context<Self>) {
        let Phase::Draft { text, patch, .. } = &self.phase else {
            return;
        };
        let trusted = self
            .workspace
            .update(cx, |app, cx| app.ensure_tab_trusted(self.origin.tab, cx))
            .unwrap_or(false);
        let (text, patch) = (text.clone(), patch.clone());
        let path = self.origin.path.clone();
        self.phase = Phase::Applying;
        let window = window.window_handle();
        Self::work(
            move || {
                let current =
                    trusted && Input::staged(&path).is_ok_and(|input| input.text == patch.text);
                (text, patch, current)
            },
            move |this, (text, patch, current), cx| {
                let applied = current
                    && this
                        .workspace
                        .update(cx, |workspace, cx| {
                            let Some(tab) =
                                workspace.tabs.iter().find(|tab| this.origin.matches(tab))
                            else {
                                return false;
                            };
                            if tab.commit_input.read(cx).content.as_ref() != this.origin.draft {
                                return false;
                            }
                            tab.commit_input.update(cx, |input, cx| {
                                input.set_content(&text);
                                cx.notify();
                            });
                            true
                        })
                        .unwrap_or(false);
                if applied {
                    let _ = this
                        .workspace_window
                        .update(cx, |_, window, _| window.activate_window());
                    let _ = window.update(cx, |_, window, _| window.remove_window());
                } else {
                    this.phase = Phase::Draft {
                        text,
                        patch,
                        error: Some(tr!(
                            "The staged diff, selection, or draft changed. Generate a new draft, or copy this one.",
                            "ステージ済みの差分・選択・下書きのいずれかが変わりました。生成し直すか、この下書きをコピーしてください。"
                        ).into()),
                    };
                }
            },
            cx,
        );
        cx.notify();
    }

    fn jump(&mut self, evidence: &Evidence, cx: &mut Context<Self>) {
        self.jump_failed = !matches!(
            self.workspace.update(cx, |workspace, cx| {
                workspace.jump_to_ai_evidence(&self.origin, evidence, cx)
            }),
            Ok(true)
        );
        if !self.jump_failed {
            let _ = self
                .workspace_window
                .update(cx, |_, window, _| window.activate_window());
        }
        cx.notify();
    }

    fn settings(&self, window: &Window, cx: &mut Context<Self>) {
        let workspace = self.workspace.clone();
        window.defer(cx, move |window, cx| {
            if let Some(workspace) = workspace.upgrade() {
                Nekora::show_settings(workspace, window, true, cx);
            }
        });
    }

    fn content(&self, cx: &Context<Self>) -> AnyElement {
        let block = |text: String| div().w_full().min_w_0().whitespace_normal().child(text);
        match &self.phase {
            Phase::Preparing => {
                muted(tr!("Reading the diff…", "差分を読み込み中…")).into_any_element()
            }
            Phase::Requesting => {
                muted(tr!("Waiting for OpenAI…", "OpenAIの応答を待っています…")).into_any_element()
            }
            Phase::Applying => muted(tr!(
                "Checking staged changes…",
                "ステージ済みの差分を確認中…"
            ))
            .into_any_element(),
            Phase::Error(error) => block(error.clone())
                .text_color(rgb(0xff9292))
                .into_any_element(),
            Phase::Review(input, error) => column()
                .gap(rems(10. / 16.))
                .child(muted(tr_format!(
                    "Review the diff that will be sent to {} using your API key.",
                    "ご自身のAPIキーで {} に送信する差分を確認してください。",
                    ai::DESTINATION
                )))
                .when_some(error.as_ref(), |s, error| {
                    s.child(block(error.clone()).text_color(rgb(0xff9292)))
                })
                .child(
                    block(input.text.clone())
                        .p(px(12.))
                        .rounded(px(6.))
                        .bg(rgb(BG))
                        .font_family("Menlo")
                        .text_size(rems(11. / 16.)),
                )
                .into_any_element(),
            Phase::Draft { text, error, .. } => column()
                .gap(rems(10. / 16.))
                .child(block(text.clone()).p(px(12.)).rounded(px(6.)).bg(rgb(BG)))
                .when_some(error.as_ref(), |s, error| {
                    s.child(block(error.clone()).text_color(rgb(0xff9292)))
                })
                .into_any_element(),
            Phase::Explanation(summary, findings) => {
                column()
                    .gap(rems(12. / 16.))
                    .child(block(summary.clone()))
                    .when(self.jump_failed, |s| {
                        s.child(muted(tr!(
                    "Return to the original commit or working changes to open this line.",
                    "元のコミットまたは作業中の変更を表示してから、この行を開いてください。"
                )).text_color(rgb(0xff9292)))
                    })
                    .children(
                        findings
                            .iter()
                            .enumerate()
                            .map(|(index, (text, evidence))| {
                                let evidence = evidence.clone();
                                let side = if evidence.old { "−" } else { "+" };
                                let label = format!("{}  {side}{}", evidence.path, evidence.number);
                                column()
                                    .gap(px(3.))
                                    .pt(px(8.))
                                    .border_t_1()
                                    .border_color(rgb(LINE))
                                    .child(block(text.clone()))
                                    .child(
                                        row().child(
                                            button_control(("ai-evidence", index))
                                                .max_w_full()
                                                .text_color(rgb(MINT))
                                                .child(div().truncate().child(label))
                                                .on_click(cx.listener(move |this, _, _, cx| {
                                                    this.jump(&evidence, cx)
                                                })),
                                        ),
                                    )
                            }),
                    )
                    .into_any_element()
            }
        }
    }
}

impl Render for AiWindow {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let content_id = match self.phase {
            Phase::Review(..) => "ai-diff-preview",
            Phase::Draft { .. } | Phase::Explanation(..) => "ai-result",
            _ => "ai-status",
        };
        column()
            .size_full()
            .min_h_0()
            .bg(rgb(PANEL))
            .text_color(rgb(TEXT))
            .font_family(".AppleSystemUIFont")
            .text_size(rems(13. / 16.))
            .line_height(rems(20. / 16.))
            .track_focus(&self.focus)
            .on_action(|_: &FocusNext, window, _| window.focus_next())
            .on_action(|_: &FocusPrevious, window, _| window.focus_prev())
            .on_action(|_: &Escape, window, _| window.remove_window())
            .on_action(|_: &CloseTab, window, _| window.remove_window())
            .child(
                column()
                    .flex_none()
                    .gap(px(2.))
                    .p(px(16.))
                    .border_b_1()
                    .border_color(rgb(LINE))
                    .child(
                        div()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(self.scope.title()),
                    )
                    .child(muted(self.label.clone()).truncate()),
            )
            .child(
                identified(column(), content_id)
                    .flex_1()
                    .min_h_0()
                    .min_w_0()
                    .p(px(16.))
                    .overflow_y_scroll()
                    .child(self.content(cx)),
            )
            .child(
                row()
                    .flex_none()
                    .gap(px(6.))
                    .p(px(12.))
                    .border_t_1()
                    .border_color(rgb(LINE))
                    .when(matches!(self.phase, Phase::Review(..)), |s| {
                        s.child(
                            button_control("ai-open-settings")
                                .child(tr!("AI Settings", "AI設定"))
                                .on_click(
                                    cx.listener(|this, _, window, cx| this.settings(window, cx)),
                                ),
                        )
                    })
                    .child(div().flex_1())
                    .child(
                        button_control("ai-close")
                            .child(tr!("Close", "閉じる"))
                            .on_click(|_, window, _| window.remove_window()),
                    )
                    .when(matches!(self.phase, Phase::Review(..)), |s| {
                        s.child(
                            primary("ai-send", tr!("Send to OpenAI", "OpenAIに送信"))
                                .on_click(cx.listener(|this, _, _, cx| this.send(cx))),
                        )
                    })
                    .when_some(
                        match &self.phase {
                            Phase::Draft { text, .. } => Some(text.clone()),
                            _ => None,
                        },
                        |s, text| {
                            s.child(
                                button_control("ai-copy-draft")
                                    .child(tr!("Copy", "コピー"))
                                    .on_click(move |_, _, cx| {
                                        cx.write_to_clipboard(ClipboardItem::new_string(
                                            text.clone(),
                                        ))
                                    }),
                            )
                            .child(
                                primary(
                                    "ai-apply-draft",
                                    if self.origin.draft.is_empty() {
                                        tr!("Use Draft", "下書きを反映")
                                    } else {
                                        tr!("Replace Draft", "既存の下書きを置き換え")
                                    },
                                )
                                .on_click(
                                    cx.listener(|this, _, window, cx| this.apply(window, cx)),
                                ),
                            )
                        },
                    ),
            )
    }
}
