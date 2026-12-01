use super::{CONTROL, LINE, Nekora, PANEL, Tab, ToolbarHint, identified};
use crate::diff::Mode;
use crate::i18n::tr;
use gpui::{prelude::*, *};
use std::ops::Range;

const RAIL_WIDTH: f32 = 17.;
const MIN_THUMB_HEIGHT: f32 = 28.;
const DIFF_ROW_HEIGHT: f32 = 22. / 16.;

#[derive(Clone, Copy)]
pub(super) struct Drag {
    tab_id: usize,
    generation: u64,
    mode: Mode,
    grab: f32,
    thumb_height: f32,
    max: f32,
    fraction: f32,
}

#[derive(Clone)]
enum ScrollTarget {
    Inline(UniformListScrollHandle, usize),
    Split(ListState, usize),
}

struct Metrics {
    bounds: Bounds<Pixels>,
    position: f32,
    page: f32,
    max: f32,
}

impl Metrics {
    fn thumb_height(&self) -> f32 {
        let height = f32::from(self.bounds.size.height);
        let total = self.page + self.max;
        if total > 0. {
            (height * self.page / total)
                .max(MIN_THUMB_HEIGHT)
                .min(height)
        } else {
            height
        }
    }

    fn fraction(&self) -> f32 {
        if self.max > 0. {
            (self.position / self.max).clamp(0., 1.)
        } else {
            0.
        }
    }
}

impl ScrollTarget {
    fn for_tab(tab: &Tab, mode: Mode) -> Option<Self> {
        match mode {
            Mode::Inline => Some(Self::Inline(
                tab.diff_scroll.clone(),
                tab.patch.preview.lines.len(),
            )),
            Mode::Split => Some(Self::Split(
                tab.split_scroll.clone(),
                tab.patch.preview.split_rows.len(),
            )),
            _ => None,
        }
    }

    fn count(&self) -> usize {
        match self {
            Self::Inline(_, count) | Self::Split(_, count) => *count,
        }
    }

    fn metrics(&self, row_height: Pixels) -> Metrics {
        match self {
            Self::Inline(scroll, _) => {
                let handle = &scroll.0.borrow().base_handle;
                Metrics {
                    bounds: handle.bounds(),
                    position: -f32::from(handle.offset().y),
                    page: f32::from(handle.bounds().size.height),
                    max: f32::from(handle.max_offset().height),
                }
            }
            Self::Split(scroll, count) => split_metrics(scroll, *count, row_height),
        }
    }

    fn seek(&self, fraction: f32, max: f32, row_height: Pixels) {
        match self {
            Self::Inline(scroll, _) => {
                let mut state = scroll.0.borrow_mut();
                state.deferred_scroll_to_item = None;
                state
                    .base_handle
                    .set_offset(point(state.base_handle.offset().x, px(-fraction * max)));
            }
            Self::Split(scroll, count) => {
                // Jump by logical row so the rail reaches rows that haven't been laid out yet.
                // GPUI aligns the final viewport from the end when the drag reaches the bottom.
                let target = if fraction >= 1. {
                    *count as f32
                } else {
                    fraction * max
                };
                let index = target.floor() as usize;
                let height = scroll
                    .bounds_for_item(index)
                    .map_or(row_height, |bounds| bounds.size.height);
                scroll.scroll_to(ListOffset {
                    item_ix: index,
                    offset_in_item: height * target.fract(),
                });
            }
        }
    }

    fn scroll_by(&self, delta: Pixels) {
        match self {
            Self::Inline(scroll, _) => {
                let state = scroll.0.borrow();
                let handle = &state.base_handle;
                let y = (handle.offset().y + delta).clamp(-handle.max_offset().height, px(0.));
                handle.set_offset(point(handle.offset().x, y));
            }
            Self::Split(scroll, _) => scroll.scroll_by(-delta),
        }
    }
}

