use super::*;
use crate::ai;
use crate::i18n::{tr, tr_format};

fn title() -> &'static str {
    tr!("Nekora Settings", "Nekoraの設定")
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Category {
    Appearance,
    Language,
    Updates,
    Ai,
}

impl Category {
    fn label(self) -> &'static str {
        match self {
            Self::Appearance => tr!("Appearance", "外観"),
            Self::Language => tr!("Language", "言語"),
            Self::Updates => tr!("Updates", "アップデート"),
            Self::Ai => "AI",
        }
    }
}

pub(super) struct SettingsWindow {
    workspace: WeakEntity<Nekora>,
    focus: FocusHandle,
    scroll: ScrollHandle,
    category: Category,
    language_save_failed: bool,
    api_key: Option<bool>,
    api_key_busy: bool,
    api_key_error: Option<&'static str>,
}

impl SettingsWindow {
    pub(super) fn open(
        workspace: WeakEntity<Nekora>,
        workspace_window: &Window,
        show_ai: bool,
        cx: &mut App,
    ) -> anyhow::Result<WindowHandle<Self>> {
        let display = workspace_window.display(cx).map(|display| display.id());
        let bounds = Bounds::centered(display, size(px(700.), px(506.)), cx);
        cx.open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                window_min_size: Some(size(px(610.), px(370.))),
                display_id: display,
                titlebar: Some(TitlebarOptions {
                    title: Some(title().into()),
                    appears_transparent: true,
                    traffic_light_position: Some(point(px(20.), px(16.))),
                }),
                ..Default::default()
            },
            move |window, cx| {
                cx.new(|cx| {
                    let focus = cx.focus_handle();
                    window.focus(&focus);
                    let session_enabled = workspace
                        .upgrade()
                        .is_some_and(|workspace| workspace.read(cx).session_path.is_some());
                    let mut view = Self {
                        workspace,
                        focus,
                        scroll: ScrollHandle::new(),
                        category: Category::Appearance,
                        language_save_failed: false,
                        api_key: None,
                        api_key_busy: false,
                        api_key_error: None,
                    };
                    if show_ai {
                        view.show_ai(cx);
                    } else if session_enabled {
                        view.read_key(cx);
                    }
                    view
                })
            },
        )
    }

    fn category_button(&self, category: Category, cx: &Context<Self>) -> impl IntoElement {
        let (id, asset, size) = match category {
            Category::Appearance => ("settings-appearance", "monitor", 16.),
            Category::Language => ("settings-language", "settings", 16.),
            Category::Updates => ("settings-updates", "refresh-cw", 20.),
            Category::Ai => ("settings-ai", "lock", 16.),
        };
        button_control(id)
            .w_full()
            .h(px(36.))
            .gap(px(10.))
            .rounded(px(7.))
            .font_weight(FontWeight::MEDIUM)
            .text_color(rgb(SECOND))
            .child(icon(asset).size(px(size)))
            .child(category.label())
            .when(self.category == category, |button| {
                button.bg(rgb(SELECT)).text_color(rgb(MINT))
            })
            .on_click(cx.listener(move |this, _, _, cx| {
                this.category = category;
                // The scroll view has one direct child per section, followed by the footer.
                match category {
                    Category::Appearance => this.scroll.scroll_to_top_of_item(0),
                    Category::Language => this.scroll.scroll_to_item(1),
                    Category::Updates => this.scroll.scroll_to_item(2),
                    Category::Ai => this.show_ai(cx),
                }
                cx.notify();
            }))
    }

    pub(super) fn show_ai(&mut self, cx: &mut Context<Self>) {
        self.category = Category::Ai;
        self.scroll.scroll_to_item(3);
        if self
            .workspace
            .upgrade()
            .is_some_and(|workspace| workspace.read(cx).session_path.is_some())
        {
            self.read_key(cx);
        }
        cx.notify();
    }

    fn read_key(&mut self, cx: &mut Context<Self>) {
        if self.api_key_busy {
            return;
        }
        self.api_key_busy = true;
        let task = cx.background_executor().spawn(async { ai::key_status() });
        cx.spawn(async move |weak, cx| {
            let status = task.await;
            let _ = weak.update(cx, |this, cx| {
                this.api_key_busy = false;
                this.api_key = (status >= 0).then_some(status == 1);
                this.api_key_error = (status < 0).then_some(ai::keychain_error());
                cx.notify();
            });
        })
        .detach();
    }

    fn change_key(&mut self, cx: &mut Context<Self>) {
        self.api_key_busy = true;
        self.api_key_error = None;
        let result = ai::prompt_key(tr!("Save", "保存"), tr!("Cancel", "キャンセル"));
        cx.spawn(async move |weak, cx| {
            let status = result.recv().await.unwrap_or(-1);
            let _ = weak.update(cx, |this, cx| {
                this.api_key_busy = false;
                match status {
                    1 => this.api_key = Some(true),
                    0 => {}
                    -2 => {
                        this.api_key_error = Some(tr!(
                            "Enter a valid OpenAI API key.",
                            "有効なOpenAI APIキーを入力してください。"
                        ))
                    }
                    _ => this.api_key_error = Some(ai::keychain_error()),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn remove_key(&mut self, cx: &mut Context<Self>) {
        self.api_key_busy = true;
        self.api_key_error = None;
        let task = cx.background_executor().spawn(async { ai::delete_key() });
        cx.spawn(async move |weak, cx| {
            let status = task.await;
            let _ = weak.update(cx, |this, cx| {
                this.api_key_busy = false;
                if status == 0 {
                    this.api_key = Some(false);
                } else {
                    this.api_key_error = Some(ai::keychain_error());
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn ai_settings(&self, session_enabled: bool, cx: &Context<Self>) -> impl IntoElement {
        let status = if !session_enabled {
            tr!(
                "Unavailable with --no-session",
                "--no-session では利用できません"
            )
        } else if self.api_key_busy {
            tr!("Working…", "処理中…")
        } else {
            match self.api_key {
                Some(true) => tr!(
                    "Key saved in macOS Keychain",
                    "macOSのキーチェーンに登録済み"
                ),
                Some(false) => tr!("No key saved", "APIキーは未登録です"),
                None => tr!("Key status unavailable", "APIキーの状態を確認できません"),
            }
        };
        column().w_full().flex_none().gap(px(8.)).pt(px(16.))
            .border_t_1().border_color(rgb(LINE))
            .child(heading(Category::Ai.label(), 17.))
            .child(div().font_weight(FontWeight::MEDIUM).child("OpenAI API Key"))
            .child(muted(tr!(
                "Nekora sends each diff you approve directly to OpenAI using your key. API usage is billed to your OpenAI account.",
                "確認した差分は、ご自身のAPIキーを使ってOpenAIに直接送信されます。利用料はOpenAIのアカウントに請求されます。"
            )))
            .child(muted(status))
            .when_some(self.api_key_error, |s, error| s.child(muted(error).text_color(rgb(0xff9292))))
            .when(session_enabled, |s| s.child(row().gap(px(8.))
                .child(button_control("ai-change-key").bg(rgb(CONTROL))
                    .child(if self.api_key == Some(true) {
                        tr!("Replace Key", "APIキーを変更")
                    } else {
                        tr!("Add Key", "APIキーを登録")
                    })
                    .when_else(self.api_key_busy,
                        |s| s.opacity(0.45).cursor_default().tab_stop(false),
                        |s| s.on_click(cx.listener(|this, _, _, cx| this.change_key(cx)))))
                .when(self.api_key == Some(true), |s| s.child(button_control("ai-remove-key")
                    .child(tr!("Remove Key", "APIキーを削除"))
                    .when_else(self.api_key_busy,
                        |s| s.opacity(0.45).cursor_default().tab_stop(false),
                        |s| s.on_click(cx.listener(|this, _, _, cx| this.remove_key(cx))))))))
    }

    fn change_font_size(&self, value: u8, cx: &mut Context<Self>) {
        if self
            .workspace
            .update(cx, |workspace, cx| workspace.set_font_size(value, cx))
            .is_ok()
        {
            cx.notify();
        }
    }

    fn appearance(&self, font_size: u8, cx: &Context<Self>) -> impl IntoElement {
        let standard = crate::state::Appearance::default().font_size();
        let value = if font_size == standard {
            tr_format!("{font_size} px · Default", "{font_size} px · 標準")
        } else {
            format!("{font_size} px")
        };
        column()
            .w_full()
            .flex_none()
            .gap(px(16.))
            .child(
                row()
                    .justify_between()
                    .child(heading(Category::Appearance.label(), 21.))
                    .child(
                        button_control("reset-font-size")
                            .child(tr!("Reset to Default", "標準に戻す"))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.change_font_size(standard, cx)
                            })),
                    ),
            )
            .child(
                column()
                    .gap(px(8.))
                    .child(
                        row()
                            .justify_between()
                            .text_size(px(12.))
                            .text_color(rgb(SECOND))
                            .child(tr!("Text Size", "文字サイズ"))
                            .child(
                                div()
                                    .px(px(8.))
                                    .py(px(4.))
                                    .rounded(px(5.))
                                    .bg(rgb(SELECT))
                                    .text_size(px(11.))
                                    .line_height(px(16.))
                                    .text_color(rgb(MINT))
                                    .child(value),
                            ),
                    )
                    .child(
                        row()
                            .gap(px(6.))
                            .p(px(4.))
                            .rounded(px(6.))
                            .border_1()
                            .border_color(rgb(LINE))
                            .bg(rgb(BG))
                            .children((11u8..=18).map(|size| {
                                button_control(("font-size", usize::from(size)))
                                    .flex_1()
                                    .min_w_0()
                                    .max_w(px(49.))
                                    .h(px(32.))
                                    .px(px(0.))
                                    .justify_center()
                                    .child(size.to_string())
                                    .when(size == font_size, |button| {
                                        button
                                            .bg(rgb(SELECT))
                                            .border_color(rgb(MINT))
                                            .text_color(rgb(MINT))
                                            .focus(|style| style.border_color(rgb(TEXT)))
                                    })
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.change_font_size(size, cx)
                                    }))
                            })),
                    ),
            )
            .child(preview(font_size))
    }

    fn language(
        &self,
        selected: LanguagePreference,
        session_enabled: bool,
        cx: &Context<Self>,
    ) -> impl IntoElement {
        use LanguagePreference::{English, Japanese, System};

        let detail = if !session_enabled {
            tr!(
                "Language changes are unavailable when settings are disabled.",
                "設定を保存しないセッションでは言語を変更できません。"
            )
        } else {
            tr!(
                "Language changes take effect after restarting Nekora.",
                "言語の変更はNekoraの再起動後に反映されます。"
            )
        };
        column()
            .w_full()
            .flex_none()
            .gap(px(8.))
            .pt(px(16.))
            .border_t_1()
            .border_color(rgb(LINE))
            .child(heading(Category::Language.label(), 17.))
            .child(
                row().gap(px(8.)).children(
                    [
                        (
                            "language-system",
                            System,
                            tr!("Use System Language", "システムに従う"),
                        ),
                        ("language-english", English, "English"),
                        ("language-japanese", Japanese, "日本語"),
                    ]
                    .map(|(id, preference, label)| {
                        let checked = preference == selected;
                        button_control(id)
                            .h(px(32.))
                            .child(icon("circle-check").size(px(14.)).opacity(if checked {
                                1.
                            } else {
                                0.
                            }))
                            .child(label)
                            .when(checked, |button| {
                                button
                                    .bg(rgb(SELECT))
                                    .text_color(rgb(MINT))
                                    .border_color(rgb(MINT))
                                    .focus(|style| style.border_color(rgb(TEXT)))
                            })
                            .when_else(
                                session_enabled,
                                |button| {
                                    button.on_click(cx.listener(move |this, _, _, cx| {
                                        this.language_save_failed = this
                                            .workspace
                                            .update(cx, |workspace, cx| {
                                                workspace.set_language(preference, cx)
                                            })
                                            .is_ok_and(|saved| !saved);
                                        cx.notify();
                                    }))
                                },
                                |button| button.tab_index(-1).cursor_default().opacity(0.5),
                            )
                    }),
                ),
            )
            .child(muted(detail))
            .when(self.language_save_failed, |section| {
                section.child(
                    muted(tr!(
                        "Could not save the language setting.",
                        "言語設定を保存できませんでした。"
                    ))
                    .text_color(rgb(0xff9292)),
                )
            })
    }

    fn updates(&self, cx: &Context<Self>) -> impl IntoElement {
        #[cfg(feature = "sparkle")]
        let (enabled, detail) = (
            crate::updater::automatic(),
            tr!(
                "Check for new versions of Nekora",
                "Nekoraの新しいバージョンを確認"
            ),
        );
        #[cfg(not(feature = "sparkle"))]
        let (enabled, detail) = (
            false,
            tr!("Available in the distributed app", "配布版で利用できます"),
        );

        let toggle = identified(row(), "automatic-updates")
            .w(px(54.))
            .h(px(24.))
            .flex_none()
            .px(px(2.))
            .rounded_full()
            .border_1()
            .border_color(gpui::transparent_black())
            .bg(rgb(if enabled { 0x0a74fa } else { CONTROL }))
            .when(enabled, |track| track.justify_end())
            .child(div().w(px(30.)).h(px(20.)).rounded_full().bg(rgb(
                if cfg!(feature = "sparkle") {
                    TEXT
                } else {
                    MUTED
                },
            )));
        #[cfg(feature = "sparkle")]
        let toggle = toggle
            .tab_index(0)
            .cursor_pointer()
            .focus(|style| style.border_color(rgb(TEXT)))
            .on_click(cx.listener(move |_, _, _, cx| {
                crate::updater::set_automatic(!crate::updater::automatic());
                cx.notify();
            }));
        #[cfg(not(feature = "sparkle"))]
        let _ = cx;

        column()
            .w_full()
            .flex_none()
            .gap(px(8.))
            .pt(px(16.))
            .border_t_1()
            .border_color(rgb(LINE))
            .child(heading(Category::Updates.label(), 17.))
            .child(
                row()
                    .justify_between()
                    .gap(px(12.))
                    .child(
                        column()
                            .gap(px(4.))
                            .child(
                                div()
                                    .text_size(px(14.))
                                    .font_weight(FontWeight::MEDIUM)
                                    .child(tr!(
                                        "Automatically Check for Updates",
                                        "アップデートを自動で確認"
                                    )),
                            )
                            .child(muted(detail)),
                    )
                    .child(toggle),
            )
    }
}

impl Render for SettingsWindow {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (font_size, language, session_enabled) = self
            .workspace
            .upgrade()
            .map(|workspace| {
                let workspace = workspace.read(cx);
                (
                    workspace.session.appearance.font_size(),
                    workspace.session.language,
                    workspace.session_path.is_some(),
                )
            })
            .unwrap_or((
                crate::state::Appearance::default().font_size(),
                LanguagePreference::default(),
                false,
            ));

        identified(column(), "settings-screen")
            .size_full()
            .overflow_hidden()
            .bg(rgb(PANEL))
            .text_color(rgb(TEXT))
            .font_family(".AppleSystemUIFont")
            .text_size(px(13.))
            .line_height(px(19.))
            .track_focus(&self.focus)
            .on_action(|_: &FocusNext, window, _| window.focus_next())
            .on_action(|_: &FocusPrevious, window, _| window.focus_prev())
            .on_action(|_: &OpenSettings, window, _| window.activate_window())
            .on_action(|_: &Escape, window, _| window.remove_window())
            .on_action(|_: &CloseTab, window, _| window.remove_window())
            .on_action(cx.listener(|this, action: &OpenRepository, window, cx| {
                let _ = this
                    .workspace
                    .update(cx, |workspace, cx| workspace.pick(action, window, cx));
            }))
            .child(
                row()
                    .h(px(45.))
                    .flex_none()
                    .justify_center()
                    .border_b_1()
                    .border_color(rgb(LINE))
                    .bg(rgb(BAR))
                    .text_size(px(14.))
                    .font_weight(FontWeight::MEDIUM)
                    .on_mouse_down(MouseButton::Left, |_, window, _| window.start_window_move())
                    .child(title()),
            )
            .child(
                div()
                    .flex()
                    .flex_1()
                    .min_h_0()
                    .child(
                        column()
                            .w(px(175.))
                            .flex_none()
                            .px(px(16.))
                            .py(px(20.))
                            .gap(px(8.))
                            .border_r_1()
                            .border_color(rgb(LINE))
                            .bg(rgb(SIDE))
                            .child(
                                div()
                                    .text_size(px(11.))
                                    .line_height(px(16.))
                                    .text_color(rgb(MUTED))
                                    .child(tr!("Settings", "設定項目")),
                            )
                            .child(self.category_button(Category::Appearance, cx))
                            .child(self.category_button(Category::Language, cx))
                            .child(self.category_button(Category::Updates, cx))
                            .child(self.category_button(Category::Ai, cx)),
                    )
                    .child(
                        identified(column(), "settings-sections")
                            .min_w_0()
                            .flex_1()
                            .p(px(20.))
                            .gap(px(16.))
                            .overflow_y_scroll()
                            .track_scroll(&self.scroll)
                            .child(self.appearance(font_size, cx))
                            .child(self.language(language, session_enabled, cx))
                            .child(self.updates(cx))
                            .child(self.ai_settings(session_enabled, cx))
                            .child(
                                row()
                                    .flex_none()
                                    .gap(px(6.))
                                    .child(icon("circle-check").size(px(20.)))
                                    .child(muted(if session_enabled {
                                        tr!(
                                            "Changes are saved automatically",
                                            "変更は自動で保存されます"
                                        )
                                    } else {
                                        tr!(
                                            "Changes apply to this session only",
                                            "このセッションにのみ適用されます"
                                        )
                                    })),
                            ),
                    ),
            )
    }
}

fn heading(label: &'static str, size: f32) -> Div {
    div()
        .text_size(px(size))
        .line_height(px((size * 1.43).round()))
        .font_weight(FontWeight::BOLD)
        .child(label)
}

fn preview(font_size: u8) -> Div {
    let size = f32::from(font_size);
    column()
        .gap(px(10.))
        .p(px(16.))
        .rounded(px(8.))
        .border_1()
        .border_color(rgb(LINE))
        .bg(rgb(BG))
        .child(
            row()
                .justify_between()
                .text_size(px(12.))
                .text_color(rgb(SECOND))
                .child(tr!("Preview", "プレビュー"))
                .child(
                    row()
                        .gap(px(6.))
                        .text_size(px(11.))
                        .child(div().size(px(6.)).rounded_full().bg(rgb(MINT)))
                        .child(tr!("Live", "即時反映")),
                ),
        )
        .child(
            row()
                .gap(px(8.))
                .text_size(px(size))
                .line_height(px((size * 1.46).round()))
                .text_color(rgb(MINT))
                .font_family("Menlo")
                .child(icon("git-branch").size(px(20.)))
                .child("feature/settings"),
        )
        .child(
            div()
                .text_size(px(size))
                .line_height(px((size * 1.46).round()))
                .font_weight(FontWeight::MEDIUM)
                .child(tr!(
                    "feat: improve history display",
                    "feat: 履歴の表示を整える"
                )),
        )
        .child(
            div()
                .text_size(px((size - 1.).max(11.)))
                .line_height(px((size * 1.38).round()))
                .text_color(rgb(0xa8dcb7))
                .font_family("Menlo")
                .child(format!("+ let font_size = {font_size};")),
        )
}
