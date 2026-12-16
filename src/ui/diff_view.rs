use super::{
    BAR, BG, CONTROL, GitActionMenu, LINE, MINT, MUTED, Nekora, Notice, PANEL, SECOND, SELECT, Tab,
    ToolbarHint, ai_window::Scope, button, column, icon, muted, row,
};
use crate::i18n::tr;
use crate::{
    diff::{self, Mode as DiffMode, SplitRow},
    git::{DiffLine, HunkLines, Operation, Selection},
};
use gpui::{prelude::*, *};
use std::{collections::HashMap, ops::Range};

const CODE_ROW_HEIGHT: f32 = 22. / 16.;
const CODE_FONT_SIZE: f32 = 12. / 16.;
const LINE_NUMBER_WIDTH: f32 = 52.;
const SIGN_WIDTH: f32 = 22.;
const CODE_RIGHT_PADDING: f32 = 20.;
fn discard_hunk_label() -> &'static str {
    tr!("Discard Changes", "変更を取り消す")
}

#[derive(Clone, Copy)]
pub(super) struct DiffHunkTarget {
    tab_id: usize,
    generation: u64,
    index: Option<usize>,
    line_offset: Option<usize>,
    range: Option<DiffTextSelection>,
}

impl DiffHunkTarget {
    fn new(tab: &Tab, index: Option<usize>) -> Self {
        Self {
            tab_id: tab.id,
            generation: tab.patch.generation,
            index,
            line_offset: None,
            range: None,
        }
    }
}

#[derive(Clone, Copy)]
enum DiffAction {
    Hunk,
    Line(usize),
    Range(DiffTextSelection),
    Discard,
}

fn stage_line_label(staged: bool) -> &'static str {
    if staged {
        tr!("Unstage This Line", "この行のステージを解除")
    } else {
        tr!("Stage This Line", "この行をステージ")
    }
}

fn stage_hunk_label(staged: bool) -> &'static str {
    if staged {
        tr!("Unstage Hunk", "ハンクのステージを解除")
    } else {
        tr!("Stage Hunk", "ハンクをステージ")
    }
}

fn stage_hunk_icon(staged: bool) -> &'static str {
    if staged { "x" } else { "plus" }
}

fn can_discard_hunk(tab: &Tab) -> bool {
    !tab.staged
        && tab
            .patch
            .preview
            .staging
            .as_ref()
            .is_some_and(|patch| patch.can_discard())
}

