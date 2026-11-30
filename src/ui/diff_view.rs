use super::{
    BAR, BG, CONTROL, LINE, MINT, MUTED, Nekora, PANEL, SECOND, SELECT, Tab, button, column, icon,
    muted, row,
};
use crate::{
    diff::{self, Mode as DiffMode, SplitRow},
    git::{DiffLine, Operation, Selection},
};
use gpui::{prelude::*, *};
use std::collections::HashMap;

const CODE_ROW_HEIGHT: f32 = 22. / 16.;
const CODE_FONT_SIZE: f32 = 12. / 16.;
const LINE_NUMBER_WIDTH: f32 = 52.;
const SIGN_WIDTH: f32 = 22.;
const CODE_RIGHT_PADDING: f32 = 20.;

struct HunkScroll {
    offset: Pixels,
    width_in_rems: f32,
}

impl HunkScroll {
    fn max_offset(&self, viewport_width: Pixels, rem_size: Pixels) -> Pixels {
        let gutters = px(2. * LINE_NUMBER_WIDTH + SIGN_WIDTH + CODE_RIGHT_PADDING);
        (rem_size * self.width_in_rems + gutters - viewport_width).max(px(0.))
    }
}

#[derive(Default)]
pub(super) struct PatchState {
    generation: u64,
    hunk_scroll: HashMap<usize, HunkScroll>,
    pub(super) loading: bool,
    pub(super) preview: diff::Preview,
}

impl PatchState {
    pub(super) fn release_texture(&mut self, cx: &mut App) {
        if let Some(Ok(preview)) = self.preview.image.take() {
            // Click handlers can run while the current window is borrowed.
            cx.defer(move |cx| cx.drop_image(preview.image, None));
        }
    }

    pub(super) fn invalidate(&mut self) {
        self.generation += 1;
        self.loading = false;
        self.hunk_scroll.clear();
        self.preview = diff::Preview::default();
    }

    pub(super) fn begin(&mut self) -> u64 {
        self.invalidate();
        self.loading = true;
        self.generation
    }

    pub(super) fn complete(&mut self, generation: u64) -> bool {
        if generation != self.generation || !self.loading {
            return false;
        }
        self.loading = false;
        true
    }
}

fn diff_colors(kind: char) -> (u32, u32) {
    match kind {
        '+' => (0x20372b, 0xa8dcb7),
        '-' => (0x442b2e, 0xee9a98),
        '@' => (0x29333f, 0xa9cce8),
        _ => (BG, 0xd3dad6),
    }
}
fn diff_sign(kind: char) -> &'static str {
    match kind {
        '+' => "+",
        '-' => "−",
        _ => "",
    }
}
fn line_number(number: Option<usize>) -> Div {
    div()
        .w(px(LINE_NUMBER_WIDTH))
        .flex_none()
        .text_right()
        .pr(px(10.))
        .truncate()
        .text_color(rgb(MUTED))
        .child(number.map(|n| n.to_string()).unwrap_or_default())
}
fn diff_meta(line: &DiffLine) -> Div {
    let (bg, fg) = diff_colors(line.kind);
    div()
        .w_full()
        .h(rems(CODE_ROW_HEIGHT))
        .px(px(16.))
        .font_family("Menlo")
        .text_size(rems(12. / 16.))
        .line_height(rems(22. / 16.))
        .bg(rgb(bg))
        .text_color(rgb(fg))
        .truncate()
        .child(line.text.clone())
}
fn split_cell(line: Option<&DiffLine>, old: bool) -> Div {
    let (bg, fg) = line.map(|l| diff_colors(l.kind)).unwrap_or((PANEL, MUTED));
    row()
        .items_start()
        .w(relative(0.5))
        .min_w_0()
        .min_h(rems(22. / 16.))
        .border_r_1()
        .border_color(rgb(LINE))
        .bg(rgb(bg))
        .text_color(rgb(fg))
        .font_family("Menlo")
        .text_size(rems(12. / 16.))
        .line_height(rems(22. / 16.))
        .child(line_number(
            line.and_then(|l| if old { l.old } else { l.new }),
        ))
        .child(
            div()
                .w(px(18.))
                .flex_none()
                .child(line.map(|l| diff_sign(l.kind)).unwrap_or_default()),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .pr(px(12.))
                .whitespace_normal()
                .child(
                    line.map(|l| l.text.replace('\t', "    "))
                        .unwrap_or_default(),
                ),
        )
}

