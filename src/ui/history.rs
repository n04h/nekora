use super::{
    BAR, BG, CONTROL, HistoryPageLoad, LINE, MINT, MUTED, Nekora, PANEL, SECOND, TEXT, Tab,
    ToolbarHint, branch_label, column, icon, initials, muted, row,
};
use crate::i18n::{tr, tr_format};
use crate::{
    git::{self, Operation, Repository, Selection},
    graph,
};
use gpui::{prelude::*, *};
use std::{
    collections::HashMap,
    rc::Rc,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

const WORKING_OID: &str = "nekora:working";
fn insert_working_row(repo: &mut Repository) {
    if !repo.changes.is_empty()
        && (repo.head.is_empty() || repo.commits.iter().any(|c| c.oid == repo.head))
    {
        repo.commits.insert(
            0,
            git::Commit {
                oid: WORKING_OID.into(),
                parents: if repo.head.is_empty() {
                    vec![]
                } else {
                    vec![repo.head.clone()]
                },
                subject: tr!("// WIP · Working Changes", "// WIP · 作業中の変更").into(),
                ..Default::default()
            },
        );
    }
}

const HISTORY_ROW_HEIGHT: f32 = 32.;
const HISTORY_PREFETCH_ROWS: usize = 20;
const MIN_MESSAGE_WIDTH: f32 = 560.;
// Keep room for three lanes, including the trailing node margin.
const GRAPH_MIN_WIDTH: f32 = graph::LANE_ORIGIN + graph::LANE_SPACING * 2. + 24.;
const GRAPH_LEFT: f32 = 154.;
const LABEL_WIDTH: f32 = 142.;

pub(super) struct HistorySearch {
    tab_id: usize,
    revision: u64,
    query: String,
    pub(super) result: Option<Result<Vec<git::Commit>, String>>,
    scroll: UniformListScrollHandle,
    message_width: f32,
    cancelled: Arc<AtomicBool>,
    _task: Task<()>,
}

impl HistorySearch {
    pub(super) fn commits(&self) -> &[git::Commit] {
        self.result
            .as_ref()
            .and_then(|result| result.as_deref().ok())
            .unwrap_or_default()
    }

    pub(super) fn reset_message_width(&mut self) {
        self.message_width = MIN_MESSAGE_WIDTH;
    }
}

impl Drop for HistorySearch {
    fn drop(&mut self) {
        self.cancelled.store(true, Ordering::Relaxed);
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum GraphRef {
    Branch(usize),
    Tag(usize),
}

impl GraphRef {
    fn name(self, repo: &Repository) -> &str {
        match self {
            Self::Branch(i) => &repo.branches[i].name,
            Self::Tag(i) => &repo.tags[i].name,
        }
    }

    fn is_current(self, repo: &Repository) -> bool {
        let Self::Branch(i) = self else { return false };
        let branch = &repo.branches[i];
        !branch.remote && branch.name == repo.branch && branch.oid == repo.head
    }

    fn priority(self, repo: &Repository) -> u8 {
        match self {
            _ if self.is_current(repo) => 0,
            Self::Branch(i) if repo.branches[i].remote => 1,
            Self::Branch(_) => 2,
            Self::Tag(_) => 3,
        }
    }
}

/// Render-time lookups are tied to the repository snapshot that supplied the rows.
#[derive(Default)]
pub(super) struct HistoryGraph {
    rows: Vec<Rc<graph::Row>>,
    omitted_edges: bool,
    max_lanes: usize,
    refs: HashMap<String, Vec<GraphRef>>,
    worktrees: HashMap<String, Rc<Vec<git::Worktree>>>,
}

impl HistoryGraph {
    fn new(repo: &Repository) -> Self {
        let layout = graph::layout(&repo.commits);
        let omitted_edges = layout.is_none();
        let rows: Vec<_> = match layout {
            Some(rows) => rows.into_iter().map(Rc::new).collect(),
            None => vec![Rc::default(); repo.commits.len()],
        };
        let max_lanes = rows.iter().map(|row| row.width).max().unwrap_or(1);
        let mut refs: HashMap<String, Vec<GraphRef>> = HashMap::new();
        for (index, branch) in repo.branches.iter().enumerate() {
            refs.entry(branch.oid.clone())
                .or_default()
                .push(GraphRef::Branch(index));
        }
        for (index, tag) in repo.tags.iter().enumerate() {
            refs.entry(tag.target.clone())
                .or_default()
                .push(GraphRef::Tag(index));
        }
        let mut worktrees = HashMap::new();
        for tree in repo.worktrees.iter().filter(|tree| !tree.prunable) {
            let trees = worktrees
                .entry(tree.head.clone())
                .or_insert_with(|| Rc::new(Vec::new()));
            Rc::make_mut(trees).push(tree.clone());
        }
        Self {
            rows,
            omitted_edges,
            max_lanes,
            refs,
            worktrees,
        }
    }
}

fn graph_width_for_lanes(lanes: usize) -> f32 {
    // The shared horizontal scrollbar handles graphs wider than the viewport.
    (graph::LANE_ORIGIN + lanes.saturating_sub(1) as f32 * graph::LANE_SPACING + 24.)
        .max(GRAPH_MIN_WIDTH)
}
fn history_message_width(commits: &[git::Commit], width: f32, window: &Window) -> f32 {
    commits.iter().fold(width, |width, commit| {
        let run = TextRun {
            len: commit.subject.len(),
            font: font(".AppleSystemUIFont"),
            color: rgb(TEXT).into(),
            background_color: None,
            underline: None,
            strikethrough: None,
        };
        let line = window.text_system().shape_line(
            commit.subject.clone().into(),
            window.rem_size() * (13. / 16.),
            &[run],
            None,
        );
        width.max(f32::from(line.width) + 32.)
    })
}

/// A horizontal segment and a quarter-circle, tangent to the vertical lane.
/// Incoming branches meet at the node's center; outgoing branches leave there.
fn paint_graph_edge(
    edge: &graph::Edge,
    incoming: bool,
    bounds: Bounds<Pixels>,
    window: &mut Window,
) {
    let from = graph::LANE_ORIGIN + edge.from as f32 * graph::LANE_SPACING;
    let to = graph::LANE_ORIGIN + edge.to as f32 * graph::LANE_SPACING;
    let pos = |x: f32, y: f32| point(bounds.left() + px(x), bounds.top() + px(y));
    let height = f32::from(bounds.size.height);
    let center = height / 2.;
    let (start, end) = if incoming {
        (0., center)
    } else {
        (center, height)
    };
    let mask = window.content_mask().bounds;
    if bounds.top() + px(end) < mask.top()
        || bounds.top() + px(start) > mask.bottom()
        || bounds.left() + px(from.max(to) + 1.) < mask.left()
        || bounds.left() + px(from.min(to) - 1.) > mask.right()
    {
        return;
    }
    // Most edges are straight. Draw these as rectangles instead of allocating
    // and tessellating a stroked path for every lane on every scroll frame.
    if edge.from == edge.to {
        window.paint_quad(fill(
            Bounds::new(pos(from - 1., start), size(px(2.), px(end - start))),
            rgb(graph::color(edge.color)),
        ));
        return;
    }
    let mut path = PathBuilder::stroke(px(2.));
    path.move_to(pos(from, start));
    {
        let direction = (to - from).signum();
        let radius = 8_f32.min(center).min((to - from).abs());
        let tangent = radius * 0.552_284_8;
        if incoming {
            path.line_to(pos(from, center - radius));
            path.cubic_bezier_to(
                pos(from + direction * radius, center),
                pos(from, center - radius + tangent),
                pos(from + direction * (radius - tangent), center),
            );
            path.line_to(pos(to, center));
        } else {
            path.line_to(pos(to - direction * radius, center));
            path.cubic_bezier_to(
                pos(to, center + radius),
                pos(to - direction * (radius - tangent), center),
                pos(to, center + radius - tangent),
            );
            path.line_to(pos(to, height));
        }
    }
    if let Ok(path) = path.build() {
        window.paint_path(path, rgb(graph::color(edge.color)));
    }
}

#[derive(Clone, Copy, PartialEq)]
enum RefLabelStyle {
    Graph,
    List,
}

struct GraphRefList {
    owner: WeakEntity<Nekora>,
    tab_id: usize,
    selection: Selection,
}

impl Render for GraphRefList {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (Selection::Commit(oid) | Selection::Stash(oid)) = &self.selection else {
            return div().into_any_element();
        };
        self.owner
            .update(cx, |app, cx| {
                let Some(tab) = app
                    .current()
                    .filter(|t| t.id == self.tab_id && app.git_action_menu.is_none())
                else {
                    return div().into_any_element();
                };
                let Some(refs) = tab.graph.refs.get(oid) else {
                    return div().into_any_element();
                };
                let list = column()
                    .id("graph-ref-list")
                    .occlude()
                    .text_color(rgb(TEXT))
                    .p(px(5.))
                    .gap(px(1.))
                    .rounded(px(7.))
                    .bg(rgb(BAR))
                    .border_1()
                    .border_color(rgb(LINE))
                    .shadow_md()
                    .min_w(rems(184. / 16.))
                    .max_w(window.viewport_size().width * 0.8)
                    .max_h(window.viewport_size().height * 0.5)
                    .overflow_y_scroll()
                    .children(refs.iter().map(|&reference| {
                        app.graph_ref_label(
                            tab,
                            reference,
                            &self.selection,
                            RefLabelStyle::List,
                            cx,
                        )
                    }));
                // The native tooltip can flip above the pointer. Keep the chip visible
                // and the path into the list hoverable on either side.
                div().py(rems(22. / 16.)).child(list).into_any_element()
            })
            .unwrap_or_else(|_| div().into_any_element())
    }
}

struct WorktreeHint(Rc<Vec<git::Worktree>>);
impl Render for WorktreeHint {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        column()
            .max_w(px(540.))
            .p(px(10.))
            .gap(rems(8. / 16.))
            .bg(rgb(CONTROL))
            .text_color(rgb(TEXT))
            .text_size(rems(12. / 16.))
            .rounded(px(5.))
            .border_1()
            .border_color(rgb(LINE))
            .child(div().font_weight(FontWeight::SEMIBOLD).child(tr_format!(
                "Worktrees · {}",
                "ワークツリー · {}件",
                self.0.len()
            )))
            .children(self.0.iter().take(5).map(|tree| {
                column()
                    .gap(rems(3. / 16.))
                    .child(div().child(format!(
                        "{}{}{}",
                        branch_label(&tree.branch),
                        if tree.main {
                            tr!(" · Main", " · メイン")
                        } else {
                            ""
                        },
                        if tree.locked {
                            tr!(" · Locked", " · ロック中")
                        } else {
                            ""
                        }
                    )))
                    .child(muted(tree.path.display().to_string()))
            }))
            .when(self.0.len() > 5, |s| {
                s.child(muted(tr!(
                    "Click the icon to see the other worktrees",
                    "ほかのワークツリーはアイコンをクリックして確認"
                )))
            })
    }
}

impl Tab {
    pub(super) fn set_repository(&mut self, mut repo: Repository) {
        insert_working_row(&mut repo);
        self.graph = HistoryGraph::new(&repo);
        self.branch_sections = [false, true].map(|remote| {
            crate::branch_tree::section(&repo.branches, remote, &self.expanded_branches)
        });
        self.repo = Some(repo);
        self.history_revision += 1;
        self.older_history_load = HistoryPageLoad::Idle;
        self.message_width = None;
    }

    pub(super) fn older_history_cursor(&self) -> Option<&git::HistoryCursor> {
        if self.loading
            || self.busy
            || self.pending_reveal
            || self.older_history_load != HistoryPageLoad::Idle
        {
            return None;
        }
        self.repo
            .as_ref()?
            .history_cursor
            .as_ref()
            .filter(|cursor| cursor.has_older)
    }

    pub(super) fn append_history(&mut self, page: git::HistoryPage) {
        let Some(repo) = self.repo.as_mut() else {
            return;
        };
        repo.commits.extend(page.commits);
        repo.history_cursor = Some(page.cursor);
        self.graph = HistoryGraph::new(repo);
        self.history_revision += 1;
        self.older_history_load = HistoryPageLoad::Idle;
    }

    fn graph_width(&self) -> f32 {
        self.graph_column_width.unwrap_or(GRAPH_MIN_WIDTH)
    }
    fn message_width(&self) -> f32 {
        self.message_width
            .map_or(MIN_MESSAGE_WIDTH, |(_, width)| width)
    }
    fn reveal_lane(&self, lane: usize) {
        let x =
            px((graph::LANE_ORIGIN + lane as f32 * graph::LANE_SPACING)
                .min(self.graph_width() - 24.));
        let width = self.history_x.bounds().size.width;
        if width <= px(0.) {
            return;
        }
        let mut offset = self.history_x.offset();
        if x + offset.x < px(24.) {
            offset.x = px(24.) - x;
        } else if x + offset.x > width - px(24.) {
            offset.x = width - px(24.) - x;
        }
        // A newly loaded history window may be wider than the previous layout.
        let max = px(self.graph_width() + 3. + self.message_width()) - width;
        offset.x = offset.x.clamp(-max.max(px(0.)), px(0.));
        self.history_x.set_offset(offset);
    }
    pub(super) fn reveal_commit(&mut self, oid: &str) -> bool {
        let Some(index) = self
            .repo
            .as_ref()
            .and_then(|r| r.commits.iter().position(|c| c.oid == oid))
        else {
            return false;
        };
        self.reveal_lane(self.graph.rows[index].lane);
        self.history_scroll
            .scroll_to_item_strict(index, ScrollStrategy::Center);
        self.pending_reveal = false;
        true
    }
    pub(super) fn prepare_history(&mut self, window: &Window) {
        let (measured, width) = self.message_width.unwrap_or((0, MIN_MESSAGE_WIDTH));
        if let Some(repo) = &self.repo
            && measured < repo.commits.len()
        {
            let width = history_message_width(&repo.commits[measured..], width, window);
            self.message_width = Some((repo.commits.len(), width));
        }
    }
}

impl Nekora {
    pub(super) fn prepare_history_search(&mut self, cx: &mut Context<Self>) {
        let Some((tab, repo)) = self
            .current()
            .and_then(|tab| tab.repo.as_ref().map(|repo| (tab, repo)))
            .filter(|_| !self.query.is_empty())
        else {
            self.history_search = None;
            return;
        };
        let query = self.query.to_lowercase();
        let (tab_id, revision) = (tab.id, tab.history_revision);
        if self.history_search.as_ref().is_some_and(|search| {
            search.tab_id == tab_id && search.revision == revision && search.query == query
        }) {
            return;
        }
        let path = repo.path.clone();
        let cursor = repo.history_cursor.clone();
        let stashes = repo.stashes.clone();
        let working = repo
            .commits
            .first()
            .filter(|commit| commit.oid == WORKING_OID && commit.matches_search(&query))
            .cloned();
        if !self.ensure_tab_trusted(tab_id, cx) {
            return;
        }
        let cancelled = Arc::new(AtomicBool::new(false));
        let worker_cancelled = cancelled.clone();
        let worker_query = query.clone();
        let delay = cx.background_executor().timer(Duration::from_millis(150));
        let task = cx.spawn(async move |app, cx| {
            delay.await;
            let (tx, rx) = async_channel::bounded(1);
            let token = worker_cancelled.clone();
            std::thread::spawn(move || {
                let result = match cursor {
                    Some(cursor) => {
                        git::search_history(&path, &cursor, &stashes, &worker_query, &token)
                    }
                    None => Ok(Vec::new()),
                }
                .map(|mut commits| {
                    if let Some(commit) = working {
                        commits.insert(0, commit);
                    }
                    commits
                })
                .map_err(|error| error.to_string());
                let _ = tx.try_send(result);
            });
            let result = rx
                .recv()
                .await
                .unwrap_or_else(|error| Err(error.to_string()));
            let _ = app.update(cx, |app, cx| {
                if let Some(search) = &mut app.history_search
                    && Arc::ptr_eq(&search.cancelled, &worker_cancelled)
                {
                    search.result = Some(result);
                    cx.notify();
                }
            });
        });
        self.history_search = Some(HistorySearch {
            tab_id,
            revision,
            query,
            result: None,
            scroll: UniformListScrollHandle::new(),
            message_width: MIN_MESSAGE_WIDTH,
            cancelled,
            _task: task,
        });
    }

    fn displayed_history_scroll(&self, tab: &Tab) -> UniformListScrollHandle {
        self.history_search.as_ref().map_or_else(
            || tab.history_scroll.clone(),
            |search| search.scroll.clone(),
        )
    }

    fn scroll_graph(
        &mut self,
        event: &ScrollWheelEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let delta = event
            .delta
            .pixel_delta(window.rem_size() * (HISTORY_ROW_HEIGHT / 16.));
        let dx: f32 = if event.modifiers.shift && delta.x == px(0.) {
            delta.y.into()
        } else {
            delta.x.into()
        };
        // Vertical gestures continue to the virtual list; horizontal gestures
        // move the entire history, including branch labels and commit messages.
        if dx == 0. || (!event.modifiers.shift && delta.x.abs() < delta.y.abs()) {
            return;
        }
        if let Some(tab) = self.tabs.iter_mut().find(|t| Some(t.id) == self.active) {
            let mut offset = tab.history_x.offset();
            offset.x = (offset.x + px(dx)).clamp(-tab.history_x.max_offset().width, px(0.));
            tab.history_x.set_offset(offset);
            cx.notify();
        }
        cx.stop_propagation();
    }
    pub(super) fn resize_graph_column(
        &mut self,
        event: &MouseMoveEvent,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some((id, start_x, start_width)) = self.graph_resize else {
            return;
        };
        if event.pressed_button != Some(MouseButton::Left) || self.active != Some(id) {
            self.graph_resize = None;
            return;
        }
        if let Some(tab) = self.tabs.iter_mut().find(|t| t.id == id) {
            let max_width = graph_width_for_lanes(tab.graph.max_lanes)
                .max(f32::from(tab.history_x.bounds().size.width) - 160.);
            tab.graph_column_width = Some(
                (start_width + f32::from(event.position.x) - start_x)
                    .clamp(GRAPH_MIN_WIDTH, max_width),
            );
            cx.notify();
        }
    }
    fn begin_history_scroll(&mut self, position: Point<Pixels>, cx: &mut Context<Self>) {
        let Some(tab) = self.current() else {
            return;
        };
        let handle = self
            .displayed_history_scroll(tab)
            .0
            .borrow()
            .base_handle
            .clone();
        let height = f32::from(handle.bounds().size.height);
        let max = f32::from(handle.max_offset().height);
        if height <= 0. || max <= 0. {
            return;
        }
        let thumb = (height * height / (height + max)).max(32.).min(height);
        let top = (-f32::from(handle.offset().y) / max).clamp(0., 1.) * (height - thumb);
        let y = f32::from(position.y - handle.bounds().top());
        let grab = if (top..=top + thumb).contains(&y) {
            y - top
        } else {
            thumb / 2.
        };
        self.history_scroll_drag = Some((tab.id, grab));
        self.drag_history_scroll(position, cx);
    }

    pub(super) fn drag_history_scroll(&mut self, position: Point<Pixels>, cx: &mut Context<Self>) {
        let Some((id, grab)) = self.history_scroll_drag else {
            return;
        };
        let Some(tab) = self.current().filter(|tab| tab.id == id && !tab.show_diff) else {
            self.history_scroll_drag = None;
            return;
        };
        let scroll = self.displayed_history_scroll(tab);
        let handle = scroll.0.borrow().base_handle.clone();
        let height = f32::from(handle.bounds().size.height);
        let max = f32::from(handle.max_offset().height);
        let thumb = (height * height / (height + max)).max(32.).min(height);
        let travel = height - thumb;
        if travel > 0. && max > 0. {
            let fraction =
                ((f32::from(position.y - handle.bounds().top()) - grab) / travel).clamp(0., 1.);
            // A direct drag supersedes any pending branch-jump scroll.
            scroll.0.borrow_mut().deferred_scroll_to_item = None;
            handle.set_offset(point(handle.offset().x, px(-fraction * max)));
            cx.notify();
        }
    }

    fn seek_history_x(&mut self, position: Point<Pixels>, cx: &mut Context<Self>) {
        if let Some(tab) = self.current() {
            let bounds = tab.history_x.bounds();
            let width = f32::from(bounds.size.width);
            let max = f32::from(tab.history_x.max_offset().width);
            if width <= 0. || max <= 0. {
                return;
            }
            let thumb = (width * width / (width + max)).max(32.).min(width);
            let travel = width - thumb;
            if travel > 0. {
                let fraction =
                    ((f32::from(position.x - bounds.left()) - thumb / 2.) / travel).clamp(0., 1.);
                tab.history_x.set_offset(point(px(-fraction * max), px(0.)));
                cx.notify();
            }
        }
    }
    fn graph_ref_label(
        &self,
        tab: &Tab,
        reference: GraphRef,
        selection: &Selection,
        style: RefLabelStyle,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let repo = tab.repo.as_ref().unwrap();
        let id = tab.id;
        let name = reference.name(repo).to_owned();
        let current = reference.is_current(repo) && matches!(selection, Selection::Commit(_));
        let (key, oid, symbol, kind, branch) = match reference {
            GraphRef::Branch(i) => {
                let branch = &repo.branches[i];
                let (symbol, kind) = if branch.remote {
                    ("cloud", tr!("Remote", "リモート"))
                } else {
                    (
                        if current { "circle-check" } else { "monitor" },
                        tr!("Local", "ローカル"),
                    )
                };
                (
                    ("graph-branch", i),
                    branch.oid.clone(),
                    symbol,
                    kind,
                    Some((name.clone(), branch.remote)),
                )
            }
            GraphRef::Tag(i) => (
                ("graph-tag", i),
                repo.tags[i].target.clone(),
                "tag",
                tr!("Tag", "タグ"),
                None,
            ),
        };
        let action = if repo.cherry_pick_in_progress || repo.rebase_in_progress || current {
            None
        } else {
            branch.as_ref().map(|(name, remote)| {
                if *remote {
                    Operation::UpdateLocalFromRemote(name.clone())
                } else {
                    Operation::Checkout(name.clone())
                }
            })
        };
        let click_selection = selection.clone();
        let menu_selection = selection.clone();
        let in_list = style == RefLabelStyle::List;
        let label = super::identified(row(), key)
            .min_w_0()
            .cursor_pointer()
            .when_else(
                in_list,
                |s| {
                    s.flex_none()
                        .h(rems(29. / 16.))
                        .px(rems(8. / 16.))
                        .gap(rems(8. / 16.))
                        .rounded(px(4.))
                        .when(current, |s| s.bg(rgba((MINT << 8) | 0x12)))
                        .hover(|s| s.bg(rgb(CONTROL)))
                },
                |s| s.flex_grow().h_full().gap(rems(4. / 16.)),
            )
            .child(
                icon(symbol)
                    .size(rems(if in_list { 13. } else { 12. } / 16.))
                    .when(current, |s| s.text_color(rgb(MINT))),
            )
            .child(
                div()
                    .flex_grow()
                    .min_w_0()
                    .truncate()
                    .text_size(rems(if in_list { 12. } else { 11. } / 16.))
                    .when(current, |s| s.font_weight(FontWeight::SEMIBOLD))
                    .child(name.clone()),
            )
            .when(in_list, |s| {
                s.child(
                    div()
                        .flex_none()
                        .text_color(rgb(SECOND))
                        .text_size(rems(10. / 16.))
                        .child(kind),
                )
            });
        label
            .on_click(cx.listener(move |this, event: &ClickEvent, _, cx| {
                cx.stop_propagation();
                if let Some(action) = &action
                    && matches!(event, ClickEvent::Mouse(e) if e.up.button == MouseButton::Left && e.up.click_count == 2) {
                    this.operate(id, action.clone(), cx);
                } else {
                    this.choose(id, click_selection.clone(), cx);
                }
            }))
            .on_mouse_down(MouseButton::Right, cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                cx.stop_propagation();
                this.choose(id, menu_selection.clone(), cx);
                if branch.is_some() {
                    this.open_graph_git_actions(id, name.clone(), oid.clone(), branch.clone(), event.position, cx);
                } else {
                    this.open_git_actions(id, name.clone(), oid.clone(), None, event.position, cx);
                }
            }))
    }

    fn history_row(&self, index: usize, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let tab = self.current().unwrap();
        let repo = tab.repo.as_ref().unwrap();
        let (commit, g) = match &self.history_search {
            Some(search) => (&search.commits()[index], Rc::default()),
            None => (&repo.commits[index], tab.graph.rows[index].clone()),
        };
        let draw_edges = self.history_search.is_none();
        let id = tab.id;
        let oid = commit.oid.clone();
        let is_stash = commit.stash.is_some();
        let working = commit.oid == WORKING_OID;
        let selection = if working {
            Selection::Working
        } else if is_stash {
            Selection::Stash(oid.clone())
        } else {
            Selection::Commit(oid.clone())
        };
        let selected = tab.selection.as_ref() == Some(&selection);
        let color = graph::color(g.color);
        let worktrees = tab.graph.worktrees.get(&oid);
        let refs = tab
            .graph
            .refs
            .get(&oid)
            .map(Vec::as_slice)
            .unwrap_or_default();
        let primary_ref = refs.iter().copied().min_by_key(|r| r.priority(repo));
        // Tags and branches are already represented in the grouped label.
        let decoration = commit.stash.as_deref().or_else(|| {
            let reference = commit
                .refs
                .iter()
                .find(|r| r.as_str() == "HEAD" || r.starts_with("HEAD -> "))
                .or(commit.refs.first())?;
            let reference = reference.strip_prefix("HEAD -> ").unwrap_or(reference);
            (refs.is_empty() || reference == "HEAD").then_some(reference)
        });
        let label = decoration.map(str::to_owned).or_else(|| {
            if !refs.is_empty() {
                return None;
            }
            let tree = worktrees?.first()?;
            Some(tr_format!(
                "Worktree: {}",
                "ワークツリー: {}",
                tree.path.file_name().unwrap_or_default().to_string_lossy()
            ))
        });
        let label_oid = oid.clone();
        let label_title = label.clone().unwrap_or_else(|| commit.subject.clone());
        let click_selection = selection.clone();
        let label_selection = selection.clone();
        let ref_selection = selection.clone();
        let commit_title = commit.subject.clone();
        let graph_width = tab.graph_width();
        let has_label = label.is_some() || !refs.is_empty();
        let is_tag = label
            .as_ref()
            .is_some_and(|label| label.starts_with("tag: "));
        let expanded = refs.len() <= 1 && self.hovered_graph_ref == Some((id, index));
        let label_max_width = (f32::from(tab.history_x.bounds().size.width) - 24.).max(LABEL_WIDTH);
        let lane = g.lane;
        let node_x = graph::LANE_ORIGIN + lane as f32 * graph::LANE_SPACING;
        let merge = !is_stash && commit.parents.len() > 1;
        let scale = f32::from(window.rem_size()) / 16.;
        let row_height = HISTORY_ROW_HEIGHT * scale;
        super::identified(row(), ("commit", index))
            .on_scroll_wheel(cx.listener(Self::scroll_graph))
            .h(px(row_height))
            .w_full()
            .cursor_pointer()
            .bg(rgb(if selected { 0x2b3834 } else { BG }))
            .hover(|s| s.bg(rgb(0x2a2d30)))
            .on_click(
                cx.listener(move |this, _, _, cx| this.choose(id, click_selection.clone(), cx)),
            )
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                    cx.stop_propagation();
                    this.choose(id, selection.clone(), cx);
                    if working {
                        return;
                    }
                    this.open_graph_git_actions(
                        id,
                        commit_title.clone(),
                        oid.clone(),
                        None,
                        event.position,
                        cx,
                    );
                }),
            )
            .child(
                div()
                    .relative()
                    .h_full()
                    .w(px(graph_width))
                    .flex_none()
                    .overflow_hidden()
                    .child(
                        div()
                            .absolute()
                            .left(px(node_x.max(GRAPH_LEFT)))
                            .right_0()
                            .top(px(3.))
                            .bottom(px(3.))
                            .bg(rgba((color << 8) | 0x16)),
                    )
                    .child(
                        canvas(
                            move |_, _, _| (),
                            move |bounds, _, w, _| {
                                if has_label {
                                    w.paint_quad(fill(
                                        Bounds::new(
                                            point(
                                                bounds.left() + px(GRAPH_LEFT),
                                                bounds.top() + px(row_height / 2. - 0.5),
                                            ),
                                            size(px(node_x - GRAPH_LEFT), px(1.)),
                                        ),
                                        rgba((color << 8) | 0x60),
                                    ));
                                }
                                let mask = ContentMask {
                                    bounds: Bounds::new(
                                        point(bounds.left() + px(154.), bounds.top()),
                                        size(bounds.size.width - px(154.), bounds.size.height),
                                    ),
                                };
                                w.with_content_mask(Some(mask), |w| {
                                    if draw_edges {
                                        for edge in &g.incoming {
                                            paint_graph_edge(edge, true, bounds, w);
                                        }
                                        for edge in &g.outgoing {
                                            paint_graph_edge(edge, false, bounds, w);
                                        }
                                    }
                                });
                            },
                        )
                        .size_full(),
                    )
                    .when(has_label, |s| {
                        let label = super::identified(row(), ("graph-ref", index))
                            .absolute()
                            .left(px(12.))
                            .top(px((row_height - 22. * scale) / 2.))
                            .h(rems(22. / 16.))
                            .w(px(LABEL_WIDTH))
                            .px(px(7.))
                            .gap(rems(5. / 16.))
                            .rounded(px(4.))
                            .bg(rgba((color << 8) | 0x35))
                            .when(expanded, |s| {
                                s.w_auto()
                                    .min_w(px(LABEL_WIDTH))
                                    .max_w(px(label_max_width))
                                    .bg(rgb(BG).blend(rgba((color << 8) | 0x70)))
                                    .shadow_sm()
                            })
                            .on_mouse_down(
                                MouseButton::Right,
                                cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                                    cx.stop_propagation();
                                    this.choose(id, label_selection.clone(), cx);
                                    this.open_graph_git_actions(
                                        id,
                                        label_title.clone(),
                                        label_oid.clone(),
                                        None,
                                        event.position,
                                        cx,
                                    );
                                }),
                            )
                            .on_hover(cx.listener(move |this, hovered, _, cx| {
                                let before = this.hovered_graph_ref;
                                if *hovered {
                                    this.hovered_graph_ref = Some((id, index));
                                } else if this.hovered_graph_ref == Some((id, index)) {
                                    this.hovered_graph_ref = None;
                                }
                                if before != this.hovered_graph_ref {
                                    cx.notify();
                                }
                            }))
                            .when_some(label, |s, name| {
                                s.child(div().truncate().text_size(rems(11. / 16.)).child(name))
                            })
                            .when_some(primary_ref, |s, reference| {
                                let hidden_count = refs.len() - 1;
                                let chip = self.graph_ref_label(
                                    tab,
                                    reference,
                                    &ref_selection,
                                    RefLabelStyle::Graph,
                                    cx,
                                );
                                if hidden_count == 0 {
                                    let name: SharedString = reference.name(repo).to_owned().into();
                                    return s.child(chip.tooltip(move |_, cx| {
                                        cx.new(|_| ToolbarHint(name.clone())).into()
                                    }));
                                }
                                let owner = cx.weak_entity();
                                let selection = ref_selection.clone();
                                s.child(
                                    chip.child(
                                        div()
                                            .flex_none()
                                            .px(px(4.))
                                            .rounded(px(4.))
                                            .bg(rgba(0xffffff16))
                                            .text_color(rgb(TEXT))
                                            .text_size(rems(10. / 16.))
                                            .child(format!("+{hidden_count}")),
                                    )
                                    .hoverable_tooltip(
                                        move |_, cx| {
                                            cx.new(|_| GraphRefList {
                                                owner: owner.clone(),
                                                tab_id: id,
                                                selection: selection.clone(),
                                            })
                                            .into()
                                        },
                                    ),
                                )
                            })
                            .when(
                                refs.is_empty() && (worktrees.is_none() || is_stash || is_tag),
                                |s| {
                                    s.child(
                                        icon(if is_stash {
                                            "archive"
                                        } else if is_tag {
                                            "tag"
                                        } else {
                                            "git-branch"
                                        })
                                        .size(px(11.)),
                                    )
                                },
                            )
                            .when_some(worktrees, |s, worktrees| {
                                let hint = worktrees.clone();
                                let click_targets = worktrees.clone();
                                let right_targets = worktrees.clone();
                                let click_oid = commit.oid.clone();
                                let right_oid = commit.oid.clone();
                                s.child(
                                    row()
                                        .id(("graph-worktree", index))
                                        .flex_none()
                                        .gap(px(2.))
                                        .cursor_pointer()
                                        .child(icon("folders").size(rems(12. / 16.)))
                                        .when(worktrees.len() > 1, |s| {
                                            s.child(
                                                div()
                                                    .text_size(rems(9. / 16.))
                                                    .child(worktrees.len().to_string()),
                                            )
                                        })
                                        .tooltip(move |_, cx| {
                                            cx.new(|_| WorktreeHint(hint.clone())).into()
                                        })
                                        .on_click(cx.listener(
                                            move |this, event: &ClickEvent, window, cx| {
                                                cx.stop_propagation();
                                                if click_targets.len() == 1 {
                                                    this.open_worktree_actions(
                                                        id,
                                                        click_targets[0].clone(),
                                                        event.position(),
                                                        cx,
                                                    );
                                                } else {
                                                    this.open_graph_git_actions(
                                                        id,
                                                        tr!("Worktrees", "ワークツリー").into(),
                                                        click_oid.clone(),
                                                        None,
                                                        event.position(),
                                                        cx,
                                                    );
                                                }
                                                window.focus(&this.focus);
                                            },
                                        ))
                                        .on_mouse_down(
                                            MouseButton::Right,
                                            cx.listener(
                                                move |this, event: &MouseDownEvent, window, cx| {
                                                    cx.stop_propagation();
                                                    if right_targets.len() == 1 {
                                                        this.open_worktree_actions(
                                                            id,
                                                            right_targets[0].clone(),
                                                            event.position,
                                                            cx,
                                                        );
                                                    } else {
                                                        this.open_graph_git_actions(
                                                            id,
                                                            tr!("Worktrees", "ワークツリー").into(),
                                                            right_oid.clone(),
                                                            None,
                                                            event.position,
                                                            cx,
                                                        );
                                                    }
                                                    window.focus(&this.focus);
                                                },
                                            ),
                                        ),
                                )
                            });
                        if expanded {
                            s.child(deferred(label).with_priority(1))
                        } else {
                            s.child(label)
                        }
                    })
                    .child(
                        div()
                            .absolute()
                            .left(px(GRAPH_LEFT))
                            .top_0()
                            .w(px(graph_width - GRAPH_LEFT))
                            .h_full()
                            .overflow_hidden()
                            .child(
                                row()
                                    .absolute()
                                    .left(px(node_x - GRAPH_LEFT - if merge { 6. } else { 12. }))
                                    .top(px(row_height / 2. - if merge { 6. } else { 12. }))
                                    .size(px(if merge { 12. } else { 24. }))
                                    .rounded_full()
                                    .when(working, |s| s.border_dashed())
                                    .when(is_stash, |s| s.rounded(px(5.)))
                                    .border_2()
                                    .border_color(rgb(color))
                                    .bg(rgb(if merge { color } else { 0x34383b }))
                                    .justify_center()
                                    .text_size(rems(8. / 16.))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .when(is_stash, |s| {
                                        s.child(
                                            icon("archive").size(px(12.)).text_color(rgb(color)),
                                        )
                                    })
                                    .when(!merge && !is_stash && !working, |s| {
                                        s.child(initials(&commit.author))
                                    }),
                            ),
                    ),
            )
            .child(
                div()
                    .w(px(3.))
                    .h(px(row_height - 6. * scale))
                    .flex_none()
                    .bg(rgb(color)),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .px(px(14.))
                    .text_size(rems(13. / 16.))
                    .whitespace_nowrap()
                    .child(if working {
                        tr_format!(
                            "// WIP    Unstaged {}   ·   Staged {}",
                            "// WIP    未ステージ {}   ·   ステージ済み {}",
                            repo.changes.iter().filter(|f| f.unstaged).count(),
                            repo.changes.iter().filter(|f| f.staged).count()
                        )
                    } else {
                        commit.subject.clone()
                    }),
            )
            .into_any_element()
    }
    pub(super) fn history(&self, tab: &Tab, cx: &mut Context<Self>) -> AnyElement {
        let search = self.history_search.as_ref();
        let count = search.map_or_else(
            || tab.repo.as_ref().map_or(0, |repo| repo.commits.len()),
            |search| search.commits().len(),
        );
        let scroll = self.displayed_history_scroll(tab);
        let scroll_handle = scroll.clone();
        let graph_width = tab.graph_width();
        let tab_id = tab.id;
        let revision = tab.history_revision;
        let searching = search.is_some();
        let can_load_older = !searching && tab.older_history_cursor().is_some();
        let history_count = match search.map(|search| search.result.as_ref()) {
            Some(None | Some(Err(_))) => None,
            None if tab.graph.omitted_edges => Some(tr_format!(
                "{count} · Graph too complex to draw",
                "{count}件 · 履歴が複雑なためグラフを省略"
            )),
            None if tab.older_history_load == HistoryPageLoad::Loading => Some(tr_format!(
                "{count} · Loading older commits…",
                "{count}件 · 古い履歴を読み込み中…"
            )),
            _ => Some(tr_format!("{count}", "{count}件")),
        };
        let (empty_title, empty_detail) = match search.map(|search| search.result.as_ref()) {
            Some(None) => (tr!("Searching history…", "履歴を検索中…"), None),
            Some(Some(Err(error))) => (
                tr!("Could not search history", "履歴を検索できませんでした"),
                Some(error.clone()),
            ),
            Some(Some(Ok(_))) => (
                tr!("No matching commits", "一致するコミットがありません"),
                Some(tr!("Try a different search.", "検索条件を変えてください。").into()),
            ),
            None => (
                tr!("No commits", "コミットがありません"),
                Some(
                    tr!(
                        "Stage your changes to create your first commit.",
                        "変更をステージして、最初のコミットを作成できます。"
                    )
                    .into(),
                ),
            ),
        };
        let message_width = search.map_or(tab.message_width(), |search| {
            search.message_width.max(tab.message_width())
        });
        let content = div()
            .id(("history-horizontal", tab.id))
            .map(|mut element| {
                element.style().restrict_scroll_to_axis = Some(true);
                element
            })
            .flex_1()
            .h_full()
            .min_h_0()
            .min_w_0()
            .overflow_x_scroll()
            .track_scroll(&tab.history_x)
            .child(
                column()
                    .relative()
                    .w(px(graph_width + 3. + message_width))
                    .min_w_full()
                    .h_full()
                    .child(
                        row()
                            .h(rems(30. / 16.))
                            .flex_none()
                            .border_b_1()
                            .border_color(rgb(LINE))
                            .text_size(rems(11. / 16.))
                            .text_color(rgb(MUTED))
                            .child(
                                row()
                                    .w(px(graph_width))
                                    .flex_none()
                                    .px(px(14.))
                                    .gap(rems(6. / 16.))
                                    .child(tr!("Branch / Graph", "ブランチ / グラフ"))
                                    .on_scroll_wheel(cx.listener(Self::scroll_graph)),
                            )
                            .child(div().flex_1().pl(px(17.)).child(tr!("Commit Message", "コミットメッセージ")))
                            .when_some(history_count, |header, count| {
                                header.child(div().pr(px(12.)).child(count))
                            }),
                    )
                    .when(count == 0, |s| {
                        s.child(
                            column()
                                .p(px(24.))
                                .gap(rems(8. / 16.))
                                .child(empty_title)
                                .when_some(empty_detail, |column, detail| {
                                    column.child(muted(detail))
                                }),
                        )
                    })
                    .when(count > 0, |s| {
                        s.child(
                            uniform_list(
                                "history",
                                count,
                                cx.processor(
                                    move |this, range: std::ops::Range<usize>, window, cx| {
                                        if let Some(search) = &mut this.history_search {
                                            let width = history_message_width(
                                                &search.commits()[range.clone()],
                                                search.message_width,
                                                window,
                                            );
                                            if width > search.message_width {
                                                search.message_width = width;
                                                cx.defer_in(window, |_, _, cx| cx.notify());
                                            }
                                        }
                                        // The 0..1 measurement pass cannot reach the end of a page.
                                        if can_load_older
                                            && range.end > 1
                                            && count - range.end <= HISTORY_PREFETCH_ROWS
                                        {
                                            cx.defer_in(window, move |this, _, cx| {
                                                this.request_older_history(tab_id, revision, cx);
                                            });
                                        }
                                        // The list also requests one row for measurement. Initialize
                                        // from its actual visible range, not that measurement pass.
                                        if !searching
                                            && (range.len() > 1 || count == 1)
                                            && let Some(tab) =
                                                this.tabs.iter().find(|t| t.id == tab_id)
                                            && tab.graph_column_width.is_none()
                                        {
                                            let lanes = range
                                                .clone()
                                                .map(|i| tab.graph.rows[i].width)
                                                .max()
                                                .unwrap_or(1);
                                            let width = graph_width_for_lanes(lanes);
                                            cx.defer_in(window, move |this, _, cx| {
                                                if let Some(tab) =
                                                    this.tabs.iter_mut().find(|t| t.id == tab_id)
                                                    && tab.graph_column_width.is_none()
                                                {
                                                    tab.graph_column_width = Some(width);
                                                    cx.notify();
                                                }
                                            });
                                        }
                                        range.map(|i| this.history_row(i, window, cx)).collect()
                                    },
                                ),
                            )
                            .flex_1()
                            .min_h_0()
                            .track_scroll(scroll_handle),
                        )
                    })
                    .child(
                        super::identified(div(), ("graph-column-resize", tab.id))
                            .absolute()
                            .left(px(graph_width - 4.))
                            .top_0()
                            .bottom_0()
                            .w(px(8.))
                            .cursor(CursorStyle::ResizeLeftRight)
                            .hover(|s| s.bg(rgba(0xa5e9cd35)))
                            .child(
                                div()
                                    .absolute()
                                    .left(px(4.))
                                    .top(px(6.))
                                    .w(px(1.))
                                    .h(rems(18. / 16.))
                                    .bg(rgb(MUTED)),
                            )
                            .tooltip(|_, cx| {
                                cx.new(|_| {
                                    ToolbarHint(
                                        tr!("Drag to resize the column · Double-click to fit visible rows", "ドラッグで列幅を調整 · ダブルクリックで表示範囲に合わせる")
                                            .into(),
                                    )
                                })
                                .into()
                            })
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                                    cx.stop_propagation();
                                    if event.click_count == 2 {
                                        if let Some(tab) =
                                            this.tabs.iter_mut().find(|t| t.id == tab_id)
                                        {
                                            tab.graph_column_width = None;
                                        }
                                        this.graph_resize = None;
                                    } else {
                                        this.graph_resize = Some((
                                            tab_id,
                                            f32::from(event.position.x),
                                            graph_width,
                                        ));
                                    }
                                    cx.notify();
                                }),
                            ),
                    ),
            )
            .into_any_element();
        let handle = tab.history_x.clone();
        let vertical = scroll.0.borrow().base_handle.clone();
        column()
            .flex_1()
            .min_w_0()
            .h_full()
            .min_h_0()
            .child(
                row().flex_1().min_h_0().items_start().child(content).child(
                    column()
                        .w(px(12.))
                        .flex_none()
                        .h_full()
                        .bg(rgb(PANEL))
                        .child(div().h(rems(30. / 16.)).flex_none())
                        .child(
                            super::identified(div(), ("history-vertical-scrollbar", tab.id))
                                .flex_1()
                                .w_full()
                                .cursor_pointer()
                                .hover(|s| s.bg(rgb(CONTROL)))
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(|this, event: &MouseDownEvent, _, cx| {
                                        this.begin_history_scroll(event.position, cx);
                                        cx.stop_propagation();
                                    }),
                                )
                                .on_scroll_wheel(cx.listener(
                                    |this, event: &ScrollWheelEvent, window, cx| {
                                        if let Some(tab) = this.current() {
                                            let scroll = this.displayed_history_scroll(tab);
                                            let handle = scroll.0.borrow().base_handle.clone();
                                            let delta = event.delta.pixel_delta(
                                                window.rem_size() * (HISTORY_ROW_HEIGHT / 16.),
                                            );
                                            let y = (handle.offset().y + delta.y)
                                                .clamp(-handle.max_offset().height, px(0.));
                                            handle.set_offset(point(handle.offset().x, y));
                                            cx.notify();
                                            cx.stop_propagation();
                                        }
                                    },
                                ))
                                .child(
                                    canvas(
                                        move |_, _, _| (),
                                        move |bounds, _, window, _| {
                                            let height = f32::from(bounds.size.height);
                                            let max = f32::from(vertical.max_offset().height);
                                            if count > 0 && max > 0. && height > 0. {
                                                let thumb = (height * height / (height + max))
                                                    .max(32.)
                                                    .min(height);
                                                let y = (-f32::from(vertical.offset().y) / max)
                                                    .clamp(0., 1.)
                                                    * (height - thumb);
                                                window.paint_quad(fill(
                                                    Bounds::new(
                                                        point(
                                                            bounds.left() + px(3.),
                                                            bounds.top() + px(y),
                                                        ),
                                                        size(px(6.), px(thumb)),
                                                    ),
                                                    rgb(0x89958f),
                                                ));
                                            }
                                        },
                                    )
                                    .size_full(),
                                ),
                        ),
                ),
            )
            .child(
                super::identified(div(), ("history-scrollbar", tab.id))
                    .h(px(12.))
                    .flex_none()
                    .bg(rgb(PANEL))
                    .cursor_pointer()
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, event: &MouseDownEvent, _, cx| {
                            this.seek_history_x(event.position, cx);
                        }),
                    )
                    .on_mouse_move(cx.listener(|this, event: &MouseMoveEvent, _, cx| {
                        if event.pressed_button == Some(MouseButton::Left) {
                            this.seek_history_x(event.position, cx);
                        }
                    }))
                    .child(
                        canvas(
                            move |_, _, _| (),
                            move |bounds, _, window, _| {
                                let width = f32::from(bounds.size.width);
                                let max = f32::from(handle.max_offset().width);
                                if max > 0. && width > 0. {
                                    let thumb = (width * width / (width + max)).max(32.).min(width);
                                    let x = (-f32::from(handle.offset().x) / max).clamp(0., 1.)
                                        * (width - thumb);
                                    window.paint_quad(fill(
                                        Bounds::new(
                                            point(bounds.left() + px(x), bounds.top() + px(3.)),
                                            size(px(thumb), px(6.)),
                                        ),
                                        rgb(0x626b67),
                                    ));
                                }
                            },
                        )
                        .size_full(),
                    ),
            )
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::{GraphRef, HistoryGraph, WORKING_OID, insert_working_row};
    use crate::git;

    #[test]
    fn graph_uses_refs_and_worktrees_from_the_same_snapshot_as_its_rows() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path();
        git::run(path, &["init", "-b", "main"]).unwrap();
        git::run(
            path,
            &[
                "-c",
                "user.name=Test",
                "-c",
                "user.email=test@example.invalid",
                "-c",
                "commit.gpgsign=false",
                "commit",
                "--allow-empty",
                "-m",
                "base",
            ],
        )
        .unwrap();
        git::run(path, &["update-ref", "refs/remotes/origin/main", "HEAD"]).unwrap();
        git::run(path, &["-c", "tag.gpgsign=false", "tag", "v1"]).unwrap();
        git::run(
            path,
            &[
                "-c",
                "user.name=Test",
                "-c",
                "user.email=test@example.invalid",
                "-c",
                "tag.gpgsign=false",
                "tag",
                "-a",
                "v2",
                "-m",
                "release",
            ],
        )
        .unwrap();
        std::fs::write(path.join("working.txt"), "uncommitted").unwrap();
        let mut repo = git::load(path).unwrap();
        repo.worktrees.push(git::Worktree {
            head: repo.head.clone(),
            prunable: true,
            ..Default::default()
        });
        insert_working_row(&mut repo);
        let graph = HistoryGraph::new(&repo);
        assert_eq!(repo.commits[0].oid, WORKING_OID);
        assert_eq!(repo.commits[0].parents, [repo.head.clone()]);
        assert_eq!(graph.rows.len(), repo.commits.len());
        let refs = &graph.refs[&repo.head];
        assert_eq!(
            refs,
            &[
                GraphRef::Branch(0),
                GraphRef::Branch(1),
                GraphRef::Tag(0),
                GraphRef::Tag(1)
            ]
        );
        assert_eq!(
            refs.iter().map(|r| r.name(&repo)).collect::<Vec<_>>(),
            ["main", "origin/main", "v1", "v2"]
        );
        assert_eq!(
            refs.iter().min_by_key(|r| r.priority(&repo)),
            Some(&GraphRef::Branch(0))
        );
        assert_eq!(graph.worktrees[&repo.head].len(), 1);
        assert!(!graph.worktrees.contains_key(WORKING_OID));
    }
}