struct HunkScroll {
    offset: Pixels,
    width_in_rems: f32,
    last_measured_line: usize,
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct DiffTextCell {
    line: usize,
    side: Option<bool>,
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
struct DiffTextPoint {
    line: usize,
    byte: usize,
}

#[derive(Clone, Copy)]
struct DiffTextSelection {
    side: Option<bool>,
    anchor: DiffTextPoint,
    end: DiffTextPoint,
    dragging: bool,
}

impl DiffTextSelection {
    fn bounds(&self) -> (DiffTextPoint, DiffTextPoint) {
        (self.anchor.min(self.end), self.anchor.max(self.end))
    }

    fn range(&self, cell: DiffTextCell, len: usize) -> Option<Range<usize>> {
        let (start, end) = self.bounds();
        if self.side != cell.side || cell.line < start.line || cell.line > end.line {
            return None;
        }
        let from = if cell.line == start.line {
            start.byte
        } else {
            0
        };
        let to = if cell.line == end.line { end.byte } else { len };
        Some(from..to)
    }

    fn covers_cell(&self, cell: DiffTextCell, len: usize) -> bool {
        self.range(cell, len).is_some_and(|range| {
            !range.is_empty() || (len == 0 && cell.line < self.bounds().1.line)
        })
    }

    fn rows<'a>(&self, preview: &'a diff::Preview) -> impl Iterator<Item = (usize, &'a DiffLine)> {
        let (start, end) = self.bounds();
        let side = self.side;
        (start.line..=end.line)
            .zip(&preview.lines[start.line..=end.line])
            .filter(move |(_, line)| match side {
                Some(true) => matches!(line.kind, ' ' | '-'),
                Some(false) => matches!(line.kind, ' ' | '+'),
                None => line.kind != '@',
            })
    }

    fn changes(&self, preview: &diff::Preview) -> Vec<HunkLines> {
        let mut hunks: Vec<HunkLines> = Vec::new();
        if !preview
            .staging
            .as_ref()
            .is_some_and(|patch| patch.can_stage_line())
        {
            return hunks;
        }
        for (line, content) in self.rows(preview) {
            let cell = DiffTextCell {
                line,
                side: self.side,
            };
            if !matches!(content.kind, '+' | '-')
                || !self.covers_cell(cell, diff_text_len(&content.text))
            {
                continue;
            }
            let Some((index, offset)) = preview.hunk_position(line) else {
                continue;
            };
            if let Some(hunk) = hunks.last_mut().filter(|hunk| hunk.index == index) {
                hunk.offsets.push(offset);
            } else {
                hunks.push(HunkLines {
                    index,
                    offsets: vec![offset],
                });
            }
        }
        hunks
    }
}

fn diff_text_len(text: &str) -> usize {
    text.len() + 3 * text.bytes().filter(|&byte| byte == b'\t').count()
}

fn text_index(layout: &TextLayout, text: &str, position: Point<Pixels>) -> usize {
    if text.is_empty() {
        return 0;
    }
    let index = match layout.index_for_position(position) {
        Ok(index) | Err(index) => index,
    };
    text.floor_char_boundary(index.min(text.len()))
}

impl HunkScroll {
    fn max_offset(&self, viewport_width: Pixels, rem_size: Pixels, number_width: f32) -> Pixels {
        let gutters = rem_size * (2. * number_width) + px(SIGN_WIDTH + CODE_RIGHT_PADDING);
        (rem_size * self.width_in_rems + gutters - viewport_width).max(px(0.))
    }
}

#[derive(Default)]
pub(super) struct PatchState {
    pub(super) generation: u64,
    hunk_scroll: HashMap<usize, HunkScroll>,
    text_selection: Option<DiffTextSelection>,
    pub(super) loading: bool,
    pub(super) preview: diff::Preview,
    pub(super) ai_evidence: Option<crate::ai::Evidence>,
    ai_line: Option<usize>,
}

impl PatchState {
    pub(super) fn clear_text_selection(&mut self) {
        self.text_selection = None;
    }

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
        self.clear_text_selection();
        self.ai_evidence = None;
        self.ai_line = None;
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

impl Tab {
    pub(super) fn reveal_ai_line(&mut self) -> bool {
        let Some(evidence) = &self.patch.ai_evidence else {
            return true;
        };
        let Some(index) = self.patch.preview.lines.iter().position(|line| {
            let (kind, number) = if evidence.old {
                ('-', line.old)
            } else {
                ('+', line.new)
            };
            line.kind == kind && number == Some(evidence.number) && line.text == evidence.text
        }) else {
            self.patch.ai_evidence = None;
            return false;
        };
        self.patch.ai_line = Some(index);
        if let Some(row) = self.patch.preview.split_rows.iter().position(|row| {
            matches!(row, SplitRow::Pair(left, right) if *left == Some(index) || *right == Some(index))
        }) {
            self.split_scroll.scroll_to(ListOffset { item_ix: row, offset_in_item: px(0.) });
        }
        self.diff_scroll
            .scroll_to_item_strict(index, ScrollStrategy::Center);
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

fn diff_text_highlights(
    line: &DiffLine,
    changes: &[Range<usize>],
    selection: Option<Range<usize>>,
) -> Vec<(Range<usize>, HighlightStyle)> {
    let mut highlights = Vec::new();
    let selection = selection.filter(|range| !range.is_empty());
    if !changes.is_empty() {
        let (background, foreground) = match line.kind {
            '+' => (0x3d7053, 0xecfff0),
            '-' => (0x884d51, 0xfff0ef),
            _ => unreachable!("only added or deleted lines have character changes"),
        };
        let style = HighlightStyle {
            background_color: Some(rgb(background).into()),
            color: Some(rgb(foreground).into()),
            ..Default::default()
        };
        let mut tabs = line
            .text
            .bytes()
            .enumerate()
            .filter_map(|(index, byte)| (byte == b'\t').then_some(index))
            .peekable();
        let mut tab_offset = 0;
        let mut display_index = |index| {
            while tabs.next_if(|&tab| tab < index).is_some() {
                tab_offset += 3;
            }
            index + tab_offset
        };
        for change in changes {
            let start = display_index(change.start);
            let end = display_index(change.end);
            if let Some(selected) = &selection {
                if start < selected.start {
                    highlights.push((start..end.min(selected.start), style));
                }
                if end > selected.end {
                    highlights.push((start.max(selected.end)..end, style));
                }
            } else {
                highlights.push((start..end, style));
            }
        }
    }
    if let Some(selected) = selection {
        // The selection color takes precedence and text runs must be disjoint.
        let index = highlights.partition_point(|(range, _)| range.end <= selected.start);
        highlights.insert(
            index,
            (
                selected,
                HighlightStyle {
                    background_color: Some(rgb(0x35698d).into()),
                    color: Some(rgb(super::TEXT).into()),
                    ..Default::default()
                },
            ),
        );
    }
    highlights
}

fn diff_sign(kind: char) -> &'static str {
    match kind {
        '+' => "+",
        '-' => "−",
        _ => "",
    }
}
fn number_width(preview: &diff::Preview) -> f32 {
    let digits = 1 + preview.max_line_number.checked_ilog10().unwrap_or(0);
    LINE_NUMBER_WIDTH.max((8 * digits + 10) as f32) / 16.
}

fn line_number(number: Option<usize>, width: f32) -> Div {
    div()
        .w(rems(width))
        .flex_none()
        .text_right()
        .pr(rems(10. / 16.))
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
impl Nekora {
    fn split_cell(
        &self,
        tab: &Tab,
        index: Option<usize>,
        old: bool,
        number_width: f32,
        cx: &mut Context<Self>,
    ) -> Div {
        let line = index.map(|i| &tab.patch.preview.lines[i]);
        let (bg, fg) = line.map(|l| diff_colors(l.kind)).unwrap_or((PANEL, MUTED));
        row()
            .items_start()
            .w(relative(0.5))
            .min_w_0()
            .min_h(rems(22. / 16.))
            .overflow_hidden()
            .border_r_1()
            .border_color(rgb(LINE))
            .bg(rgb(bg))
            .text_color(rgb(fg))
            .font_family("Menlo")
            .text_size(rems(12. / 16.))
            .line_height(rems(22. / 16.))
            .child(
                line_number(
                    line.and_then(|l| if old { l.old } else { l.new }),
                    number_width,
                )
                .when(index.is_some() && index == tab.patch.ai_line, |s| {
                    s.bg(rgb(SELECT)).text_color(rgb(MINT))
                }),
            )
            .child(
                div()
                    .w(px(18.))
                    .flex_none()
                    .child(line.map(|l| diff_sign(l.kind)).unwrap_or_default()),
            )
            .when_some(index, |s, line| {
                s.child(self.selectable_diff_text(
                    tab,
                    DiffTextCell {
                        line,
                        side: Some(old),
                    },
                    div().flex_1().min_w_0().pr(px(12.)).whitespace_normal(),
                    None,
                    cx,
                ))
            })
    }

    fn unified_code_row(
        &self,
        tab: &Tab,
        index: usize,
        offset: Pixels,
        number_width: f32,
        cx: &mut Context<Self>,
    ) -> Div {
        let line = &tab.patch.preview.lines[index];
        let (bg, fg) = diff_colors(line.kind);
        row()
            .h(rems(CODE_ROW_HEIGHT))
            .w_full()
            .font_family("Menlo")
            .text_size(rems(CODE_FONT_SIZE))
            .line_height(rems(CODE_ROW_HEIGHT))
            .bg(rgb(bg))
            .text_color(rgb(fg))
            .child(
                line_number(line.old, number_width)
                    .when(tab.patch.ai_line == Some(index) && line.kind == '-', |s| {
                        s.bg(rgb(SELECT)).text_color(rgb(MINT))
                    }),
            )
            .child(
                line_number(line.new, number_width)
                    .when(tab.patch.ai_line == Some(index) && line.kind == '+', |s| {
                        s.bg(rgb(SELECT)).text_color(rgb(MINT))
                    }),
            )
            .child(
                div()
                    .w(px(SIGN_WIDTH))
                    .flex_none()
                    .child(diff_sign(line.kind)),
            )
            .child(
                self.selectable_diff_text(
                    tab,
                    DiffTextCell {
                        line: index,
                        side: None,
                    },
                    div()
                        .relative()
                        .flex_1()
                        .min_w_0()
                        .h_full()
                        .overflow_hidden(),
                    Some(offset),
                    cx,
                ),
            )
    }

    fn selectable_diff_text(
        &self,
        tab: &Tab,
        cell: DiffTextCell,
        container: Div,
        offset: Option<Pixels>,
        cx: &mut Context<Self>,
    ) -> Div {
        let preview = &tab.patch.preview;
        let line = &preview.lines[cell.line];
        let content: SharedString = line.text.replace('\t', "    ").into();
        let mut text = StyledText::new(content.clone());
        let selection = tab
            .patch
            .text_selection
            .and_then(|selection| selection.range(cell, content.len()));
        let highlights = diff_text_highlights(line, preview.changed_spans(cell.line), selection);
        if !highlights.is_empty() {
            text = text.with_highlights(highlights);
        }
        let id = tab.id;
        let generation = tab.patch.generation;
        let layout = text.layout().clone();
        let down_layout = layout.clone();
        let down_text = content.clone();
        container
            .cursor(CursorStyle::IBeam)
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                    let Some(tab) = this
                        .tabs
                        .iter_mut()
                        .find(|tab| tab.id == id && tab.patch.generation == generation)
                    else {
                        return;
                    };
                    let point = DiffTextPoint {
                        line: cell.line,
                        byte: text_index(&down_layout, &down_text, event.position),
                    };
                    if event.modifiers.shift
                        && let Some(selection) = tab
                            .patch
                            .text_selection
                            .as_mut()
                            .filter(|selection| selection.side == cell.side)
                    {
                        selection.end = point;
                        selection.dragging = true;
                    } else {
                        tab.patch.text_selection = Some(DiffTextSelection {
                            side: cell.side,
                            anchor: point,
                            end: point,
                            dragging: true,
                        });
                    }
                    window.focus(&this.focus);
                    cx.notify();
                }),
            )
            .on_mouse_move(cx.listener(move |this, event: &MouseMoveEvent, _, cx| {
                if !event.dragging() {
                    return;
                }
                let Some(tab) = this
                    .tabs
                    .iter_mut()
                    .find(|tab| tab.id == id && tab.patch.generation == generation)
                else {
                    return;
                };
                let Some(selection) = tab
                    .patch
                    .text_selection
                    .as_mut()
                    .filter(|selection| selection.side == cell.side && selection.dragging)
                else {
                    return;
                };
                let point = DiffTextPoint {
                    line: cell.line,
                    byte: text_index(&layout, &content, event.position),
                };
                if selection.end != point {
                    selection.end = point;
                    cx.notify();
                }
            }))
            .child(
                div()
                    .debug_selector(|| match cell.side {
                        None => format!("diff-code-{}", cell.line),
                        Some(true) => format!("diff-split-before-{}", cell.line),
                        Some(false) => format!("diff-split-after-{}", cell.line),
                    })
                    .when_some(offset, |s, offset| {
                        s.absolute().left(-offset).top_0().whitespace_nowrap()
                    })
                    .child(text),
            )
    }
}

fn code_width_in_rems(line: &DiffLine, window: &Window) -> f32 {
    let text = line.text.replace('\t', "    ");
    if text.is_empty() {
        return 0.;
    }
    let run = TextRun {
        len: text.len(),
        font: font("Menlo"),
        color: rgb(SECOND).into(),
        background_color: None,
        underline: None,
        strikethrough: None,
    };
    let rem_size = window.rem_size();
    let width = window
        .text_system()
        .shape_line(text.into(), rem_size * CODE_FONT_SIZE, &[run], None)
        .width;
    width / rem_size
}

impl Nekora {
    pub(super) fn finish_diff_text_selection(&mut self) {
        if let Some(tab) = self.tabs.iter_mut().find(|tab| Some(tab.id) == self.active)
            && let Some(selection) = &mut tab.patch.text_selection
        {
            selection.dragging = false;
        }
    }