fn unified_code_row(line: &DiffLine, index: usize, offset: Pixels) -> Div {
    let (bg, fg) = diff_colors(line.kind);
    row()
        .h(rems(CODE_ROW_HEIGHT))
        .w_full()
        .font_family("Menlo")
        .text_size(rems(CODE_FONT_SIZE))
        .line_height(rems(CODE_ROW_HEIGHT))
        .bg(rgb(bg))
        .text_color(rgb(fg))
        .child(line_number(line.old))
        .child(line_number(line.new))
        .child(
            div()
                .w(px(SIGN_WIDTH))
                .flex_none()
                .child(diff_sign(line.kind)),
        )
        .child(
            div()
                .relative()
                .flex_1()
                .min_w_0()
                .h_full()
                .overflow_hidden()
                .child(
                    div()
                        .debug_selector(|| format!("diff-code-{index}"))
                        .absolute()
                        .left(-offset)
                        .top_0()
                        .whitespace_nowrap()
                        .child(line.text.replace('\t', "    ")),
                ),
        )
}

impl Nekora {
    pub(super) fn diff(&self, tab: &Tab, cx: &mut Context<Self>) -> AnyElement {
        let file = tab.detail.as_ref().and_then(|d| d.files.get(tab.file));
        let id = tab.id;
        let index = tab.file;
        let image_file = file.is_some_and(|f| crate::image_preview::supported(&f.path));
        let mode = if image_file {
            tab.image_diff_mode
        } else {
            tab.diff_mode
        };
        let split = mode == DiffMode::Split;
        let panel = column()
            .flex_1()
            .h_full()
            .min_h_0()
            .min_w_0()
            .overflow_hidden()
            .bg(rgb(BG))
            .child(
                row()
                    .h(rems(40. / 16.))
                    .flex_none()
                    .px(px(12.))
                    .gap(rems(12. / 16.))
                    .bg(rgb(BAR))
                    .border_b_1()
                    .border_color(rgb(LINE))
                    .child(
                        button("back-to-graph", "グラフへ戻る", "git-branch")
                            .on_click(cx.listener(|this, _, _, cx| this.back_to_graph(cx))),
                    )
                    .child(div().flex_1())
                    .child(
                        row()
                            .gap(rems(3. / 16.))
                            .p(px(3.))
                            .rounded(px(6.))
                            .bg(rgb(BG))
                            .children(
                                [
                                    DiffMode::Image,
                                    DiffMode::Hunk,
                                    DiffMode::Inline,
                                    DiffMode::Split,
                                ]
                                .into_iter()
                                .filter(|m| *m != DiffMode::Image || image_file)
                                .map(|choice| {
                                    super::identified(row(), choice.label())
                                        .tab_index(0)
                                        .h(rems(28. / 16.))
                                        .px(px(14.))
                                        .rounded(px(4.))
                                        .border_1()
                                        .border_color(gpui::transparent_black())
                                        .focus(|s| s.border_color(rgb(MINT)))
                                        .cursor_pointer()
                                        .hover(|s| s.bg(rgb(CONTROL)))
                                        .when(choice == mode, |s| {
                                            s.bg(rgb(SELECT)).text_color(rgb(MINT))
                                        })
                                        .child(choice.label())
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.set_diff_mode(id, choice, cx)
                                        }))
                                }),
                            ),
                    ),
            )
            .child(
                row()
                    .h(rems(36. / 16.))
                    .flex_none()
                    .px(px(16.))
                    .gap(rems(8. / 16.))
                    .border_b_1()
                    .border_color(rgb(LINE))
                    .child(icon("file-code"))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .child(file.map(|f| f.path.clone()).unwrap_or_default()),
                    )
                    .when_some(file.filter(|_| mode != DiffMode::Image), |s, f| {
                        s.child(
                            div()
                                .text_size(rems(11. / 16.))
                                .text_color(rgb(0xa8dcb7))
                                .child(format!("+{}", f.added)),
                        )
                        .child(
                            div()
                                .text_size(rems(11. / 16.))
                                .text_color(rgb(0xee9a98))
                                .child(format!("−{}", f.deleted)),
                        )
                    })
                    .when(tab.selection == Some(Selection::Working), |s| {
                        s.child(
                            button("unstaged", "作業ツリー", "file-code")
                                .when(!tab.staged, |s| s.bg(rgb(SELECT)))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.choose_file(id, index, false, cx)
                                })),
                        )
                        .child(
                            button("staged", "ステージ済み", "circle-check")
                                .when(tab.staged, |s| s.bg(rgb(SELECT)))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.choose_file(id, index, true, cx)
                                })),
                        )
                    }),
            );
        if mode == DiffMode::Image {
            let content = match &tab.patch.preview.image {
                Some(Ok(preview)) => {
                    let (width, height) = preview.dimensions;
                    let label = if preview.deleted {
                        "削除前の画像"
                    } else {
                        "画像"
                    };
                    column()
                        .size_full()
                        .p(px(16.))
                        .gap(px(8.))
                        .child(muted(format!("{label} · {width} × {height} px")))
                        .child(
                            div()
                                .flex_1()
                                .min_h_0()
                                .w_full()
                                .overflow_hidden()
                                .bg(rgb(0x858585))
                                .child(
                                    img(preview.image.clone())
                                        .size_full()
                                        .object_fit(ObjectFit::ScaleDown),
                                ),
                        )
                }
                result => {
                    let message = match result {
                        Some(Err(error)) => error.as_str(),
                        _ if tab.patch.loading => "画像を読み込み中…",
                        _ => "この表示対象に差分はありません",
                    };
                    column()
                        .size_full()
                        .justify_center()
                        .items_center()
                        .child(muted(message.to_owned()))
                }
            };
            return panel
                .child(div().flex_1().min_h_0().child(content))
                .into_any_element();
        }
        panel
            .child(
                row()
                    .h(rems(28. / 16.))
                    .flex_none()
                    .bg(rgb(PANEL))
                    .border_b_1()
                    .border_color(rgb(LINE))
                    .when(split, |s| {
                        s.child(
                            div()
                                .w(relative(0.5))
                                .pl(px(16.))
                                .text_color(rgb(SECOND))
                                .child("変更前"),
                        )
                        .child(
                            div()
                                .w(relative(0.5))
                                .pl(px(16.))
                                .border_l_1()
                                .border_color(rgb(LINE))
                                .text_color(rgb(SECOND))
                                .child("変更後"),
                        )
                    })
                    .when(!split, |s| {
                        s.child(
                            muted(if mode == DiffMode::Hunk {
                                "変更箇所と前後5行"
                            } else {
                                "ファイル全体 · 削除 / 追加を一列で表示"
                            })
                            .pl(px(16.)),
                        )
                    }),
            )
            .when(tab.patch.preview.lines.is_empty(), |s| {
                let limit = tab.patch.preview.limit;
                let message = if let Some(limit) = limit {
                    limit.to_string()
                } else if tab.patch.loading {
                    "差分を読み込み中…".into()
                } else {
                    "この表示対象に差分はありません".into()
                };
                s.child(
                    column()
                        .flex_1()
                        .justify_center()
                        .items_center()
                        .px(px(16.))
                        .text_center()
                        .gap(rems(12. / 16.))
                        .child(icon("file-code").size(px(28.)))
                        .child(muted(message))
                        .when(
                            mode != DiffMode::Hunk
                                && matches!(
                                    limit,
                                    Some(
                                        crate::git::PreviewLimit::PatchBytes
                                            | crate::git::PreviewLimit::PatchRows
                                    ),
                                ),
                            |s| {
                                s.child(muted(
                                    "Hunk表示に切り替えると変更箇所を確認できる場合があります",
                                ))
                            },
                        ),
                )
            })
            .when(!tab.patch.preview.lines.is_empty() && split, |s| {
                s.child(
                    list(
                        tab.split_scroll.clone(),
                        cx.processor(|this, index, _, cx| {
                            let tab = this.current().unwrap();
                            match tab.patch.preview.split_rows[index] {
                                SplitRow::Meta(i) => {
                                    this.diff_hunk_header(tab, i, cx).into_any_element()
                                }
                                SplitRow::Pair(left, right) => div()
                                    .flex()
                                    .w_full()
                                    .child(split_cell(
                                        left.map(|i| &tab.patch.preview.lines[i]),
                                        true,
                                    ))
                                    .child(split_cell(
                                        right.map(|i| &tab.patch.preview.lines[i]),
                                        false,
                                    ))
                                    .into_any_element(),
                            }
                        }),
                    )
                    .flex_1()
                    .min_h_0(),
                )
            })
            .when(!tab.patch.preview.lines.is_empty() && !split, |s| {
                s.child(
                    uniform_list(
                        "diff-lines",
                        tab.patch.preview.lines.len(),
                        cx.processor(|this, range: std::ops::Range<usize>, window, cx| {
                            let tab = this.current().unwrap();
                            let preview = &tab.patch.preview;
                            let viewport_width =
                                tab.diff_scroll.0.borrow().base_handle.bounds().size.width;
                            range
                                .map(|i| {
                                    let section = preview
                                        .sections
                                        .partition_point(|section| section.start <= i)
                                        - 1;
                                    let offset = tab.patch.hunk_scroll.get(&section).map_or(
                                        px(0.),
                                        |scroll| {
                                            scroll.offset.min(
                                                scroll
                                                    .max_offset(viewport_width, window.rem_size()),
                                            )
                                        },
                                    );
                                    let line = &preview.lines[i];
                                    let element = if line.kind == '@' {
                                        this.diff_hunk_header(tab, i, cx)
                                    } else {
                                        unified_code_row(line, i, offset)
                                    };
                                    element
                                        .on_scroll_wheel(cx.listener(
                                            move |this, event, window, cx| {
                                                this.scroll_diff_hunk(section, event, window, cx);
                                            },
                                        ))
                                        .into_any_element()
                                })
                                .collect::<Vec<_>>()
                        }),
                    )
                    .flex_1()
                    .min_h_0()
                    .track_scroll(tab.diff_scroll.clone()),
                )
            })
            .into_any_element()
    }

    fn scroll_diff_hunk(
        &mut self,
        section: usize,
        event: &ScrollWheelEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let rem_size = window.rem_size();
        let delta = event.delta.pixel_delta(rem_size * CODE_ROW_HEIGHT);
        let dx = if event.shift && delta.x == px(0.) {
            delta.y
        } else {
            delta.x
        };
        if dx == px(0.) || (!event.shift && delta.x.abs() < delta.y.abs()) {
            return;
        }
        let Some(tab) = self.tabs.iter_mut().find(|tab| Some(tab.id) == self.active) else {
            return;
        };
        let preview = &tab.patch.preview;
        let Some(line) = preview.sections[section].widest_line else {
            return;
        };
        let scroll = tab.patch.hunk_scroll.entry(section).or_insert_with(|| {
            let text = preview.lines[line].text.replace('\t', "    ");
            let run = TextRun {
                len: text.len(),
                font: font("Menlo"),
                color: rgb(SECOND).into(),
                background_color: None,
                underline: None,
                strikethrough: None,
            };
            let width = window
                .text_system()
                .shape_line(text.into(), rem_size * CODE_FONT_SIZE, &[run], None)
                .width;
            HunkScroll {
                width_in_rems: width / rem_size,
                offset: px(0.),
            }
        });
        let viewport_width = tab.diff_scroll.0.borrow().base_handle.bounds().size.width;
        let max_offset = scroll.max_offset(viewport_width, rem_size);
        let offset = scroll.offset.min(max_offset);
        scroll.offset = (offset - dx).clamp(px(0.), max_offset);
        cx.notify();
        cx.stop_propagation();
    }

    fn diff_hunk_header(&self, tab: &Tab, line_index: usize, cx: &mut Context<Self>) -> Div {
        let line = &tab.patch.preview.lines[line_index];
        let Some(hunk) = tab
            .patch
            .preview
            .hunk_actions
            .get(line_index)
            .copied()
            .flatten()
        else {
            return diff_meta(line);
        };
        let Some(file) = tab.detail.as_ref().and_then(|d| d.files.get(tab.file)) else {
            return diff_meta(line);
        };
        let Some(patch) = tab.patch.preview.staging.as_ref() else {
            return diff_meta(line);
        };
        let (id, staged) = (tab.id, tab.staged);
        let enabled = !tab.busy && !tab.loading && !tab.patch.loading;
        let file = file.clone();
        let expected = patch.clone();
        row()
            .w_full()
            .h(rems(22. / 16.))
            .px(px(12.))
            .gap(rems(8. / 16.))
            .bg(rgb(PANEL))
            .border_b_1()
            .border_color(rgb(LINE))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .font_family("Menlo")
                    .text_size(rems(11. / 16.))
                    .text_color(rgb(SECOND))
                    .child(line.text.clone()),
            )
            .child(
                button(
                    ("apply-diff-hunk", hunk),
                    if tab.busy {
                        "処理中…"
                    } else if staged {
                        "Unstage Hunk"
                    } else {
                        "Stage Hunk"
                    },
                    if staged { "x" } else { "plus" },
                )
                .flex_none()
                .h(rems(20. / 16.))
                .text_size(rems(11. / 16.))
                .text_color(rgb(MINT))
                .border_color(rgb(0x588d70))
                .bg(rgb(0x263b30))
                .when(!enabled, |s| s.opacity(0.4).cursor_default().tab_index(-1))
                .when(enabled, |s| {
                    s.on_click(cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        this.operate(
                            id,
                            Operation::ApplyHunk {
                                file: file.clone(),
                                staged,
                                expected: expected.patch.clone(),
                                index: hunk,
                            },
                            cx,
                        );
                    }))
                }),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::PatchState;

    #[test]
    fn changing_selection_cancels_loading_and_old_replies_cannot_finish_a_new_request() {
        let mut patch = PatchState::default();
        let old = patch.begin();
        patch.invalidate();
        assert!(!patch.loading);
        assert!(!patch.complete(old));

        let next = patch.begin();
        assert!(!patch.complete(old));
        assert!(patch.loading);
        assert!(patch.complete(next));
        assert!(!patch.loading);
        assert!(!patch.complete(next));
    }
}
