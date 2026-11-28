use super::{
    BAR, BG, CONTROL, LINE, MINT, MUTED, Nekora, PANEL, SECOND, TEXT, Tab, ToolbarHint, column,
    icon, initials, muted, row,
};
use crate::{
    git::{self, Operation, Repository, Selection},
    graph,
};
use gpui::{prelude::*, *};
use std::collections::HashMap;
use std::rc::Rc;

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
                subject: "// WIP · 作業中の変更".into(),
                ..Default::default()
            },
        );
    }
}

const HISTORY_ROW_HEIGHT: f32 = 32.;
// Keep room for three lanes, including the trailing node margin.
const GRAPH_MIN_WIDTH: f32 = graph::LANE_ORIGIN + graph::LANE_SPACING * 2. + 24.;
const GRAPH_LEFT: f32 = 154.;
const LABEL_WIDTH: f32 = 142.;
/// Render-time lookups are tied to the repository snapshot that supplied the rows.
#[derive(Default)]
pub(super) struct HistoryGraph {
    rows: Vec<Rc<graph::Row>>,
    max_lanes: usize,
    branches: HashMap<String, Vec<usize>>,
    worktrees: HashMap<String, Rc<Vec<git::Worktree>>>,
}

impl HistoryGraph {
    fn new(repo: &Repository) -> Self {
        let rows: Vec<_> = graph::layout(&repo.commits)
            .into_iter()
            .map(Rc::new)
            .collect();
        let max_lanes = rows.iter().map(|row| row.width).max().unwrap_or(1);
        let mut branches: HashMap<String, Vec<usize>> = HashMap::new();
        for (index, branch) in repo.branches.iter().enumerate() {
            branches.entry(branch.oid.clone()).or_default().push(index);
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
            max_lanes,
            branches,
            worktrees,
        }
    }
}