    pub(super) fn copy_diff_text(
        &mut self,
        _: &crate::input::Copy,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(tab) = self.current().filter(|tab| tab.show_diff)
            && let Some(selection) = tab.patch.text_selection.as_ref()
            && selection.anchor != selection.end
        {
            let lines: Vec<_> = selection
                .rows(&tab.patch.preview)
                .map(|(line, content)| {
                    let text = content.text.replace('\t', "    ");
                    let cell = DiffTextCell {
                        line,
                        side: selection.side,
                    };
                    let range = selection.range(cell, text.len()).unwrap();
                    text[range].to_owned()
                })
                .collect();
            if !lines.is_empty() {
                cx.write_to_clipboard(ClipboardItem::new_string(lines.join("\n")));
                cx.stop_propagation();
            }
        }
    }

    pub(super) fn diff(
        &self,
        tab: &Tab,
        viewport_width: Pixels,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let file = tab.detail.as_ref().and_then(|d| d.files.get(tab.file));
        let id = tab.id;
        let index = tab.file;
        let preview = file.and_then(|file| DiffMode::preview_for(&file.path));
        let mode = tab.diff_mode_for(preview);
        let split = mode == DiffMode::Split;
        let compact = viewport_width < window.rem_size() * (460. / 16.);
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
                    .px(px(if compact { 8. } else { 12. }))
                    .gap(px(if compact { 4. } else { 12. }))
                    .bg(rgb(BAR))
                    .border_b_1()
                    .border_color(rgb(LINE))
                    .child(
                        button(
                            "back-to-graph",
                            if compact {
                                ""
                            } else {
                                tr!("Back to Graph", "グラフへ戻る")
                            },
                            "git-branch",
                        )
                        .flex_none()
                        .when(compact, |s| {
                            s.px(px(7.)).tooltip(|_, cx| {
                                cx.new(|_| {
                                    super::ToolbarHint(
                                        tr!("Back to Graph (Esc)", "グラフへ戻る (Esc)").into(),
                                    )
                                })
                                .into()
                            })
                        })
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
                                    preview,
                                    Some(DiffMode::Hunk),
                                    Some(DiffMode::Inline),
                                    Some(DiffMode::Split),
                                ]
                                .into_iter()
                                .flatten()
                                .map(|choice| {
                                    super::identified(row(), choice.id())
                                        .tab_index(0)
                                        .flex_none()
                                        .whitespace_nowrap()
                                        .h(rems(28. / 16.))
                                        .px(px(if compact { 4. } else { 14. }))
                                        .when(compact, |s| s.text_size(rems(11. / 16.)))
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
                    .px(px(if compact { 8. } else { 16. }))
                    .gap(px(if compact { 4. } else { 8. }))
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
                    .when_some(
                        file.filter(|_| !mode.is_preview())
                            .and_then(|file| file.diff_stats(None)),
                        |s, stats| s.child(super::diff_stats_badges(stats, 11., None)),
                    )
                    .when(tab.selection == Some(Selection::Working), |s| {
                        s.child(
                            button("unstaged", tr!("Working Tree", "作業ツリー"), "file-code")
                                .flex_none()
                                .when(compact, |s| s.px(px(6.)).gap(px(4.)))
                                .when(!tab.staged, |s| s.bg(rgb(SELECT)))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.choose_file(id, index, false, cx)
                                })),
                        )
                        .child(
                            button("staged", tr!("Staged", "ステージ済み"), "circle-check")
                                .flex_none()
                                .when(compact, |s| s.px(px(6.)).gap(px(4.)))
                                .when(tab.staged, |s| s.bg(rgb(SELECT)))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.choose_file(id, index, true, cx)
                                })),
                        )
                    })
                    .when(
                        self.session_path.is_some()
                            && file.is_some_and(|file| {
                                !file.conflicted()
                                    && (tab.selection != Some(Selection::Working)
                                        || if tab.staged {
                                            file.staged
                                        } else {
                                            file.unstaged
                                        })
                            }),
                        |s| {
                            s.child(
                                self.ai_button(
                                    "ai-explain-file",
                                    tr!("AI Explain", "AIで解説"),
                                    !tab.busy && !tab.loading && !tab.patch.loading,
                                    Scope::File,
                                    cx,
                                )
                                .px(px(5.)),
                            )
                        },
                    ),
            );
        if mode == DiffMode::Markdown {
            return panel
                .child(self.markdown_preview(tab, cx))
                .into_any_element();
        }
        if mode == DiffMode::Image {
            let content = match &tab.patch.preview.image {
                Some(Ok(preview)) => {
                    let (width, height) = preview.dimensions;
                    let label = if preview.deleted {
                        tr!("Image Before Deletion", "削除前の画像")
                    } else {
                        tr!("Image", "画像")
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
                        _ if tab.patch.loading => tr!("Loading image…", "画像を読み込み中…"),
                        _ => tr!(
                            "There are no changes to show in this view",
                            "この表示対象に差分はありません"
                        ),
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
                                .child(tr!("Before", "変更前")),
                        )
                        .child(
                            div()
                                .w(relative(0.5))
                                .pl(px(16.))
                                .border_l_1()
                                .border_color(rgb(LINE))
                                .text_color(rgb(SECOND))
                                .child(tr!("After", "変更後")),
                        )
                    })
                    .when(!split, |s| {
                        s.child(
                            muted(if mode == DiffMode::Hunk {
                                tr!("Changes with 5 lines of context", "変更箇所と前後5行")
                            } else {
                                tr!(
                                    "Full file · Deletions and additions in one column",
                                    "ファイル全体 · 削除 / 追加を一列で表示"
                                )
                            })
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .pl(px(16.)),
                        )
                    }),
            )
            .when(tab.patch.preview.shortened_lines, |s| {
                s.child(
                    muted(tr!(
                        "Long lines are shown up to the first 8 KiB",
                        "長い行は先頭の 8 KiB まで表示しています"
                    ))
                    .debug_selector(|| "diff-shortened-lines".to_owned())
                    .flex_none()
                    .px(px(16.))
                    .py(px(4.)),
                )
            })
            .when(tab.patch.preview.lines.is_empty(), |s| {
                let limit = tab.patch.preview.limit;
                let message = if let Some(limit) = limit {
                    limit.to_string()
                } else if tab.patch.loading {
                    tr!("Loading diff…", "差分を読み込み中…").into()
                } else {
                    tr!(
                        "There are no changes to show in this view",
                        "この表示対象に差分はありません"
                    )
                    .into()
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
                                s.child(muted(tr!(
                                    "Switch to Hunk view to try viewing the changes",
                                    "ハンク表示に切り替えると変更箇所を確認できる場合があります"
                                )))
                            },
                        ),
                )
            })
            .when(!tab.patch.preview.lines.is_empty() && split, |s| {
                let content = list(
                    tab.split_scroll.clone(),
                    cx.processor(move |this, index, _, cx| {
                        let tab = this.current().unwrap();
                        let number_width = number_width(&tab.patch.preview);
                        let (element, line_index) = match tab.patch.preview.split_rows[index] {
                            SplitRow::Meta(i) => {
                                (this.diff_hunk_header(tab, i, compact, cx), Some(i))
                            }
                            SplitRow::Pair(left, right) => (
                                div()
                                    .flex()
                                    .w_full()
                                    .debug_selector(|| format!("split-diff-row-{index}"))
                                    .child(this.diff_hunk_row(
                                        tab,
                                        this.split_cell(tab, left, true, number_width, cx),
                                        left.map(|line| DiffTextCell {
                                            line,
                                            side: Some(true),
                                        }),
                                        cx,
                                    ))
                                    .child(this.diff_hunk_row(
                                        tab,
                                        this.split_cell(tab, right, false, number_width, cx),
                                        right.map(|line| DiffTextCell {
                                            line,
                                            side: Some(false),
                                        }),
                                        cx,
                                    )),
                                None,
                            ),
                        };
                        this.diff_hunk_row(
                            tab,
                            element,
                            line_index.map(|line| DiffTextCell { line, side: None }),
                            cx,
                        )
                        .into_any_element()
                    }),
                )
                .flex_1()
                .min_w_0()
                .min_h_0()
                .h_full();
                s.child(
                    row()
                        .items_start()
                        .flex_1()
                        .min_h_0()
                        .child(content)
                        .child(self.diff_scrollbar(tab, mode, cx)),
                )
            })
            .when(!tab.patch.preview.lines.is_empty() && !split, |s| {
                let content = uniform_list(
                    "diff-lines",
                    tab.patch.preview.lines.len(),
                    cx.processor(move |this, range: std::ops::Range<usize>, window, cx| {
                        let tab = this.current().unwrap();
                        let preview = &tab.patch.preview;
                        let number_width = number_width(preview);
                        let viewport_width =
                            tab.diff_scroll.0.borrow().base_handle.bounds().size.width;
                        range
                            .map(|i| {
                                let section = preview
                                    .sections
                                    .partition_point(|section| section.start <= i)
                                    - 1;
                                let offset =
                                    tab.patch
                                        .hunk_scroll
                                        .get(&section)
                                        .map_or(px(0.), |scroll| {
                                            scroll.offset.min(scroll.max_offset(
                                                viewport_width,
                                                window.rem_size(),
                                                number_width,
                                            ))
                                        });
                                let line = &preview.lines[i];
                                let element = if line.kind == '@' {
                                    this.diff_hunk_header(tab, i, compact, cx)
                                } else {
                                    this.unified_code_row(tab, i, offset, number_width, cx)
                                };
                                this.diff_hunk_row(
                                    tab,
                                    element,
                                    Some(DiffTextCell {
                                        line: i,
                                        side: None,
                                    }),
                                    cx,
                                )
                                .on_scroll_wheel(cx.listener(move |this, event, window, cx| {
                                    this.scroll_diff_hunk(section, i, event, window, cx);
                                }))
                                .into_any_element()
                            })
                            .collect::<Vec<_>>()
                    }),
                )
                .flex_1()
                .min_h_0()
                .track_scroll(tab.diff_scroll.clone());
                if mode == DiffMode::Inline {
                    s.child(
                        row()
                            .items_start()
                            .flex_1()
                            .min_h_0()
                            .child(content.min_w_0().h_full())
                            .child(self.diff_scrollbar(tab, mode, cx)),
                    )
                } else {
                    s.child(content)
                }
            })
            .into_any_element()
    }

    fn scroll_diff_hunk(
        &mut self,
        section: usize,
        line_index: usize,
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
        let scroll = tab
            .patch
            .hunk_scroll
            .entry(section)
            .or_insert_with(|| HunkScroll {
                width_in_rems: code_width_in_rems(&preview.lines[line], window),
                offset: px(0.),
                last_measured_line: line,
            });
        let hovered = &preview.lines[line_index];
        if hovered.kind != '@' && line_index != scroll.last_measured_line {
            // Fallback fonts can make a line wider than the estimated widest line.
            scroll.width_in_rems = scroll
                .width_in_rems
                .max(code_width_in_rems(hovered, window));
            scroll.last_measured_line = line_index;
        }
        let viewport_width = tab.diff_scroll.0.borrow().base_handle.bounds().size.width;
        let max_offset = scroll.max_offset(viewport_width, rem_size, number_width(preview));
        let offset = scroll.offset.min(max_offset);
        let next_offset = (offset - dx).clamp(px(0.), max_offset);
        if next_offset != scroll.offset {
            scroll.offset = next_offset;
            cx.notify();
        }
        cx.stop_propagation();
    }

    fn diff_hunk_row(
        &self,
        tab: &Tab,
        element: Div,
        cell: Option<DiffTextCell>,
        cx: &mut Context<Self>,
    ) -> Div {
        let Some(cell) = cell else {
            return element;
        };
        let preview = &tab.patch.preview;
        if preview.staging.is_none() {
            return element;
        }
        let position = preview.hunk_position(cell.line);
        let mut target = DiffHunkTarget::new(tab, position.map(|(index, _)| index));
        target.line_offset = position
            .filter(|_| preview.can_stage_line(cell.line))
            .map(|(_, offset)| offset);
        element.on_mouse_down(
            MouseButton::Right,
            cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                if let Some(tab) = this.active_diff_hunk(target) {
                    let preview = &tab.patch.preview;
                    let selected = tab.patch.text_selection.filter(|selection| {
                        let line = &preview.lines[cell.line];
                        line.kind != '@' && selection.covers_cell(cell, diff_text_len(&line.text))
                    });
                    let mut target = target;
                    target.range = selected.filter(|selection| {
                        selection.anchor.line != selection.end.line
                            && !selection.changes(preview).is_empty()
                    });
                    if target.index.is_none() && target.range.is_none() {
                        return;
                    }
                    cx.stop_propagation();
                    if let Some(tab) = this.tabs.iter_mut().find(|tab| tab.id == target.tab_id)
                        && selected.is_none()
                    {
                        tab.patch.clear_text_selection();
                    }
                    this.branch_menu = false;
                    this.git_action_menu = Some(GitActionMenu {
                        tab_id: target.tab_id,
                        position: event.position,
                        title: String::new(),
                        oid: String::new(),
                        branch: None,
                        delete_branches: Vec::new(),
                        local_folder: None,
                        confirmation: None,
                        merge_check: None,
                        worktree: None,
                        diff_hunk: Some(target),
                    });
                    window.focus(&this.focus);
                    cx.notify();
                }
            }),
        )
    }

    fn active_diff_hunk(&self, target: DiffHunkTarget) -> Option<&Tab> {
        self.current().filter(|tab| {
            tab.id == target.tab_id
                && tab.selection == Some(Selection::Working)
                && tab.show_diff
                && !tab.busy
                && !tab.loading
                && !tab.patch.loading
                && tab.patch.generation == target.generation
                && tab
                    .patch
                    .preview
                    .staging
                    .as_ref()
                    .is_some_and(|patch| target.index.is_none_or(|index| index < patch.hunks.len()))
        })
    }

    fn apply_diff_hunk(
        &mut self,
        target: DiffHunkTarget,
        action: DiffAction,
        cx: &mut Context<Self>,
    ) {
        let Some(tab) = self.active_diff_hunk(target) else {
            return;
        };
        let Some(file) = tab
            .detail
            .as_ref()
            .and_then(|detail| detail.files.get(tab.file))
        else {
            return;
        };
        let Some(patch) = tab.patch.preview.staging.as_ref() else {
            return;
        };
        let op = match (action, target.index) {
            (DiffAction::Discard, Some(index)) if can_discard_hunk(tab) => Operation::DiscardHunk {
                file: file.clone(),
                expected: patch.patch.clone(),
                index,
            },
            (DiffAction::Hunk, Some(index)) => Operation::ApplyHunk {
                file: file.clone(),
                staged: tab.staged,
                expected: patch.patch.clone(),
                index,
            },
            (DiffAction::Line(offset), Some(index)) => Operation::ApplyHunkLine {
                file: file.clone(),
                staged: tab.staged,
                expected: patch.patch.clone(),
                index,
                offset,
            },
            (DiffAction::Range(selection), _) => {
                let lines = selection.changes(&tab.patch.preview);
                if lines.is_empty() {
                    return;
                }
                Operation::ApplyHunkLines {
                    file: file.clone(),
                    staged: tab.staged,
                    expected: patch.patch.clone(),
                    lines,
                }
            }
            _ => return,
        };
        self.operate(target.tab_id, op, cx);
    }

    fn confirm_discard_diff_hunk(
        &mut self,
        target: DiffHunkTarget,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(tab) = self
            .active_diff_hunk(target)
            .filter(|tab| target.index.is_some() && can_discard_hunk(tab))
        else {
            return;
        };
        let Some(file) = tab
            .detail
            .as_ref()
            .and_then(|detail| detail.files.get(tab.file))
        else {
            return;
        };
        let effect = if file.status == "??" {
            tr!(
                "This untracked file will be deleted.",
                "この未追跡ファイルは削除されます。"
            )
        } else {
            tr!(
                "This discards the unstaged changes in this hunk and keeps any staged changes.",
                "このハンクの未ステージの変更が失われます。ステージ済みの内容は保持されます。"
            )
        };
        let detail = format!("{}\n\n{effect}", file.path);
        self.git_action_menu = None;
        let response = window.prompt(
            PromptLevel::Warning,
            tr!(
                "Discard changes in this hunk?",
                "このハンクの変更を取り消しますか？"
            ),
            Some(&detail),
            &[
                PromptButton::cancel(tr!("Cancel", "キャンセル")),
                PromptButton::new(discard_hunk_label()),
            ],
            cx,
        );
        cx.notify();
        cx.spawn(async move |weak, cx| {
            if response.await == Ok(1) {
                let _ = weak.update(cx, |this, cx| {
                    if this.active_diff_hunk(target).is_some() {
                        this.apply_diff_hunk(target, DiffAction::Discard, cx);
                    } else {
                        this.notice = Some(Notice::new(
                            tr!(
                                "The diff changed. Select the hunk again.",
                                "差分が変更されました。ハンクを選び直してください"
                            )
                            .into(),
                            true,
                            cx,
                        ));
                        cx.notify();
                    }
                });
            }
        })
        .detach();
    }

    pub(super) fn diff_hunk_actions(
        &self,
        target: DiffHunkTarget,
        position: Point<Pixels>,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let Some(tab) = self.active_diff_hunk(target) else {
            return div().into_any_element();
        };
        let viewport = window.viewport_size();
        let margin = px(8.);
        let width = window.rem_size() * (236. / 16.);
        let discard = target.index.is_some() && can_discard_hunk(tab);
        let item_count = [
            target.range.is_some(),
            target.line_offset.is_some(),
            target.index.is_some(),
            discard,
        ]
        .into_iter()
        .filter(|present| *present)
        .count();
        let items_height = 32. * item_count as f32 - 4.;
        let height = window.rem_size() * (items_height / 16.) + px(14.);
        let x = position
            .x
            .clamp(margin, (viewport.width - width - margin).max(margin));
        let y = position
            .y
            .clamp(margin, (viewport.height - height - margin).max(margin));
        div()
            .id("diff-hunk-menu-overlay")
            .absolute()
            .inset_0()
            .occlude()
            .on_click(cx.listener(|this, _, _, cx| {
                this.git_action_menu = None;
                cx.notify();
            }))
            .on_scroll_wheel(|_, _, cx| cx.stop_propagation())
            .child(
                column()
                    .id("diff-hunk-menu")
                    .absolute()
                    .left(x)
                    .top(y)
                    .w(width)
                    .p(px(6.))
                    .gap(rems(4. / 16.))
                    .bg(rgb(CONTROL))
                    .border_1()
                    .border_color(rgb(LINE))
                    .rounded(px(8.))
                    .shadow_lg()
                    .occlude()
                    .on_click(|_, _, cx| cx.stop_propagation())
                    .when_some(target.range, |s, selection| {
                        s.child(
                            button(
                                "menu-stage-diff-range",
                                if tab.staged {
                                    tr!("Unstage Selected Lines", "選択範囲のステージを解除")
                                } else {
                                    tr!("Stage Selected Lines", "選択範囲をステージ")
                                },
                                stage_hunk_icon(tab.staged),
                            )
                            .on_click(cx.listener(
                                move |this, _, window, cx| {
                                    cx.stop_propagation();
                                    window.focus(&this.focus);
                                    this.apply_diff_hunk(target, DiffAction::Range(selection), cx);
                                },
                            )),
                        )
                    })
                    .when_some(target.line_offset, |s, offset| {
                        s.child(
                            button(
                                "menu-stage-diff-line",
                                stage_line_label(tab.staged),
                                stage_hunk_icon(tab.staged),
                            )
                            .on_click(cx.listener(
                                move |this, _, window, cx| {
                                    cx.stop_propagation();
                                    window.focus(&this.focus);
                                    this.apply_diff_hunk(target, DiffAction::Line(offset), cx);
                                },
                            )),
                        )
                    })
                    .when(target.index.is_some(), |s| {
                        s.child(
                            button(
                                "menu-stage-diff-hunk",
                                stage_hunk_label(tab.staged),
                                stage_hunk_icon(tab.staged),
                            )
                            .on_click(cx.listener(
                                move |this, _, window, cx| {
                                    cx.stop_propagation();
                                    window.focus(&this.focus);
                                    this.apply_diff_hunk(target, DiffAction::Hunk, cx);
                                },
                            )),
                        )
                    })
                    .when(discard, |s| {
                        s.child(
                            button("menu-discard-diff-hunk", discard_hunk_label(), "undo")
                                .text_color(rgb(0xff9292))
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    cx.stop_propagation();
                                    window.focus(&this.focus);
                                    this.confirm_discard_diff_hunk(target, window, cx);
                                })),
                        )
                    }),
            )
            .into_any_element()
    }

    fn diff_hunk_header(
        &self,
        tab: &Tab,
        line_index: usize,
        compact: bool,
        cx: &mut Context<Self>,
    ) -> Div {
        let line = &tab.patch.preview.lines[line_index];
        let hunk = tab
            .patch
            .preview
            .hunk_actions
            .get(line_index)
            .copied()
            .flatten();
        let ai_available = self.session_path.is_some()
            && line.kind == '@'
            && tab
                .detail
                .as_ref()
                .and_then(|detail| detail.files.get(tab.file))
                .is_some_and(|file| !file.conflicted());
        if hunk.is_none() && !ai_available {
            return diff_meta(line);
        }
        let target = DiffHunkTarget::new(tab, hunk);
        let enabled = self.active_diff_hunk(target).is_some();
        row()
            .w_full()
            .h(rems(22. / 16.))
            .px(px(12.))
            .gap(rems(8. / 16.))
            .when(compact, |s| s.px(px(6.)).gap(px(4.)))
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
            .when_some(hunk, |s, hunk| {
                s.child(
                    button(
                        ("apply-diff-hunk", hunk),
                        if tab.busy {
                            tr!("Working…", "処理中…")
                        } else {
                            stage_hunk_label(tab.staged)
                        },
                        stage_hunk_icon(tab.staged),
                    )
                    .flex_none()
                    .h(rems(20. / 16.))
                    .text_size(rems(11. / 16.))
                    .when(compact, |s| s.px(px(4.)).gap(px(4.)))
                    .text_color(rgb(MINT))
                    .border_color(rgb(0x588d70))
                    .bg(rgb(0x263b30))
                    .when(!enabled, |s| s.opacity(0.4).cursor_default().tab_index(-1))
                    .when(enabled, |s| {
                        s.on_click(cx.listener(move |this, _, _, cx| {
                            cx.stop_propagation();
                            this.apply_diff_hunk(target, DiffAction::Hunk, cx);
                        }))
                    }),
                )
                .when(can_discard_hunk(tab), |s| {
                    s.child(
                        button(("discard-diff-hunk", hunk), discard_hunk_label(), "undo")
                            .flex_none()
                            .h(rems(20. / 16.))
                            .text_size(rems(11. / 16.))
                            .when(compact, |s| s.px(px(4.)).gap(px(4.)))
                            .text_color(rgb(0xff9292))
                            .border_color(rgb(0x87595f))
                            .when(!enabled, |s| s.opacity(0.4).cursor_default().tab_index(-1))
                            .when(enabled, |s| {
                                s.on_click(cx.listener(move |this, _, window, cx| {
                                    cx.stop_propagation();
                                    this.confirm_discard_diff_hunk(target, window, cx);
                                }))
                            }),
                    )
                })
            })
            .when(ai_available, |s| {
                s.child(
                    self.ai_button(
                        ("ai-explain-hunk", line_index),
                        if compact {
                            "AI"
                        } else {
                            tr!("AI Explain", "AIで解説")
                        },
                        !tab.busy && !tab.loading && !tab.patch.loading,
                        Scope::Hunk {
                            generation: tab.patch.generation,
                            header: line_index,
                        },
                        cx,
                    )
                    .px(px(5.))
                    .h(rems(20. / 16.))
                    .when(compact, |s| {
                        s.tooltip(|_, cx| {
                            cx.new(|_| {
                                ToolbarHint(tr!("Explain Hunk with AI", "AIでハンクを解説").into())
                            })
                            .into()
                        })
                    }),
                )
            })
    }
}

#[cfg(test)]
mod tests {
    use super::{DiffLine, PatchState, diff_text_highlights};
    use gpui::rgb;

    #[test]
    fn tab_expansion_and_selection_keep_change_highlights_in_order() {
        let line = DiffLine {
            old: None,
            new: Some(1),
            kind: '+',
            text: "a\t猫\tb".into(),
        };
        let changes = [1..5, 6..7];
        let colors: Vec<_> = diff_text_highlights(&line, &changes, Some(3..12))
            .into_iter()
            .map(|(range, style)| (range, style.background_color.unwrap()))
            .collect();
        assert_eq!(
            colors,
            [
                (1..3, rgb(0x3d7053).into()),
                (3..12, rgb(0x35698d).into()),
                (12..13, rgb(0x3d7053).into()),
            ]
        );
    }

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