fn split_metrics(scroll: &ListState, count: usize, row_height: Pixels) -> Metrics {
    let bounds = scroll.viewport_bounds();
    let top = scroll.logical_scroll_top();
    let first_height = scroll
        .bounds_for_item(top.item_ix)
        .map_or(row_height, |item| item.size.height);
    let start = top.item_ix as f32 + (top.offset_in_item / first_height.max(px(1.))).clamp(0., 1.);
    let mut end = start;
    for index in top.item_ix..count {
        let Some(item) = scroll.bounds_for_item(index) else {
            break;
        };
        let visible = (bounds.bottom() - item.top()) / item.size.height.max(px(1.));
        end = index as f32 + visible.clamp(0., 1.);
        if visible <= 1. {
            break;
        }
    }
    let total = count as f32;
    let page = (end - start).clamp(0., total);
    let max = (total - page).max(0.);
    Metrics {
        bounds,
        position: start.clamp(0., max),
        page,
        max,
    }
}

fn marker_bands(ranges: &[Range<usize>], count: usize, height: f32) -> Vec<Range<f32>> {
    let mut bands: Vec<Range<f32>> = Vec::new();
    if height <= 0. || count == 0 {
        return bands;
    }
    let scale = height / count as f32;
    for range in ranges {
        let start = (range.start as f32 * scale)
            .floor()
            .min((height - 2.).max(0.));
        let end = (range.end as f32 * scale)
            .ceil()
            .max(start + 2.)
            .min(height);
        if let Some(previous) = bands.last_mut().filter(|band| band.end >= start) {
            previous.end = previous.end.max(end);
        } else {
            bands.push(start..end);
        }
    }
    bands
}