fn initial_graph_width(lanes: usize, viewport: f32) -> f32 {
    let needed = graph::LANE_ORIGIN + lanes.saturating_sub(1) as f32 * graph::LANE_SPACING + 24.;
    // Reserve at least 45% of the initial viewport for commit messages.
    needed.clamp(GRAPH_MIN_WIDTH, (viewport * 0.55).max(GRAPH_MIN_WIDTH))
}
fn history_message_width(commits: &[git::Commit], window: &Window) -> f32 {
    commits.iter().fold(560., |width, commit| {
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
enum BranchLabelStyle {
    Graph,
    List,
}

struct BranchList {
    owner: WeakEntity<Nekora>,
    tab_id: usize,
    selection: Selection,
}

impl Render for BranchList {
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
                let Some(branches) = tab.graph.branches.get(oid) else {
                    return div().into_any_element();
                };
                let list = column()
                    .id("graph-branch-list")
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
                    .children(branches.iter().map(|&index| {
                        app.graph_branch_label(
                            tab,
                            index,
                            &self.selection,
                            BranchLabelStyle::List,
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
            .child(
                div()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(format!("Worktree · {}件", self.0.len())),
            )
            .children(self.0.iter().take(5).map(|tree| {
                column()
                    .gap(rems(3. / 16.))
                    .child(div().child(format!(
                        "{}{}{}",
                        tree.branch,
                        if tree.main { " · メイン" } else { "" },
                        if tree.locked { " · ロック中" } else { "" }
                    )))
                    .child(muted(tree.path.display().to_string()))
            }))
            .when(self.0.len() > 5, |s| {
                s.child(muted("ほかのWorktreeはアイコンをクリックして確認"))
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
        self.history_query = None;
        self.message_width = None;
    }

    fn graph_width(&self) -> f32 {
        self.graph_column_width.unwrap_or(GRAPH_MIN_WIDTH)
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
        let max = px(self.graph_width() + 3. + self.message_width.unwrap_or(560.)) - width;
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
    pub(super) fn prepare_history(&mut self, query: String, window: &Window) {
        if self.history_query.as_ref() != Some(&query)
            && let Some(repo) = &self.repo
        {
            self.history_indices = Rc::new(
                repo.commits
                    .iter()
                    .enumerate()
                    .filter(|(_, commit)| {
                        query.is_empty()
                            || commit.subject.to_lowercase().contains(&query)
                            || commit.author.to_lowercase().contains(&query)
                            || commit.oid.starts_with(&query)
                            || commit
                                .stash
                                .as_ref()
                                .is_some_and(|stash| stash.to_lowercase().contains(&query))
                    })
                    .map(|(index, _)| index)
                    .collect(),
            );
            self.history_query = Some(query);
        }
        if self.message_width.is_none()
            && let Some(repo) = &self.repo
        {
            self.message_width = Some(history_message_width(&repo.commits, window));
        }
    }
}

impl Nekora {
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
            let full_width = graph::LANE_ORIGIN
                + tab.graph.max_lanes.saturating_sub(1) as f32 * graph::LANE_SPACING
                + 24.;
            let max_width = full_width
                .max(f32::from(tab.history_x.bounds().size.width) - 160.)
                .max(GRAPH_MIN_WIDTH);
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
        let handle = tab.history_scroll.0.borrow().base_handle.clone();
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
        let handle = tab.history_scroll.0.borrow().base_handle.clone();
        let height = f32::from(handle.bounds().size.height);
        let max = f32::from(handle.max_offset().height);
        let thumb = (height * height / (height + max)).max(32.).min(height);
        let travel = height - thumb;
        if travel > 0. && max > 0. {
            let fraction =
                ((f32::from(position.y - handle.bounds().top()) - grab) / travel).clamp(0., 1.);
            // A direct drag supersedes any pending branch-jump scroll.
            tab.history_scroll.0.borrow_mut().deferred_scroll_to_item = None;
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
    fn graph_branch_label(
        &self,
        tab: &Tab,
        index: usize,
        selection: &Selection,
        style: BranchLabelStyle,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let repo = tab.repo.as_ref().unwrap();
        let branch = &repo.branches[index];
        let id = tab.id;
        let name = branch.name.clone();
        let oid = branch.oid.clone();
        let remote = branch.remote;
        let current = !remote
            && name == repo.branch
            && oid == repo.head
            && matches!(selection, Selection::Commit(_));
        let action = match (repo.cherry_pick_in_progress, remote, current) {
            (true, _, _) | (_, false, true) => None,
            (_, true, _) => Some(Operation::UpdateLocalFromRemote(name.clone())),
            _ => Some(Operation::Checkout(name.clone())),
        };
        let click_selection = selection.clone();
        let menu_selection = selection.clone();
        let in_list = style == BranchLabelStyle::List;
        let symbol = if current {
            "circle-check"
        } else if remote {
            "cloud"
        } else {
            "monitor"
        };
        let label = row()
            .id(("graph-branch", index))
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
                        .child(if remote {
                            "リモート"
                        } else {
                            "ローカル"
                        }),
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
                this.open_graph_git_actions(id, name.clone(), oid.clone(), Some((name.clone(), remote)), event.position, cx);
            }))
    }

    fn history_row(&self, index: usize, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let tab = self.current().unwrap();
        let repo = tab.repo.as_ref().unwrap();
        let commit = &repo.commits[index];
        let g = tab.graph.rows[index].clone();
        let draw_edges = self.query.is_empty();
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
        let branch_indices = tab
            .graph
            .branches
            .get(&oid)
            .map(Vec::as_slice)
            .unwrap_or_default();
        // Git decorations can also name a tag, stash or detached HEAD on this row.
        // Branch names themselves come from refs/heads and refs/remotes, independent of HEAD.
        let decoration = commit.stash.as_deref().or_else(|| {
            let reference = commit
                .refs
                .iter()
                .find(|r| r.as_str() == "HEAD" || r.starts_with("HEAD -> "))
                .or(commit.refs.first())?;
            let reference = reference.strip_prefix("HEAD -> ").unwrap_or(reference);
            (branch_indices.is_empty() || reference == "HEAD" || reference.starts_with("tag: "))
                .then_some(reference)
        });
        let label = decoration.map(str::to_owned).or_else(|| {
            if !branch_indices.is_empty() {
                return None;
            }
            let tree = worktrees?.first()?;
            Some(format!(
                "Worktree: {}",
                tree.path.file_name().unwrap_or_default().to_string_lossy()
            ))
        });
        let primary_branch = branch_indices
            .iter()
            .copied()
            .find(|&i| {
                let branch = &repo.branches[i];
                !branch.remote && oid == repo.head && branch.name == repo.branch
            })
            .or_else(|| {
                branch_indices
                    .iter()
                    .copied()
                    .find(|&i| repo.branches[i].remote)
            })
            .or_else(|| branch_indices.first().copied());
        let label_oid = oid.clone();
        let label_title = label.clone().unwrap_or_else(|| commit.subject.clone());
        let click_selection = selection.clone();
        let label_selection = selection.clone();
        let branch_selection = selection.clone();
        let commit_title = commit.subject.clone();
        let graph_width = tab.graph_width();
        let has_label = label.is_some() || !branch_indices.is_empty();
        let is_tag = label
            .as_ref()
            .is_some_and(|label| label.starts_with("tag: "));
        let expanded = branch_indices.len() <= 1 && self.hovered_graph_ref == Some((id, index));
        let label_max_width = (f32::from(tab.history_x.bounds().size.width) - 24.).max(LABEL_WIDTH);
        let lane = g.lane;
        let node_x = graph::LANE_ORIGIN + lane as f32 * graph::LANE_SPACING;
        let merge = !is_stash && commit.parents.len() > 1;
        let scale = f32::from(window.rem_size()) / 16.;
        let row_height = HISTORY_ROW_HEIGHT * scale;
        row()
            .id(("commit", index))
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
                        let label = row()
                            .id(("graph-ref", index))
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
                            .when_some(primary_branch, |s, index| {
                                let hidden_count = branch_indices.len() - 1;
                                let branch = self.graph_branch_label(
                                    tab,
                                    index,
                                    &branch_selection,
                                    BranchLabelStyle::Graph,
                                    cx,
                                );
                                if hidden_count == 0 {
                                    let name: SharedString =
                                        repo.branches[index].name.clone().into();
                                    return s.child(branch.tooltip(move |_, cx| {
                                        cx.new(|_| ToolbarHint(name.clone())).into()
                                    }));
                                }
                                let owner = cx.weak_entity();
                                let selection = branch_selection.clone();
                                s.child(
                                    branch
                                        .child(
                                            div()
                                                .flex_none()
                                                .px(px(4.))
                                                .rounded(px(4.))
                                                .bg(rgba(0xffffff16))
                                                .text_color(rgb(TEXT))
                                                .text_size(rems(10. / 16.))
                                                .child(format!("+{hidden_count}")),
                                        )
                                        .hoverable_tooltip(move |_, cx| {
                                            cx.new(|_| BranchList {
                                                owner: owner.clone(),
                                                tab_id: id,
                                                selection: selection.clone(),
                                            })
                                            .into()
                                        }),
                                )
                            })
                            .when(
                                branch_indices.is_empty()
                                    && (worktrees.is_none() || is_stash || is_tag),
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
                                                        "Worktree".into(),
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
                                                            "Worktree".into(),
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
                        format!(
                            "// WIP    Unstaged {}   ·   Staged {}",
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
        let indices = tab.history_indices.clone();
        let count = indices.len();
        let graph_width = tab.graph_width();
        let tab_id = tab.id;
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
                    .w(px(graph_width + 3. + tab.message_width.unwrap_or(560.)))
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
                                    .child("ブランチ / グラフ")
                                    .on_scroll_wheel(cx.listener(Self::scroll_graph)),
                            )
                            .child(div().flex_1().pl(px(17.)).child("コミットメッセージ"))
                            .child(div().pr(px(12.)).child(format!("{count}件"))),
                    )
                    .when(count == 0, |s| {
                        s.child(
                            column()
                                .p(px(24.))
                                .gap(rems(8. / 16.))
                                .child("コミットがありません")
                                .child(muted(if self.query.is_empty() {
                                    "変更をステージして、最初のコミットを作成できます。"
                                } else {
                                    "検索条件を変えてください。"
                                })),
                        )
                    })
                    .when(count > 0, |s| {
                        s.child(
                            uniform_list(
                                "history",
                                count,
                                cx.processor(
                                    move |this, range: std::ops::Range<usize>, window, cx| {
                                        // The list also requests one row for measurement. Initialize
                                        // from its actual visible range, not that measurement pass.
                                        if (range.len() > 1 || count == 1)
                                            && let Some(tab) =
                                                this.tabs.iter().find(|t| t.id == tab_id)
                                            && tab.graph_column_width.is_none()
                                        {
                                            let lanes = range
                                                .clone()
                                                .filter_map(|i| indices.get(i))
                                                .map(|&i| tab.graph.rows[i].width)
                                                .max()
                                                .unwrap_or(1);
                                            let width = initial_graph_width(
                                                lanes,
                                                f32::from(tab.history_x.bounds().size.width),
                                            );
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
                                        range
                                            .map(|i| this.history_row(indices[i], window, cx))
                                            .collect()
                                    },
                                ),
                            )
                            .flex_1()
                            .min_h_0()
                            .track_scroll(tab.history_scroll.clone()),
                        )
                    })
                    .child(
                        div()
                            .id(("graph-column-resize", tab.id))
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
                                        "ドラッグで列幅を調整 · ダブルクリックで表示範囲に合わせる"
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
        let vertical = tab.history_scroll.0.borrow().base_handle.clone();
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
                            div()
                                .id(("history-vertical-scrollbar", tab.id))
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
                                            let handle =
                                                tab.history_scroll.0.borrow().base_handle.clone();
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
                div()
                    .id(("history-scrollbar", tab.id))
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
    use super::{HistoryGraph, WORKING_OID, insert_working_row};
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
        let branches: Vec<_> = graph.branches[&repo.head]
            .iter()
            .map(|&index| {
                let branch = &repo.branches[index];
                (branch.name.as_str(), branch.remote)
            })
            .collect();
        assert_eq!(branches, [("main", false), ("origin/main", true)]);
        assert_eq!(graph.worktrees[&repo.head].len(), 1);
        assert!(!graph.worktrees.contains_key(WORKING_OID));
    }
}