impl Nekora {
    pub(super) fn diff_scrollbar(
        &self,
        tab: &Tab,
        mode: Mode,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let Some(target) = ScrollTarget::for_tab(tab, mode) else {
            return div().into_any_element();
        };
        let tab_id = tab.id;
        let generation = tab.patch.generation;
        let marks = if mode == Mode::Split {
            tab.patch.preview.split_marks.clone()
        } else {
            tab.patch.preview.inline_marks.clone()
        };
        let wheel_target = target.clone();
        let drag = self.diff_scroll_drag.filter(|drag| {
            drag.tab_id == tab_id && drag.generation == generation && drag.mode == mode
        });
        identified(div(), "diff-vertical-scrollbar")
            .w(px(RAIL_WIDTH))
            .h_full()
            .flex_none()
            // The inspector's resize handle extends four pixels into the diff panel.
            .mr(px(4.))
            .border_l_1()
            .border_color(rgb(LINE))
            .bg(rgb(PANEL))
            .hover(|s| s.bg(rgb(CONTROL)))
            .cursor_pointer()
            .tooltip(|_, cx| {
                cx.new(|_| {
                    ToolbarHint(
                        tr!(
                            "Red marks deletions and green marks additions",
                            "赤は削除、緑は追加"
                        )
                        .into(),
                    )
                })
                .into()
            })
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                    this.begin_diff_scroll(mode, event.position, window, cx);
                    cx.stop_propagation();
                }),
            )
            .on_scroll_wheel(cx.listener(move |_, event: &ScrollWheelEvent, window, cx| {
                let delta = event.delta.pixel_delta(window.rem_size() * DIFF_ROW_HEIGHT);
                if delta.y != px(0.) {
                    wheel_target.scroll_by(delta.y);
                    cx.notify();
                    cx.stop_propagation();
                }
            }))
            .child(
                canvas(
                    |_, _, _| (),
                    move |bounds, _, window, _| {
                        let height = f32::from(bounds.size.height);
                        let metrics = target.metrics(window.rem_size() * DIFF_ROW_HEIGHT);
                        if metrics.max > 0. && height > 0. {
                            let (thumb, fraction) = drag.map_or_else(
                                || (metrics.thumb_height(), metrics.fraction()),
                                |drag| (drag.thumb_height, drag.fraction),
                            );
                            let thumb = thumb.min(height);
                            window.paint_quad(fill(
                                Bounds::new(
                                    point(
                                        bounds.left() + px(2.),
                                        bounds.top() + px(fraction * (height - thumb)),
                                    ),
                                    size(px(5.), px(thumb)),
                                ),
                                rgb(0x89958f),
                            ));
                        }
                        for (ranges, x, color) in [
                            (&marks.deleted, 8., 0xee9a98),
                            (&marks.added, 12., 0xa8dcb7),
                        ] {
                            for band in marker_bands(ranges, target.count(), height) {
                                window.paint_quad(fill(
                                    Bounds::new(
                                        point(bounds.left() + px(x), bounds.top() + px(band.start)),
                                        size(px(3.), px(band.end - band.start)),
                                    ),
                                    rgb(color),
                                ));
                            }
                        }
                    },
                )
                .size_full(),
            )
            .into_any_element()
    }

    fn begin_diff_scroll(
        &mut self,
        mode: Mode,
        position: Point<Pixels>,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        let Some(tab) = self.current() else { return };
        let Some(target) = ScrollTarget::for_tab(tab, mode) else {
            return;
        };
        let metrics = target.metrics(window.rem_size() * DIFF_ROW_HEIGHT);
        let thumb = metrics.thumb_height();
        let travel = f32::from(metrics.bounds.size.height) - thumb;
        if metrics.max <= 0. || travel <= 0. {
            return;
        }
        let relative_y = f32::from(position.y - metrics.bounds.top());
        let top = metrics.fraction() * travel;
        let on_thumb = position.x < metrics.bounds.right() + px(8.)
            && (top..=top + thumb).contains(&relative_y);
        if !on_thumb {
            // Markers use the full file scale, even when the thumb has a minimum size.
            let height = f32::from(metrics.bounds.size.height);
            let center = relative_y / height * (metrics.page + metrics.max);
            let fraction = ((center - metrics.page / 2.) / metrics.max).clamp(0., 1.);
            target.seek(fraction, metrics.max, window.rem_size() * DIFF_ROW_HEIGHT);
            cx.notify();
            return;
        }
        self.diff_scroll_drag = Some(Drag {
            tab_id: tab.id,
            generation: tab.patch.generation,
            mode,
            grab: relative_y - top,
            thumb_height: thumb,
            max: metrics.max,
            fraction: metrics.fraction(),
        });
    }

    pub(super) fn drag_diff_scroll(
        &mut self,
        position: Point<Pixels>,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        let Some(drag) = self.diff_scroll_drag else {
            return;
        };
        let Some(tab) = self.current().filter(|tab| {
            tab.id == drag.tab_id && tab.show_diff && tab.patch.generation == drag.generation
        }) else {
            self.finish_diff_scroll(cx);
            return;
        };
        let preview = tab
            .detail
            .as_ref()
            .and_then(|detail| detail.files.get(tab.file))
            .and_then(|file| Mode::preview_for(&file.path));
        if tab.diff_mode_for(preview) != drag.mode {
            self.finish_diff_scroll(cx);
            return;
        }
        let Some(target) = ScrollTarget::for_tab(tab, drag.mode) else {
            return;
        };
        let row_height = window.rem_size() * DIFF_ROW_HEIGHT;
        let metrics = target.metrics(row_height);
        let travel = f32::from(metrics.bounds.size.height) - drag.thumb_height;
        if travel > 0. {
            let fraction =
                ((f32::from(position.y - metrics.bounds.top()) - drag.grab) / travel).clamp(0., 1.);
            self.diff_scroll_drag = Some(Drag { fraction, ..drag });
            target.seek(fraction, drag.max, row_height);
            cx.notify();
        }
    }

    pub(super) fn finish_diff_scroll(&mut self, cx: &mut Context<Self>) {
        if self.diff_scroll_drag.take().is_some() {
            cx.notify();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::marker_bands;

    #[test]
    fn marks_remain_visible_and_merge_when_projected_to_the_rail() {
        let bands = marker_bands(&[0..1, 2..4, 30..35, 999..1000], 1000, 100.);
        assert_eq!(bands, vec![0.0..2.0, 3.0..5.0, 98.0..100.0]);
        assert!(marker_bands(std::slice::from_ref(&(0..1)), 0, 100.).is_empty());
    }
}
