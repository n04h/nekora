use crate::{
    branch_tree,
    diff::{self, Mode as DiffMode, SplitRow},
    git::{self, Detail, DiffLine, Operation, Repository, Selection},
    graph,
    input::TextInput,
    state::{PanelWidths, Session},
};
use gpui::prelude::*;
use gpui::*;
use std::{
    collections::HashSet,
    path::PathBuf,
    rc::Rc,
    sync::mpsc::{self, Receiver, Sender},
    time::Duration,
};

const BG: u32 = 0x1d1f21;
const SIDE: u32 = 0x222427;
const BAR: u32 = 0x242629;
const PANEL: u32 = 0x202224;
const LINE: u32 = 0x3a3d40;
const TEXT: u32 = 0xf3f5f4;
const SECOND: u32 = 0xb6bfbb;
const MUTED: u32 = 0x929b97;
const MINT: u32 = 0xa5e9cd;
const SELECT: u32 = 0x354b42;
const CONTROL: u32 = 0x2b2e31;

actions!(
    nekora,
    [
        OpenRepository,
        OpenSettings,
        Refresh,
        ToggleSidebar,
        Search,
        GoHome,
        CloseTab,
        Quit,
        FocusNext,
        FocusPrevious,
        Escape
    ]
);
enum Message {
    Loaded(usize, Result<Repository, String>),
    Detail(usize, u64, Result<Detail, String>),
    History(usize, u64, Result<Vec<git::Commit>, String>),
    Patch(usize, u64, Result<String, String>),
    Operated(
        usize,
        Operation,
        Result<(String, Option<git::CommitEdit>), String>,
    ),
}
struct Tab {
    id: usize,
    path: PathBuf,
    repo: Option<Repository>,
    graph: Vec<Rc<graph::Row>>,
    history_indices: Rc<Vec<usize>>,
    history_query: Option<String>,
    history_x: ScrollHandle,
    graph_column_width: Option<f32>,
    expanded_branches: HashSet<(bool, String)>,
    message_width: Option<f32>,
    pending_reveal: bool,
    selection: Option<Selection>,
    detail: Option<Detail>,
    file: usize,
    staged: bool,
    lines: Vec<DiffLine>,
    widest_line: Option<usize>,
    show_diff: bool,
    diff_mode: DiffMode,
    split_rows: Vec<SplitRow>,
    split_scroll: ListState,
    generation: u64,
    patch_generation: u64,
    loading: bool,
    busy: bool,
    undo: Option<git::CommitEdit>,
    redo: Option<git::CommitEdit>,
    patch_loading: bool,
    history_scroll: UniformListScrollHandle,
    diff_scroll: UniformListScrollHandle,
}
impl Tab {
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
    fn reveal_commit(&mut self, oid: &str) -> bool {
        let Some(index) = self
            .repo
            .as_ref()
            .and_then(|r| r.commits.iter().position(|c| c.oid == oid))
        else {
            return false;
        };
        self.reveal_lane(self.graph[index].lane);
        self.history_scroll
            .scroll_to_item_strict(index, ScrollStrategy::Center);
        self.pending_reveal = false;
        true
    }
}
#[derive(Clone, Copy)]
enum PanelSide {
    Sidebar,
    Inspector,
}

pub struct Nekora {
    tabs: Vec<Tab>,
    active: Option<usize>,
    next_id: usize,
    session: Session,
    session_enabled: bool,
    tx: Sender<Message>,
    rx: Receiver<Message>,
    focus: FocusHandle,
    search: Entity<TextInput>,
    commit_input: Entity<TextInput>,
    query: String,
    sidebar: bool,
    collapsed: HashSet<String>,
    notice: Option<(String, bool)>,
    branch_menu: bool,
    settings_open: bool,
    restore_focus: bool,
    graph_resize: Option<(usize, f32, f32)>,
    panel_resize: Option<(PanelSide, f32, f32)>,
    history_scroll_drag: Option<(usize, f32)>,
    hovered_graph_ref: Option<(usize, usize)>,
}
const HISTORY_ROW_HEIGHT: f32 = 32.;
// Keep room for three lanes, including the trailing node margin.
const GRAPH_MIN_WIDTH: f32 = graph::LANE_ORIGIN + graph::LANE_SPACING * 2. + 24.;
const GRAPH_LEFT: f32 = 154.;
fn graph_lane_count(tab: &Tab) -> usize {
    tab.graph.iter().map(|r| r.width).max().unwrap_or(1)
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

fn icon(name: &str) -> Svg {
    svg()
        .path(format!("icons/{name}.svg"))
        .size(px(16.))
        .text_color(rgb(SECOND))
        .flex_none()
}
fn row() -> Div {
    div().flex().items_center()
}
fn column() -> Div {
    div().flex().flex_col()
}
fn muted(text: impl Into<SharedString>) -> Div {
    div()
        .text_size(rems(12. / 16.))
        .text_color(rgb(MUTED))
        .child(text.into())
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
        .w(px(52.))
        .flex_none()
        .text_right()
        .pr(px(10.))
        .text_color(rgb(MUTED))
        .child(number.map(|n| n.to_string()).unwrap_or_default())
}
fn diff_meta(line: &DiffLine) -> Div {
    let (bg, fg) = diff_colors(line.kind);
    div()
        .w_full()
        .min_h(rems(22. / 16.))
        .px(px(16.))
        .font_family("Menlo")
        .text_size(rems(12. / 16.))
        .line_height(rems(22. / 16.))
        .bg(rgb(bg))
        .text_color(rgb(fg))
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
fn button(id: impl Into<ElementId>, label: &str, name: &str) -> Stateful<Div> {
    row()
        .id(id)
        .tab_index(0)
        .border_1()
        .border_color(gpui::transparent_black())
        .focus(|s| s.border_color(rgb(MINT)))
        .h(rems(28. / 16.))
        .px(px(10.))
        .gap(rems(7. / 16.))
        .rounded(px(5.))
        .cursor_pointer()
        .hover(|s| s.bg(rgb(0x34383a)))
        .active(|s| s.bg(rgb(SELECT)))
        .child(icon(name))
        .when(!label.is_empty(), |s| s.child(label.to_owned()))
}
fn primary(id: impl Into<ElementId>, label: &str) -> Stateful<Div> {
    row()
        .id(id)
        .tab_index(0)
        .border_1()
        .border_color(gpui::transparent_black())
        .focus(|s| s.border_color(rgb(TEXT)))
        .h(rems(32. / 16.))
        .px(px(16.))
        .justify_center()
        .rounded(px(6.))
        .bg(rgb(MINT))
        .text_color(rgb(0x172b23))
        .font_weight(FontWeight::SEMIBOLD)
        .cursor_pointer()
        .hover(|s| s.bg(rgb(0xb9f4dc)))
        .child(label.to_owned())
}
struct ToolbarHint(SharedString);
impl Render for ToolbarHint {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .px(px(10.))
            .py(rems(7. / 16.))
            .bg(rgb(CONTROL))
            .text_color(rgb(TEXT))
            .text_size(rems(12. / 16.))
            .rounded(px(5.))
            .border_1()
            .border_color(rgb(LINE))
            .child(self.0.clone())
    }
}
fn initials(name: &str) -> String {
    let parts: Vec<_> = name.split_whitespace().collect();
    if parts.len() > 1 {
        parts
            .iter()
            .take(2)
            .filter_map(|p| p.chars().next())
            .collect::<String>()
            .to_uppercase()
    } else {
        name.chars().take(2).collect::<String>().to_uppercase()
    }
}
fn relative_time(timestamp: i64) -> String {
    let seconds = (chrono::Utc::now().timestamp() - timestamp).max(0);
    match seconds {
        0..=59 => "たった今".into(),
        60..=3599 => format!("{}分前", seconds / 60),
        3600..=86399 => format!("{}時間前", seconds / 3600),
        _ => format!("{}日前", seconds / 86400),
    }
}
fn shorten_path(path: &std::path::Path) -> String {
    let s = path.to_string_lossy();
    if let Some(home) = dirs::home_dir()
        && let Ok(p) = path.strip_prefix(home)
    {
        return format!("~/{}", p.display());
    }
    s.into()
}

impl Nekora {
    pub fn new(
        paths: Vec<PathBuf>,
        session_enabled: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let (tx, rx) = mpsc::channel();
        let search = cx.new(|cx| TextInput::new("コミットを検索…", cx));
        let commit_input = cx.new(|cx| TextInput::new("コミットメッセージ", cx));
        cx.observe(&search, |this, search, cx| {
            this.query = search.read(cx).content.to_string();
            if !this.query.is_empty() {
                for tab in &mut this.tabs {
                    tab.pending_reveal = false;
                }
            }
            cx.notify();
        })
        .detach();
        let mut app = Self {
            tabs: vec![],
            active: None,
            next_id: 1,
            session: if session_enabled {
                Session::load()
            } else {
                Session::default()
            },
            session_enabled,
            tx,
            rx,
            focus: cx.focus_handle(),
            search,
            commit_input,
            query: String::new(),
            sidebar: true,
            collapsed: HashSet::new(),
            notice: None,
            branch_menu: false,
            settings_open: false,
            restore_focus: false,
            graph_resize: None,
            panel_resize: None,
            history_scroll_drag: None,
            hovered_graph_ref: None,
        };
        window.focus(&app.focus);
        let restore = if paths.is_empty() {
            app.session.tabs.clone()
        } else {
            paths
        };
        for p in restore {
            app.open(p, cx);
        }
        cx.spawn(async move |weak, cx| {
            loop {
                Timer::after(Duration::from_millis(80)).await;
                if weak.update(cx, |this, cx| this.receive(cx)).is_err() {
                    break;
                }
            }
        })
        .detach();
        app
    }
    fn current(&self) -> Option<&Tab> {
        let id = self.active?;
        self.tabs.iter().find(|t| t.id == id)
    }
    fn save(&mut self) {
        if !self.session_enabled {
            return;
        }
        self.session.tabs = self
            .tabs
            .iter()
            .filter(|t| t.repo.is_some())
            .map(|t| t.path.clone())
            .collect();
        if let Err(e) = self.session.save() {
            self.notice = Some((format!("セッションを保存できません: {e}"), true));
        }
    }
    fn open(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        let path = path.canonicalize().unwrap_or(path);
        if let Some(t) = self.tabs.iter().find(|t| t.path == path) {
            self.active = Some(t.id);
            cx.notify();
            return;
        }
        let id = self.next_id;
        self.next_id += 1;
        self.tabs.push(Tab {
            id,
            path,
            repo: None,
            graph: vec![],
            history_indices: Rc::new(Vec::new()),
            history_query: None,
            history_x: ScrollHandle::new(),
            graph_column_width: None,
            expanded_branches: HashSet::new(),
            message_width: None,
            pending_reveal: false,
            selection: None,
            detail: None,
            file: 0,
            staged: false,
            lines: vec![],
            widest_line: None,
            show_diff: false,
            diff_mode: DiffMode::default(),
            split_rows: vec![],
            split_scroll: ListState::new(0, ListAlignment::Top, px(400.)),
            generation: 0,
            patch_generation: 0,
            loading: false,
            busy: false,
            undo: None,
            redo: None,
            patch_loading: false,
            history_scroll: UniformListScrollHandle::new(),
            diff_scroll: UniformListScrollHandle::new(),
        });
        self.active = Some(id);
        self.reload(id, cx);
    }
    fn pick(&mut self, _: &OpenRepository, _: &mut Window, cx: &mut Context<Self>) {
        let paths = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: true,
            prompt: Some("Gitリポジトリを開く".into()),
        });
        cx.spawn(async move |weak, cx| {
            if let Ok(Ok(Some(paths))) = paths.await {
                let _ = weak.update(cx, |this, cx| {
                    for p in paths {
                        this.open(p, cx);
                    }
                });
            }
        })
        .detach();
    }
    fn reload(&mut self, id: usize, cx: &mut Context<Self>) {
        if let Some(tab) = self.tabs.iter_mut().find(|t| t.id == id) {
            if tab.loading {
                return;
            }
            tab.loading = true;
            tab.pending_reveal = false;
            let path = tab.path.clone();
            let tx = self.tx.clone();
            std::thread::spawn(move || {
                let _ = tx.send(Message::Loaded(
                    id,
                    git::load(&path).map_err(|e| e.to_string()),
                ));
            });
            cx.notify();
        }
    }
    fn choose(&mut self, id: usize, selection: Selection, cx: &mut Context<Self>) {
        if self.active == Some(id) && selection != Selection::Working {
            self.restore_focus = true;
        }
        if let Some(tab) = self.tabs.iter_mut().find(|t| t.id == id) {
            tab.pending_reveal = false;
            tab.selection = Some(selection.clone());
            tab.show_diff = false;
            tab.generation += 1;
            tab.patch_generation += 1;
            tab.detail = None;
            tab.lines.clear();
            tab.split_rows.clear();
            tab.file = 0;
            tab.staged = false;
            let (path, generation, tx) = (tab.path.clone(), tab.generation, self.tx.clone());
            std::thread::spawn(move || {
                let _ = tx.send(Message::Detail(
                    id,
                    generation,
                    git::detail(&path, &selection).map_err(|e| e.to_string()),
                ));
            });
            cx.notify();
        }
    }
    fn jump_to_commit(&mut self, id: usize, oid: String, cx: &mut Context<Self>) {
        self.query.clear();
        self.search.update(cx, |input, cx| {
            input.reset();
            cx.notify();
        });
        self.choose(id, Selection::Commit(oid.clone()), cx);
        if let Some(tab) = self.tabs.iter_mut().find(|t| t.id == id) {
            tab.pending_reveal = !tab.reveal_commit(&oid);
        }
    }
    fn choose_file(&mut self, id: usize, index: usize, staged: bool, cx: &mut Context<Self>) {
        if let Some(tab) = self.tabs.iter_mut().find(|t| t.id == id) {
            let Some(file) = tab
                .detail
                .as_ref()
                .and_then(|d| d.files.get(index))
                .cloned()
            else {
                return;
            };
            let Some(selection) = tab.selection.clone() else {
                return;
            };
            tab.file = index;
            tab.show_diff = true;
            tab.staged = staged;
            tab.patch_generation += 1;
            tab.lines.clear();
            tab.split_rows.clear();
            tab.split_scroll.reset(0);
            tab.patch_loading = true;
            tab.diff_scroll = UniformListScrollHandle::new();
            let mode = tab.diff_mode;
            let (path, generation, tx) = (tab.path.clone(), tab.patch_generation, self.tx.clone());
            std::thread::spawn(move || {
                let _ = tx.send(Message::Patch(
                    id,
                    generation,
                    if mode == DiffMode::Hunk {
                        git::patch(&path, &selection, &file, staged)
                    } else {
                        git::patch_with_context(&path, &selection, &file, staged, mode.context())
                    }
                    .map_err(|e| e.to_string()),
                ));
            });
            cx.notify();
        }
    }
    fn back_to_graph(&mut self, cx: &mut Context<Self>) {
        if let Some(tab) = self.tabs.iter_mut().find(|t| Some(t.id) == self.active) {
            tab.show_diff = false;
        }
        self.restore_focus = true;
        cx.notify();
    }
    fn set_diff_mode(&mut self, id: usize, mode: DiffMode, cx: &mut Context<Self>) {
        if let Some(tab) = self.tabs.iter_mut().find(|t| t.id == id) {
            if tab.diff_mode == mode {
                return;
            }
            let reload = tab.diff_mode.context() != mode.context();
            tab.diff_mode = mode;
            let (file, staged) = (tab.file, tab.staged);
            if reload {
                self.choose_file(id, file, staged, cx);
            } else {
                tab.diff_scroll = UniformListScrollHandle::new();
                tab.split_scroll.reset(tab.split_rows.len());
            }
            cx.notify();
        }
    }
    fn operate(&mut self, id: usize, op: Operation, cx: &mut Context<Self>) {
        if let Some(tab) = self.tabs.iter_mut().find(|t| t.id == id) {
            if tab.busy || tab.loading {
                return;
            }
            if matches!(op, Operation::Fetch | Operation::Pull | Operation::Push)
                && tab.repo.as_ref().is_some_and(|r| r.remotes.is_empty())
            {
                self.notice = Some((
                    "リモートが未設定です。Gitでoriginなどのリモートを設定してください。".into(),
                    true,
                ));
                cx.notify();
                return;
            }
            tab.busy = true;
            self.notice = Some(("Gitを実行中…".into(), false));
            let (path, tx) = (tab.path.clone(), self.tx.clone());
            std::thread::spawn(move || {
                let result = git::operate_recorded(&path, &op).map_err(|e| e.to_string());
                let _ = tx.send(Message::Operated(id, op, result));
            });
            cx.notify();
        }
    }
    fn receive(&mut self, cx: &mut Context<Self>) {
        while let Ok(message) = self.rx.try_recv() {
            match message {
                Message::Loaded(id, result) => {
                    if !self.tabs.iter().any(|t| t.id == id) {
                        continue;
                    }
                    match result {
                        Ok(repo) => {
                            if let Some(existing) = self
                                .tabs
                                .iter()
                                .find(|t| t.id != id && t.path == repo.path)
                                .map(|t| t.id)
                            {
                                self.tabs.retain(|t| t.id != id);
                                self.active = Some(existing);
                                self.save();
                                cx.notify();
                                continue;
                            }
                            self.session.remember(
                                &repo.path,
                                &repo.branch,
                                repo.commits
                                    .iter()
                                    .find(|c| c.oid == repo.head)
                                    .map(|c| c.subject.as_str())
                                    .unwrap_or("まだコミットがありません"),
                            );
                            let tab = self.tabs.iter_mut().find(|t| t.id == id).unwrap();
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
                            tab.graph = graph::layout(&repo.commits)
                                .into_iter()
                                .map(Rc::new)
                                .collect();
                            tab.history_query = None;
                            tab.message_width = None;
                            let selected = tab
                                .selection
                                .clone()
                                .or_else(|| {
                                    repo.commits
                                        .iter()
                                        .find(|c| c.oid == repo.head)
                                        .map(|c| Selection::Commit(c.oid.clone()))
                                })
                                .unwrap_or(Selection::Working);
                            tab.repo = Some(repo);
                            self.choose(id, selected, cx);
                            self.save();
                        }
                        Err(e) => {
                            let tab = self.tabs.iter_mut().find(|t| t.id == id).unwrap();
                            tab.loading = false;
                            self.notice =
                                Some((format!("リポジトリを開けませんでした: {e}"), true));
                            if tab.repo.is_none() {
                                self.tabs.retain(|t| t.id != id);
                                if self.active == Some(id) {
                                    self.active = None;
                                }
                            }
                        }
                    }
                }
                Message::Detail(id, g, result) => {
                    if let Some(tab) = self
                        .tabs
                        .iter_mut()
                        .find(|t| t.id == id && t.generation == g)
                    {
                        match result {
                            Ok(detail) => {
                                if matches!(tab.selection, Some(Selection::Commit(_))) {
                                    // Annotated tags resolve to their commit, not the tag object.
                                    let oid = detail.commit.oid.clone();
                                    tab.selection = Some(Selection::Commit(oid.clone()));
                                    if tab.pending_reveal && !tab.reveal_commit(&oid) {
                                        let path = tab.path.clone();
                                        let tx = self.tx.clone();
                                        std::thread::spawn(move || {
                                            let _ = tx.send(Message::History(
                                                id,
                                                g,
                                                git::history_at(&path, &oid)
                                                    .map_err(|e| e.to_string()),
                                            ));
                                        });
                                    }
                                }
                                tab.detail = Some(detail);
                            }
                            Err(e) => {
                                tab.pending_reveal = false;
                                self.notice = Some((e, true));
                            }
                        }
                    }
                }
                Message::History(id, g, result) => {
                    if let Some(tab) = self
                        .tabs
                        .iter_mut()
                        .find(|t| t.id == id && t.generation == g && t.pending_reveal)
                    {
                        tab.pending_reveal = false;
                        match result {
                            Ok(commits) => {
                                tab.graph =
                                    graph::layout(&commits).into_iter().map(Rc::new).collect();
                                tab.history_query = None;
                                tab.message_width = None;
                                if let Some(repo) = tab.repo.as_mut() {
                                    repo.commits = commits;
                                }
                                if let Some(Selection::Commit(oid)) = tab.selection.clone() {
                                    tab.reveal_commit(&oid);
                                }
                                self.notice = Some((
                                    "選択したコミット周辺の履歴を表示しています。⌘Rで最新へ戻ります。".into(),
                                    false,
                                ));
                            }
                            Err(e) => self.notice = Some((e, true)),
                        }
                    }
                }
                Message::Patch(id, g, result) => {
                    if let Some(tab) = self
                        .tabs
                        .iter_mut()
                        .find(|t| t.id == id && t.patch_generation == g)
                    {
                        tab.patch_loading = false;
                        match result {
                            Ok(p) => {
                                tab.lines = git::diff_lines(&p);
                                tab.widest_line = diff::widest_line(&tab.lines);
                                tab.split_rows = diff::split_rows(&tab.lines);
                                tab.split_scroll.reset(tab.split_rows.len());
                            }
                            Err(e) => self.notice = Some((e, true)),
                        }
                    }
                }
                Message::Operated(id, op, result) => {
                    if let Some(tab) = self.tabs.iter_mut().find(|t| t.id == id) {
                        tab.busy = false;
                        match result {
                            Ok((_, edit)) => {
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
                                    Operation::Commit(_) => {
                                        tab.undo = edit;
                                        tab.redo = None;
                                    }
                                    Operation::Fetch | Operation::Push => {}
                                    _ => {
                                        tab.undo = None;
                                        tab.redo = None;
                                    }
                                }
                                self.notice = Some((match op {
                                    Operation::Undo(_) => "コミットを取り消しました。変更内容はステージに残っています。",
                                    Operation::Redo(_) => "コミットを復元しました。",
                                    _ => "完了しました",
                                }.into(), false));
                                if matches!(op, Operation::Commit(_)) {
                                    self.commit_input.update(cx, |input, cx| {
                                        input.reset();
                                        cx.notify();
                                    });
                                    tab.selection = None;
                                    tab.detail = None;
                                    tab.lines.clear();
                                }
                            }
                            Err(e) => self.notice = Some((e, true)),
                        };
                        self.reload(id, cx);
                    }
                }
            }
            cx.notify();
        }
    }
    fn refresh(&mut self, _: &Refresh, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(id) = self.active {
            self.reload(id, cx);
        }
    }
    fn toggle_sidebar(&mut self, _: &ToggleSidebar, _: &mut Window, cx: &mut Context<Self>) {
        self.sidebar = !self.sidebar;
        cx.notify();
    }
    fn search(&mut self, _: &Search, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.search.focus_handle(cx));
    }
    fn home(&mut self, _: &GoHome, window: &mut Window, cx: &mut Context<Self>) {
        self.active = None;
        self.query.clear();
        self.search.update(cx, |s, cx| {
            s.reset();
            cx.notify();
        });
        window.focus(&self.focus);
        cx.notify();
    }
    fn open_settings(&mut self, _: &OpenSettings, window: &mut Window, cx: &mut Context<Self>) {
        self.settings_open = true;
        self.branch_menu = false;
        self.finish_resize(cx);
        window.focus(&self.focus);
        cx.notify();
    }

    fn set_font_size(&mut self, value: u8, cx: &mut Context<Self>) {
        self.session.appearance.font_size = value.clamp(11, 18);
        for tab in &mut self.tabs {
            tab.message_width = None;
        }
        self.search.update(cx, |_, cx| cx.notify());
        self.commit_input.update(cx, |_, cx| cx.notify());
        self.save();
        cx.notify();
    }

    fn settings(&self, cx: &mut Context<Self>) -> AnyElement {
        let font_size = self.session.appearance.font_size();
        div()
            .absolute()
            .inset_0()
            .flex()
            .items_center()
            .justify_center()
            .bg(rgba(0x00000080))
            .occlude()
            .child(
                column()
                    .id("settings-screen")
                    .w(px(680.))
                    .max_h(relative(0.85))
                    .overflow_y_scroll()
                    .p(px(28.))
                    .gap(rems(24. / 16.))
                    .bg(rgb(PANEL))
                    .border_1()
                    .border_color(rgb(LINE))
                    .rounded(px(12.))
                    .shadow_lg()
                    .child(row().justify_between()
                        .child(div().text_size(rems(22. / 16.)).font_weight(FontWeight::SEMIBOLD).child("設定"))
                        .child(button("close-settings", "閉じる", "x")
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.settings_open = false;
                                window.focus(&this.focus);
                                cx.notify();
                            }))))
                    .child(column().gap(rems(8. / 16.))
                        .child(div().font_weight(FontWeight::SEMIBOLD).text_color(rgb(MINT)).child("外観"))
                        .child(muted("文字サイズを変更すると、画面全体にすぐ反映されます。")))
                    .child(column().gap(px(14.))
                        .child(row().justify_between()
                            .child(div().font_weight(FontWeight::MEDIUM).child("文字サイズ"))
                            .child(muted(format!("{font_size} px"))))
                        .child(row().gap(rems(6. / 16.)).children((11u8..=18).map(|value| {
                            button(("font-size", usize::from(value)), &value.to_string(), "")
                                .w(px(62.))
                                .h(rems(36. / 16.))
                                .justify_center()
                                .when(value == font_size, |s| s.bg(rgb(SELECT)).text_color(rgb(MINT)).border_color(rgb(MINT)))
                                .on_click(cx.listener(move |this, _, _, cx| this.set_font_size(value, cx)))
                        })))
                        .child(muted("標準は13 pxです。サイドバー・履歴・コミット詳細・差分に適用します。")))
                    .child(column().gap(rems(12. / 16.)).p(px(18.)).rounded(px(8.)).bg(rgb(BG)).border_1().border_color(rgb(LINE))
                        .child(muted("プレビュー"))
                        .child(row().gap(rems(10. / 16.)).child(icon("git-branch")).child("feature/新しい機能"))
                        .child(div().child("feat: コミット履歴を見やすくする"))
                        .child(div().font_family("Menlo").text_size(rems(12. / 16.)).text_color(rgb(0xa8dcb7)).child("+ let font_size = 13;")))
                    .child(row().justify_between()
                        .child(button("reset-font-size", "標準に戻す", "")
                            .on_click(cx.listener(|this, _, _, cx| this.set_font_size(13, cx))))
                        .child(muted("変更は自動で保存されます"))),
            )
            .into_any_element()
    }

    fn close(&mut self, _: &CloseTab, _: &mut Window, cx: &mut Context<Self>) {
        if self.settings_open {
            self.settings_open = false;
            cx.notify();
            return;
        }
        if let Some(id) = self.active {
            self.close_id(id, cx);
        }
    }
    fn close_id(&mut self, id: usize, cx: &mut Context<Self>) {
        if self.tabs.iter().any(|t| t.id == id && t.busy) {
            self.notice = Some(("Git操作が終わってからタブを閉じてください".into(), false));
            cx.notify();
            return;
        }
        let index = self.tabs.iter().position(|t| t.id == id).unwrap_or(0);
        self.tabs.retain(|t| t.id != id);
        if self.active == Some(id) {
            self.active = self.tabs.get(index.saturating_sub(1)).map(|t| t.id);
        }
        self.save();
        cx.notify();
    }
    fn chrome(&self, cx: &mut Context<Self>) -> impl IntoElement {
        row()
            .h(px(44.))
            .flex_none()
            .bg(rgb(BG))
            .border_b_1()
            .border_color(rgb(LINE))
            .child(
                div()
                    .w(px(88.))
                    .h_full()
                    .on_mouse_down(MouseButton::Left, |_, w, _| w.start_window_move()),
            )
            .child(
                button("home", "", "home")
                    .w(px(40.))
                    .justify_center()
                    .when(self.active.is_none(), |s| s.bg(rgb(SELECT)))
                    .on_click(cx.listener(|this, _, w, cx| this.home(&GoHome, w, cx))),
            )
            .child(
                div()
                    .w(px(116.))
                    .h_full()
                    .on_mouse_down(MouseButton::Left, |_, w, _| w.start_window_move()),
            )
            .child(
                row()
                    .id("tabs")
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .overflow_x_scroll()
                    .children(self.tabs.iter().map(|tab| {
                        let id = tab.id;
                        let name = tab
                            .repo
                            .as_ref()
                            .map(|r| r.name.clone())
                            .unwrap_or_else(|| {
                                tab.path
                                    .file_name()
                                    .unwrap_or_default()
                                    .to_string_lossy()
                                    .into()
                            });
                        row()
                            .id(("tab", id))
                            .w(px(220.))
                            .h_full()
                            .flex_none()
                            .px(px(14.))
                            .gap(rems(9. / 16.))
                            .border_t_2()
                            .border_color(rgb(if self.active == Some(id) { MINT } else { BG }))
                            .bg(rgb(if self.active == Some(id) { BAR } else { BG }))
                            .rounded_t(px(8.))
                            .cursor_pointer()
                            .hover(|s| s.bg(rgb(CONTROL)))
                            .on_click(cx.listener(move |this, _, w, cx| {
                                this.active = Some(id);
                                this.branch_menu = false;
                                w.focus(&this.focus);
                                cx.notify();
                            }))
                            .child(icon("folder"))
                            .child(div().flex_1().truncate().child(name))
                            .child(
                                button(("close", id), "", "x")
                                    .w(px(26.))
                                    .px(px(5.))
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        cx.stop_propagation();
                                        this.close_id(id, cx);
                                    })),
                            )
                    }))
                    .child(
                        button("new-tab", "", "plus").ml(px(8.)).on_click(
                            cx.listener(|this, _, w, cx| this.pick(&OpenRepository, w, cx)),
                        ),
                    ),
            )
    }
    fn toolbar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        row()
            .h(rems(44. / 16.))
            .flex_none()
            .px(px(12.))
            .gap(rems(12. / 16.))
            .bg(rgb(BAR))
            .border_b_1()
            .border_color(rgb(LINE))
            .when(self.active.is_some(), |s| {
                s.child(row().w(px(220.)).min_w(px(140.)).flex_shrink().child(
                    button("sidebar", "サイドバー", "panel-left").on_click(
                        cx.listener(|this, _, w, cx| this.toggle_sidebar(&ToggleSidebar, w, cx)),
                    ),
                ))
            })
            .when_some(self.current().and_then(|t| t.repo.as_ref()), |s, repo| {
                s.child(
                    button("branch-picker", &repo.branch, "git-branch")
                        .max_w(px(180.))
                        .min_w(px(70.))
                        .flex_shrink()
                        .overflow_hidden()
                        .bg(rgb(CONTROL))
                        .child(icon("chevron-down"))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.branch_menu = !this.branch_menu;
                            cx.notify();
                        })),
                )
            })
            .when(self.active.is_none(), |s| {
                s.child(row().gap(rems(8. / 16.)).child(icon("home")).child("ホーム"))
            })
            .child(div().flex_1())
            .when_some(self.current(), |s, tab| {
                let id = tab.id;
                let ready = !tab.busy && !tab.loading && tab.repo.is_some();
                let has_changes = tab.repo.as_ref().is_some_and(|r| !r.changes.is_empty());
                let has_stash = tab.repo.as_ref().is_some_and(|r| !r.stashes.is_empty());
                s.child(
                    row().flex_none().gap(rems(2. / 16.)).children(
                        [
                            (
                                "undo",
                                "Undo",
                                "undo",
                                tab.undo.clone().map(Operation::Undo),
                            ),
                            (
                                "redo",
                                "Redo",
                                "redo",
                                tab.redo.clone().map(Operation::Redo),
                            ),
                            ("fetch", "Fetch", "refresh-cw", Some(Operation::Fetch)),
                            ("pull", "Pull", "arrow-down", Some(Operation::Pull)),
                            ("push", "Push", "arrow-up", Some(Operation::Push)),
                            (
                                "stash",
                                "Stash",
                                "archive",
                                has_changes.then_some(Operation::Stash),
                            ),
                            (
                                "pop",
                                "Pop",
                                "archive-up",
                                has_stash.then_some(Operation::PopStash),
                            ),
                        ]
                        .into_iter()
                        .map(|(key, label, name, op)| {
                            let enabled = ready && op.is_some();
                            let hint = match key {
                                "undo" => "このタブで直前に作成したコミットを取り消す（変更はステージに保持）",
                                "redo" => "Undoで取り消したコミットを復元",
                                "stash" => "未追跡ファイルを含む変更を一時保存",
                                "pop" => "最新のStashを復元し、成功時に削除",
                                "fetch" => "リモートの更新を取得",
                                "pull" => "リモートの更新を取り込む（fast-forwardのみ）",
                                _ => "ローカルのコミットをリモートへ送信",
                            };
                            button(key, label, name)
                                .px(px(7.))
                                .tooltip(move |_, cx| cx.new(|_| ToolbarHint(hint.into())).into())
                                .opacity(if enabled { 1. } else { 0.35 })
                                .when(!enabled, |s| s.cursor_default().tab_index(-1))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    if enabled && let Some(op) = &op {
                                        this.operate(id, op.clone(), cx);
                                    }
                                }))
                        }),
                    ),
                )
            })
            .child(
                row()
                    .w(px(250.))
                    .min_w(px(140.))
                    .flex_shrink()
                    .h(rems(32. / 16.))
                    .px(px(9.))
                    .gap(rems(8. / 16.))
                    .bg(rgb(BG))
                    .border_1()
                    .border_color(rgb(LINE))
                    .rounded(px(6.))
                    .child(icon("search"))
                    .child(self.search.clone())
                    .child(muted("⌘F")),
            )
    }
    fn dashboard(&self, cx: &mut Context<Self>) -> AnyElement {
        let query = self.query.to_lowercase();
        let recent: Vec<_> = self
            .session
            .recent
            .iter()
            .filter(|r| r.path.to_string_lossy().to_lowercase().contains(&query))
            .cloned()
            .collect();
        column().id("home-scroll").flex_1().min_h_0().overflow_y_scroll().px(px(64.)).py(rems(36. / 16.)).gap(rems(32. / 16.))
            .child(row().justify_between().child(column().gap(rems(8. / 16.)).child(div().text_size(rems(30. / 16.)).font_weight(FontWeight::SEMIBOLD).child("ホーム"))
                .child(div().text_color(rgb(SECOND)).child("いつものリポジトリから、続きを始めましょう。")))
                .child(primary("open-repository","リポジトリを開く").on_click(cx.listener(|this,_,w,cx|this.pick(&OpenRepository,w,cx)))))
            .child(row().items_start().gap(px(48.)).child(column().flex_1().min_w_0().gap(px(16.))
                .child(row().justify_between().child(div().text_size(rems(1.)).font_weight(FontWeight::MEDIUM).child("最近のリポジトリ")).child(muted(format!("{}件",recent.len()))))
                .when(recent.is_empty(),|s|s.child(column().py(px(56.)).gap(px(16.)).child(icon("folder").size(px(32.)))
                    .child(div().text_size(rems(19. / 16.)).child(if self.query.is_empty(){"最初のリポジトリを開きましょう"}else{"一致するリポジトリがありません"}))
                    .child(muted(if self.query.is_empty(){"ローカルにあるGitリポジトリを選択してください。⌘Oでも開けます。"}else{"検索条件を変えてください。"}))))
                .children(recent.into_iter().enumerate().map(|(i,r)|{
                    let p=r.path.clone();let name=p.file_name().unwrap_or_default().to_string_lossy().to_string();
                    row().id(("recent",i)).h(px(84.)).border_b_1().border_color(rgb(LINE)).gap(px(16.)).px(px(12.)).rounded(px(6.))
                        .cursor_pointer().hover(|s|s.bg(rgb(BAR))).on_click(cx.listener(move|this,_,_,cx|this.open(p.clone(),cx)))
                        .child(icon("folder").size(px(24.))).child(column().flex_1().min_w_0().gap(rems(6. / 16.))
                            .child(div().text_size(rems(17. / 16.)).font_weight(FontWeight::MEDIUM).child(name)).child(muted(shorten_path(&r.path)))
                            .child(row().gap(rems(6. / 16.)).child(icon("git-branch").size(px(12.))).child(muted(r.branch))))
                        .child(muted(relative_time(r.opened)))
                })))
                .child(column().w(px(300.)).flex_none().gap(rems(22. / 16.)).child(div().text_size(rems(1.)).font_weight(FontWeight::MEDIUM).child("前回の作業"))
                    .when_some(self.session.recent.first(),|s,r|{
                        let p=r.path.clone();s.child(column().gap(rems(10. / 16.)).child(row().gap(rems(9. / 16.)).child(icon("folder")).child(div().text_size(rems(19. / 16.)).child(r.path.file_name().unwrap_or_default().to_string_lossy().to_string())))
                            .child(row().gap(rems(8. / 16.)).child(icon("git-branch")).child(r.branch.clone())).child(muted(shorten_path(&r.path))))
                            .child(column().gap(rems(8. / 16.)).child(muted("最新のコミット")).child(div().line_height(rems(22. / 16.)).child(r.subject.clone())))
                            .child(primary("resume","作業を再開").on_click(cx.listener(move|this,_,_,cx|this.open(p.clone(),cx))))
                    }).when(self.session.recent.is_empty(),|s|s.child(muted("開いたリポジトリがここに表示されます。")))
                    .child(column().gap(rems(12. / 16.)).mt(rems(24. / 16.)).child(muted("ショートカット")).child(shortcut("リポジトリを開く","⌘O")).child(shortcut("ホームへ戻る","⌘1")).child(shortcut("更新","⌘R")))))
            .into_any_element()
    }
    fn section(&self, title: &str, count: usize, cx: &mut Context<Self>) -> Stateful<Div> {
        let key = title.to_owned();
        let closed = self.collapsed.contains(title);
        let label = match title {
            "ローカル" => "ローカルブランチ",
            "リモート" => "リモートブランチ",
            _ => title,
        };
        row()
            .id(SharedString::from(format!("section-{title}")))
            .h(rems(28. / 16.))
            .mb(rems(4. / 16.))
            .px(px(8.))
            .gap(rems(6. / 16.))
            .bg(rgb(CONTROL))
            .border_b_1()
            .border_color(rgb(LINE))
            .rounded_t(px(3.))
            .text_size(rems(11. / 16.))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(rgb(SECOND))
            .tab_index(0)
            .focus(|s| s.bg(rgb(SELECT)))
            .cursor_pointer()
            .hover(|s| s.bg(rgb(0x33373a)))
            .child(label.to_owned())
            .child(
                muted(count.to_string())
                    .text_size(rems(10. / 16.))
                    .px(px(5.))
                    .rounded(px(3.))
                    .bg(rgb(BG)),
            )
            .child(div().flex_1())
            .child(
                div()
                    .w(px(12.))
                    .text_center()
                    .text_color(rgb(SECOND))
                    .child(if closed { "›" } else { "⌄" }),
            )
            .on_click(cx.listener(move |this, _, _, cx| {
                if !this.collapsed.remove(&key) {
                    this.collapsed.insert(key.clone());
                }
                cx.notify();
            }))
    }
    fn branch_rows(
        &self,
        tab: &Tab,
        repo: &Repository,
        remote: bool,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let id = tab.id;
        branch_tree::entries(&repo.branches, remote, &tab.expanded_branches)
            .into_iter()
            .map(|entry| {
                let folder = entry.branch.is_none();
                let key = (remote, entry.path.clone());
                let expanded = tab.expanded_branches.contains(&key);
                let current = !remote && entry.path == repo.branch;
                let contains_current =
                    !remote && folder && repo.branch.starts_with(&format!("{}/", entry.path));
                let oid = entry.branch.map(|i| repo.branches[i].oid.clone());
                let hint: SharedString = entry.path.clone().into();
                row()
                    .id(SharedString::from(format!(
                        "branch-tree-{id}-{remote}-{}",
                        entry.path
                    )))
                    .h(rems(28. / 16.))
                    .pl(px(18. + entry.depth as f32 * 12.))
                    .pr(px(8.))
                    .gap(rems(6. / 16.))
                    .rounded(px(5.))
                    .tab_index(0)
                    .border_1()
                    .border_color(gpui::transparent_black())
                    .focus(|s| s.border_color(rgb(MINT)))
                    .when(current, |s| s.bg(rgb(SELECT)).text_color(rgb(MINT)))
                    .when(contains_current, |s| s.text_color(rgb(MINT)))
                    .cursor_pointer()
                    .hover(|s| s.bg(rgb(CONTROL)))
                    .tooltip(move |_, cx| cx.new(|_| ToolbarHint(hint.clone())).into())
                    .child(
                        div()
                            .w(px(10.))
                            .flex_none()
                            .text_size(rems(11. / 16.))
                            .child(if folder {
                                if expanded { "⌄" } else { "›" }
                            } else {
                                ""
                            }),
                    )
                    .child(
                        icon(if folder {
                            "folder"
                        } else if remote {
                            "cloud"
                        } else {
                            "git-branch"
                        })
                        .size(px(14.)),
                    )
                    .child(div().flex_1().min_w_0().truncate().child(entry.name))
                    .when(folder, |s| {
                        s.child(muted(entry.count.to_string()).text_size(rems(10. / 16.)))
                    })
                    .when(current || (contains_current && !expanded), |s| {
                        s.child(div().text_color(rgb(MINT)).child("✓"))
                    })
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if let Some(oid) = &oid {
                            this.jump_to_commit(id, oid.clone(), cx);
                        } else if let Some(tab) = this.tabs.iter_mut().find(|t| t.id == id) {
                            if !tab.expanded_branches.remove(&key) {
                                tab.expanded_branches.insert(key.clone());
                            }
                            cx.notify();
                        }
                    }))
                    .into_any_element()
            })
            .collect()
    }
    fn sidebar(
        &self,
        tab: &Tab,
        repo: &Repository,
        width: f32,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let id = tab.id;
        column()
            .id("sidebar-list")
            .w(px(width))
            .h_full()
            .flex_none()
            .overflow_y_scroll()
            .bg(rgb(SIDE))
            .border_r_1()
            .border_color(rgb(LINE))
            .px(px(12.))
            .py(rems(8. / 16.))
            .gap(rems(8. / 16.))
            .children([(false, "ローカル"), (true, "リモート")].into_iter().map(
                |(remote, title)| {
                    column()
                        .gap(rems(1. / 16.))
                        .child(self.section(
                            title,
                            repo.branches.iter().filter(|b| b.remote == remote).count(),
                            cx,
                        ))
                        .when(!self.collapsed.contains(title), |s| {
                            s.children(self.branch_rows(tab, repo, remote, cx))
                        })
                },
            ))
            .child(
                column()
                    .child(self.section("タグ", repo.tags.len(), cx))
                    .when(!self.collapsed.contains("タグ"), |s| {
                        s.children(repo.tags.iter().enumerate().map(|(i, (name, oid))| {
                            let oid = oid.clone();
                            button(("tag", i), name, "tag")
                                .ml(px(10.))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.jump_to_commit(id, oid.clone(), cx)
                                }))
                        }))
                    }),
            )
            .child(
                column()
                    .gap(rems(3. / 16.))
                    .child(self.section("Stash", repo.stashes.len(), cx))
                    .when(!self.collapsed.contains("Stash"), |s| {
                        s.when(repo.stashes.is_empty(), |s| {
                            s.child(
                                muted("保存した作業はありません")
                                    .pl(px(18.))
                                    .pr(px(8.))
                                    .py(rems(4. / 16.)),
                            )
                        })
                        .children(repo.stashes.iter().enumerate().map(|(i, stash)| {
                            let oid = stash.oid.clone();
                            row()
                                .id(("stash", i))
                                .min_h(rems(44. / 16.))
                                .flex_none()
                                .pl(px(18.))
                                .pr(px(8.))
                                .gap(rems(8. / 16.))
                                .rounded(px(5.))
                                .cursor_pointer()
                                .hover(|s| s.bg(rgb(CONTROL)))
                                .child(icon("archive"))
                                .child(
                                    column()
                                        .min_w_0()
                                        .gap(rems(3. / 16.))
                                        .child(div().truncate().child(stash.subject.clone()))
                                        .child(muted(stash.name.clone())),
                                )
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.choose(id, Selection::Stash(oid.clone()), cx)
                                }))
                        }))
                    }),
            )
            .child(
                column()
                    .gap(rems(3. / 16.))
                    .child(self.section("Worktree", repo.worktrees.len(), cx))
                    .when(!self.collapsed.contains("Worktree"), |s| {
                        s.children(repo.worktrees.iter().enumerate().map(|(i, wt)| {
                            let path = wt.path.clone();
                            let current = wt.path == repo.path;
                            row()
                                .id(("worktree", i))
                                .min_h(rems(62. / 16.))
                                .flex_none()
                                .pl(px(18.))
                                .pr(px(8.))
                                .gap(rems(8. / 16.))
                                .rounded(px(5.))
                                .cursor_pointer()
                                .hover(|s| s.bg(rgb(CONTROL)))
                                .child(icon("folder"))
                                .child(
                                    column()
                                        .min_w_0()
                                        .gap(rems(4. / 16.))
                                        .child(
                                            row()
                                                .gap(rems(6. / 16.))
                                                .child(
                                                    div().flex_1().truncate().child(
                                                        path.file_name()
                                                            .unwrap_or_default()
                                                            .to_string_lossy()
                                                            .to_string(),
                                                    ),
                                                )
                                                .when(current, |s| {
                                                    s.child(
                                                        div()
                                                            .text_size(rems(10. / 16.))
                                                            .text_color(rgb(MINT))
                                                            .child("現在"),
                                                    )
                                                }),
                                        )
                                        .child(muted(wt.branch.clone()).truncate())
                                        .child(
                                            muted(shorten_path(&path))
                                                .text_size(rems(10. / 16.))
                                                .truncate(),
                                        ),
                                )
                                .on_click(
                                    cx.listener(move |this, _, _, cx| this.open(path.clone(), cx)),
                                )
                        }))
                    }),
            )
            .into_any_element()
    }
    fn scroll_graph(&mut self, event: &ScrollWheelEvent, _: &mut Window, cx: &mut Context<Self>) {
        let delta = event.delta.pixel_delta(px(HISTORY_ROW_HEIGHT));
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
    fn panel_widths(&self, window: &Window) -> PanelWidths {
        let visible = self.sidebar && self.current().is_some_and(|tab| !tab.show_diff);
        self.session
            .panels
            .fit(f32::from(window.viewport_size().width), visible)
    }

    fn finish_resize(&mut self, cx: &mut Context<Self>) {
        self.graph_resize = None;
        self.history_scroll_drag = None;
        if self.panel_resize.take().is_some() {
            self.save();
            cx.notify();
        }
    }

    fn resize_panel(
        &mut self,
        event: &MouseMoveEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some((side, start_x, start_width)) = self.panel_resize else {
            return;
        };
        if event.pressed_button != Some(MouseButton::Left) {
            self.finish_resize(cx);
            return;
        }
        let widths = self.panel_widths(window);
        let available = f32::from(window.viewport_size().width) - PanelWidths::CENTER_MIN;
        let delta = f32::from(event.position.x) - start_x;
        match side {
            PanelSide::Sidebar => {
                self.session.panels.sidebar = (start_width + delta).clamp(
                    PanelWidths::SIDEBAR_MIN,
                    (available - widths.inspector).max(PanelWidths::SIDEBAR_MIN),
                );
            }
            PanelSide::Inspector => {
                self.session.panels.inspector = (start_width - delta).clamp(
                    PanelWidths::INSPECTOR_MIN,
                    (available - widths.sidebar).max(PanelWidths::INSPECTOR_MIN),
                );
            }
        }
        cx.notify();
    }

    fn panel_divider(&self, side: PanelSide, width: f32, cx: &mut Context<Self>) -> AnyElement {
        div()
            .id(match side {
                PanelSide::Sidebar => "sidebar-resize",
                PanelSide::Inspector => "inspector-resize",
            })
            .absolute()
            .top_0()
            .bottom_0()
            .w(px(8.))
            .map(|s| match side {
                PanelSide::Sidebar => s.left(px(width - 4.)),
                PanelSide::Inspector => s.right(px(width - 4.)),
            })
            .cursor(CursorStyle::ResizeLeftRight)
            .hover(|s| s.bg(rgba(0xa5e9cd55)))
            .tooltip(|_, cx| {
                cx.new(|_| ToolbarHint("ドラッグで幅を調整 · ダブルクリックで元の幅に戻す".into()))
                    .into()
            })
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                    cx.stop_propagation();
                    this.graph_resize = None;
                    if event.click_count == 2 {
                        this.panel_resize = None;
                        match side {
                            PanelSide::Sidebar => {
                                this.session.panels.sidebar = PanelWidths::default().sidebar
                            }
                            PanelSide::Inspector => {
                                this.session.panels.inspector = PanelWidths::default().inspector
                            }
                        }
                        this.save();
                    } else {
                        // Freeze the other visible panel at its current size during this drag.
                        let widths = this.panel_widths(window);
                        if widths.sidebar > 0. {
                            this.session.panels.sidebar = widths.sidebar;
                        }
                        this.session.panels.inspector = widths.inspector;
                        this.panel_resize = Some((side, f32::from(event.position.x), width));
                    }
                    cx.notify();
                }),
            )
            .into_any_element()
    }

    fn resize_graph_column(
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
                + graph_lane_count(tab).saturating_sub(1) as f32 * graph::LANE_SPACING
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

    fn drag_history_scroll(&mut self, position: Point<Pixels>, cx: &mut Context<Self>) {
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
    fn history_row(&self, index: usize, cx: &mut Context<Self>) -> AnyElement {
        let tab = self.current().unwrap();
        let repo = tab.repo.as_ref().unwrap();
        let commit = &repo.commits[index];
        let g = tab.graph[index].clone();
        let draw_edges = self.query.is_empty();
        let id = tab.id;
        let oid = commit.oid.clone();
        let selected = tab.selection == Some(Selection::Commit(oid.clone()));
        let color = graph::color(g.color);
        let label = commit
            .refs
            .iter()
            .find(|s| s.starts_with("HEAD"))
            .or(commit.refs.first())
            .cloned()
            .unwrap_or_default()
            .replace("HEAD -> ", "");
        let graph_width = tab.graph_width();
        let has_label = !label.is_empty();
        let expanded = self.hovered_graph_ref == Some((id, index));
        let label_max_width = (f32::from(tab.history_x.bounds().size.width) - 24.).max(142.);
        let lane = g.lane;
        let node_x = graph::LANE_ORIGIN + lane as f32 * graph::LANE_SPACING;
        let merge = commit.parents.len() > 1;
        row()
            .id(("commit", index))
            .on_scroll_wheel(cx.listener(Self::scroll_graph))
            .h(px(HISTORY_ROW_HEIGHT))
            .w_full()
            .cursor_pointer()
            .bg(rgb(if selected { 0x2b3834 } else { BG }))
            .hover(|s| s.bg(rgb(0x2a2d30)))
            .on_click(cx.listener(move |this, _, _, cx| {
                this.choose(id, Selection::Commit(oid.clone()), cx)
            }))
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
                            .left(px(node_x.max(154.)))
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
                                                bounds.left() + px(154.),
                                                bounds.top() + px(HISTORY_ROW_HEIGHT / 2. - 0.5),
                                            ),
                                            size(px(node_x.max(154.) - 154.), px(1.)),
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
                    .when(!label.is_empty(), |s| {
                        let label = row()
                            .id(("graph-ref", index))
                            .absolute()
                            .left(px(12.))
                            .top(px((HISTORY_ROW_HEIGHT - 22.) / 2.))
                            .h(px(22.))
                            .w(px(142.))
                            .px(px(7.))
                            .gap(rems(5. / 16.))
                            .rounded(px(4.))
                            .bg(rgba((color << 8) | 0x35))
                            .when(expanded, |s| {
                                s.w_auto()
                                    .min_w(px(142.))
                                    .max_w(px(label_max_width))
                                    .bg(rgb(BG).blend(rgba((color << 8) | 0x70)))
                                    .shadow_sm()
                            })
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
                            .child(
                                div()
                                    .truncate()
                                    .flex_1()
                                    .text_size(rems(11. / 16.))
                                    .child(label),
                            )
                            .child(icon("git-branch").size(px(11.)));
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
                                    .top(px(HISTORY_ROW_HEIGHT / 2. - if merge { 6. } else { 12. }))
                                    .size(px(if merge { 12. } else { 24. }))
                                    .rounded_full()
                                    .border_2()
                                    .border_color(rgb(color))
                                    .bg(rgb(if merge { color } else { 0x34383b }))
                                    .justify_center()
                                    .text_size(rems(8. / 16.))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .when(!merge, |s| s.child(initials(&commit.author))),
                            ),
                    ),
            )
            .child(
                div()
                    .w(px(3.))
                    .h(px(HISTORY_ROW_HEIGHT - 6.))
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
                    .child(commit.subject.clone()),
            )
            .into_any_element()
    }
    fn history(&self, tab: &Tab, cx: &mut Context<Self>) -> AnyElement {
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
                                                .map(|&i| tab.graph[i].width)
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
                                        range.map(|i| this.history_row(indices[i], cx)).collect()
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
                                    |this, event: &ScrollWheelEvent, _, cx| {
                                        if let Some(tab) = this.current() {
                                            let handle =
                                                tab.history_scroll.0.borrow().base_handle.clone();
                                            let delta =
                                                event.delta.pixel_delta(px(HISTORY_ROW_HEIGHT));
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
    fn diff(&self, tab: &Tab, cx: &mut Context<Self>) -> AnyElement {
        let file = tab.detail.as_ref().and_then(|d| d.files.get(tab.file));
        let id = tab.id;
        let index = tab.file;
        let split = tab.diff_mode == DiffMode::Split;
        column()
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
                                [DiffMode::Hunk, DiffMode::Inline, DiffMode::Split]
                                    .into_iter()
                                    .map(|mode| {
                                        row()
                                            .id(mode.label())
                                            .tab_index(0)
                                            .h(rems(28. / 16.))
                                            .px(px(14.))
                                            .rounded(px(4.))
                                            .border_1()
                                            .border_color(gpui::transparent_black())
                                            .focus(|s| s.border_color(rgb(MINT)))
                                            .cursor_pointer()
                                            .hover(|s| s.bg(rgb(CONTROL)))
                                            .when(mode == tab.diff_mode, |s| {
                                                s.bg(rgb(SELECT)).text_color(rgb(MINT))
                                            })
                                            .child(mode.label())
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                this.set_diff_mode(id, mode, cx)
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
                    .when_some(file, |s, f| {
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
            )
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
                            muted(if tab.diff_mode == DiffMode::Hunk {
                                "変更箇所と前後5行"
                            } else {
                                "ファイル全体 · 削除 / 追加を一列で表示"
                            })
                            .pl(px(16.)),
                        )
                    }),
            )
            .when(tab.lines.is_empty(), |s| {
                s.child(
                    column()
                        .flex_1()
                        .justify_center()
                        .items_center()
                        .gap(rems(12. / 16.))
                        .child(icon("file-code").size(px(28.)))
                        .child(muted(if tab.patch_loading {
                            "差分を読み込み中…"
                        } else {
                            "この表示対象に差分はありません"
                        })),
                )
            })
            .when(!tab.lines.is_empty() && split, |s| {
                s.child(
                    list(
                        tab.split_scroll.clone(),
                        cx.processor(|this, index, _, _| {
                            let tab = this.current().unwrap();
                            match tab.split_rows[index] {
                                SplitRow::Meta(i) => diff_meta(&tab.lines[i]).into_any_element(),
                                SplitRow::Pair(left, right) => div()
                                    .flex()
                                    .w_full()
                                    .child(split_cell(left.map(|i| &tab.lines[i]), true))
                                    .child(split_cell(right.map(|i| &tab.lines[i]), false))
                                    .into_any_element(),
                            }
                        }),
                    )
                    .flex_1()
                    .min_h_0(),
                )
            })
            .when(!tab.lines.is_empty() && !split, |s| {
                s.child(
                    uniform_list(
                        "diff-lines",
                        tab.lines.len(),
                        cx.processor(|this, range: std::ops::Range<usize>, _, _| {
                            let tab = this.current().unwrap();
                            range
                                .map(|i| {
                                    let l = &tab.lines[i];
                                    let (bg, fg) = diff_colors(l.kind);
                                    row()
                                        .h(rems(22. / 16.))
                                        .w_full()
                                        .font_family("Menlo")
                                        .text_size(rems(12. / 16.))
                                        .bg(rgb(bg))
                                        .text_color(rgb(fg))
                                        .child(line_number(l.old))
                                        .child(line_number(l.new))
                                        .child(
                                            div().w(px(22.)).flex_none().child(diff_sign(l.kind)),
                                        )
                                        .child(
                                            div()
                                                .whitespace_nowrap()
                                                .pr(px(20.))
                                                .child(l.text.replace('\t', "    ")),
                                        )
                                })
                                .collect::<Vec<_>>()
                        }),
                    )
                    .with_horizontal_sizing_behavior(ListHorizontalSizingBehavior::Unconstrained)
                    .with_width_from_item(tab.widest_line)
                    .flex_1()
                    .min_h_0()
                    .track_scroll(tab.diff_scroll.clone()),
                )
            })
            .into_any_element()
    }
    fn inspector(&self, tab: &Tab, width: f32, cx: &mut Context<Self>) -> AnyElement {
        let id = tab.id;
        let working = tab.selection == Some(Selection::Working);
        let stash = matches!(tab.selection, Some(Selection::Stash(_)));
        let Some(detail) = tab.detail.as_ref() else {
            return column()
                .flex_none()
                .h_full()
                .w(px(width))
                .px(px(16.))
                .py(rems(12. / 16.))
                .child(muted("読み込み中…"))
                .into_any_element();
        };
        let commit = &detail.commit;
        let oid = commit.oid.clone();
        column()
            .id("inspector-scroll")
            .w(px(width))
            .flex_none()
            .h_full()
            .overflow_y_scroll()
            .bg(rgb(PANEL))
            .border_l_1()
            .border_color(rgb(LINE))
            .px(px(16.))
            .py(rems(12. / 16.))
            .gap(rems(12. / 16.))
            .child(
                row()
                    .h(rems(28. / 16.))
                    .gap(rems(8. / 16.))
                    .child(
                        div()
                            .text_size(rems(14. / 16.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(if working {
                                "変更ファイル"
                            } else if stash {
                                "Stash"
                            } else {
                                "コミット"
                            }),
                    )
                    .child(div().flex_1())
                    .when(!working, |s| {
                        s.child(
                            button(
                                "copy-commit",
                                &oid.chars().take(7).collect::<String>(),
                                "copy",
                            )
                            .text_size(rems(11. / 16.))
                            .text_color(rgb(SECOND))
                            .on_click(move |_, _, cx| {
                                cx.write_to_clipboard(ClipboardItem::new_string(oid.clone()))
                            }),
                        )
                    }),
            )
            .when(!working, |s| {
                s.child(
                    column()
                        .gap(rems(5. / 16.))
                        .pb(rems(8. / 16.))
                        .border_b_1()
                        .border_color(rgb(LINE))
                        .text_size(rems(11. / 16.))
                        .text_color(rgb(SECOND))
                        .child(
                            div()
                                .truncate()
                                .child(format!("{}  <{}>", commit.author, commit.email)),
                        )
                        .child(
                            muted(format!(
                                "{}  ·  parent {}",
                                relative_time(commit.timestamp),
                                commit
                                    .parents
                                    .first()
                                    .map(|s| s.chars().take(7).collect::<String>())
                                    .unwrap_or_else(|| "なし".into())
                            ))
                            .text_size(rems(11. / 16.)),
                        ),
                )
                .child(
                    div()
                        .text_size(rems(22. / 16.))
                        .line_height(rems(28. / 16.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(commit.subject.clone()),
                )
                .when(!commit.body.is_empty(), |s| {
                    s.child(
                        div()
                            .text_size(rems(14. / 16.))
                            .line_height(rems(21. / 16.))
                            .text_color(rgb(SECOND))
                            .child(commit.body.clone()),
                    )
                })
            })
            .when(working, |s| {
                s.child(
                    column()
                        .gap(px(12.))
                        .child(
                            div()
                                .text_size(rems(21. / 16.))
                                .font_weight(FontWeight::SEMIBOLD)
                                .child("作業中の変更"),
                        )
                        .child(muted("ファイルごとにステージしてコミットできます。"))
                        .child(
                            div()
                                .p(px(8.))
                                .bg(rgb(BG))
                                .border_1()
                                .border_color(rgb(LINE))
                                .rounded(px(6.))
                                .child(self.commit_input.clone()),
                        )
                        .child(
                            primary("commit", "ステージした変更をコミット")
                                .opacity(if tab.busy { 0.4 } else { 1. })
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    let message = this.commit_input.read(cx).content.to_string();
                                    this.operate(id, Operation::Commit(message), cx);
                                })),
                        )
                        .child(
                            button("stash-save", "変更をStashに保存", "archive").on_click(
                                cx.listener(move |this, _, _, cx| {
                                    this.operate(id, Operation::Stash, cx)
                                }),
                            ),
                        ),
                )
            })
            .when(stash, |s| {
                let oid = commit.oid.clone();
                s.child(
                    primary("apply-stash", "このStashを適用").on_click(cx.listener(
                        move |this, _, _, cx| {
                            this.operate(id, Operation::ApplyStash(oid.clone()), cx)
                        },
                    )),
                )
            })
            .child(
                column()
                    .gap(rems(4. / 16.))
                    .child(
                        row()
                            .py(rems(4. / 16.))
                            .justify_between()
                            .child(div().font_weight(FontWeight::MEDIUM).child("変更ファイル"))
                            .child(muted(format!("{} files", detail.files.len()))),
                    )
                    .when(detail.files.is_empty(), |s| {
                        s.child(
                            muted(if working {
                                "作業ツリーはクリーンです"
                            } else {
                                "変更ファイルはありません"
                            })
                            .py(rems(12. / 16.)),
                        )
                    })
                    .children(detail.files.iter().enumerate().map(|(i, f)| {
                        let path = f.path.clone();
                        let stage = f.staged;
                        let unstage = f.unstaged;
                        column()
                            .gap(px(2.))
                            .child(
                                row()
                                    .id(("changed-file", i))
                                    .min_h(px(34.))
                                    .px(px(8.))
                                    .gap(px(8.))
                                    .rounded(px(5.))
                                    .cursor_pointer()
                                    .when(tab.show_diff && tab.file == i, |s| s.bg(rgb(SELECT)))
                                    .hover(|s| s.bg(rgb(CONTROL)))
                                    .child(icon("file"))
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .truncate()
                                            .text_size(rems(12. / 16.))
                                            .child(f.path.clone()),
                                    )
                                    .child(
                                        div()
                                            .text_size(rems(10. / 16.))
                                            .text_color(rgb(0xa8dcb7))
                                            .child(if working {
                                                f.status.clone()
                                            } else {
                                                format!("+{}", f.added)
                                            }),
                                    )
                                    .when(!working, |s| {
                                        s.child(
                                            div()
                                                .text_size(rems(10. / 16.))
                                                .text_color(rgb(0xee9a98))
                                                .child(if f.deleted.is_empty() {
                                                    String::new()
                                                } else {
                                                    format!("−{}", f.deleted)
                                                }),
                                        )
                                    })
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.choose_file(id, i, stage && !unstage, cx)
                                    })),
                            )
                            .when(working, |s| {
                                s.child(
                                    row()
                                        .justify_end()
                                        .gap(px(3.))
                                        .when(unstage, |s| {
                                            let p = path.clone();
                                            s.child(
                                                button(("stage-file", i), "ステージ", "plus")
                                                    .text_size(rems(10. / 16.))
                                                    .on_click(cx.listener(
                                                        move |this, _, _, cx| {
                                                            this.operate(
                                                                id,
                                                                Operation::Stage(p.clone()),
                                                                cx,
                                                            )
                                                        },
                                                    )),
                                            )
                                        })
                                        .when(stage, |s| {
                                            let p = path.clone();
                                            s.child(
                                                button(("unstage-file", i), "解除", "x")
                                                    .text_size(rems(10. / 16.))
                                                    .on_click(cx.listener(
                                                        move |this, _, _, cx| {
                                                            this.operate(
                                                                id,
                                                                Operation::Unstage(p.clone()),
                                                                cx,
                                                            )
                                                        },
                                                    )),
                                            )
                                        }),
                                )
                            })
                    })),
            )
            .into_any_element()
    }
    fn workspace(&self, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let tab = self.current().unwrap();
        let Some(repo) = tab.repo.as_ref() else {
            return column()
                .flex_1()
                .justify_center()
                .items_center()
                .child(muted("リポジトリを読み込み中…"))
                .into_any_element();
        };
        let widths = self.panel_widths(window);
        row()
            .relative()
            .flex_1()
            .min_h_0()
            .items_start()
            .when(!tab.show_diff && self.sidebar, |s| {
                s.child(self.sidebar(tab, repo, widths.sidebar, cx))
            })
            .child(if tab.show_diff {
                self.diff(tab, cx)
            } else {
                self.history(tab, cx)
            })
            .child(self.inspector(tab, widths.inspector, cx))
            .when(widths.sidebar > 0., |s| {
                s.child(self.panel_divider(PanelSide::Sidebar, widths.sidebar, cx))
            })
            .child(self.panel_divider(PanelSide::Inspector, widths.inspector, cx))
            .into_any_element()
    }
    fn branch_popup(&self, cx: &mut Context<Self>) -> AnyElement {
        let Some(tab) = self.current() else {
            return div().into_any_element();
        };
        let Some(repo) = &tab.repo else {
            return div().into_any_element();
        };
        let id = tab.id;
        column()
            .id("branch-popup")
            .absolute()
            .left(px(244.))
            .top(px(88.))
            .w(px(300.))
            .max_h(px(400.))
            .overflow_y_scroll()
            .p(px(8.))
            .gap(rems(3. / 16.))
            .bg(rgb(CONTROL))
            .border_1()
            .border_color(rgb(LINE))
            .rounded(px(8.))
            .shadow_lg()
            .child(muted("チェックアウトするブランチ").p(px(8.)))
            .children(
                repo.branches
                    .iter()
                    .filter(|b| !b.remote)
                    .enumerate()
                    .map(|(i, b)| {
                        let name = b.name.clone();
                        button(("checkout", i), &name, "git-branch").on_click(cx.listener(
                            move |this, _, _, cx| {
                                this.branch_menu = false;
                                this.operate(id, Operation::Checkout(name.clone()), cx);
                            },
                        ))
                    }),
            )
            .child(
                button("close-branches", "閉じる", "x").on_click(cx.listener(|this, _, _, cx| {
                    this.branch_menu = false;
                    cx.notify();
                })),
            )
            .into_any_element()
    }
}
fn shortcut(label: &str, key: &str) -> Div {
    row()
        .justify_between()
        .text_color(rgb(SECOND))
        .text_size(rems(12. / 16.))
        .child(label.to_owned())
        .child(muted(key.to_owned()))
}
impl Render for Nekora {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        window.set_rem_size(px(
            16. * f32::from(self.session.appearance.font_size()) / 13.
        ));
        let query = self.query.to_lowercase();
        for tab in &mut self.tabs {
            if Some(tab.id) == self.active
                && tab.history_query.as_ref() != Some(&query)
                && let Some(repo) = &tab.repo
            {
                tab.history_indices = Rc::new(
                    repo.commits
                        .iter()
                        .enumerate()
                        .filter(|(_, commit)| {
                            query.is_empty()
                                || commit.subject.to_lowercase().contains(&query)
                                || commit.author.to_lowercase().contains(&query)
                                || commit.oid.starts_with(&query)
                        })
                        .map(|(index, _)| index)
                        .collect(),
                );
                tab.history_query = Some(query.clone());
            }
            if tab.message_width.is_none()
                && let Some(repo) = &tab.repo
            {
                tab.message_width = Some(history_message_width(&repo.commits, window));
            }
        }
        if self.restore_focus {
            window.focus(&self.focus);
            self.restore_focus = false;
        }
        let placeholder = if self.active.is_none() {
            "リポジトリを検索…"
        } else {
            "コミットを検索…"
        };
        if self.search.read(cx).placeholder.as_ref() != placeholder {
            self.search.update(cx, |input, cx| {
                input.placeholder = placeholder.into();
                cx.notify();
            });
        }
        let status = self
            .current()
            .and_then(|t| t.repo.as_ref())
            .map(|r| {
                if r.changes.is_empty() {
                    "作業ツリーはクリーンです".into()
                } else {
                    format!("{}ファイルの変更", r.changes.len())
                }
            })
            .unwrap_or_else(|| "リポジトリを選択してください".into());
        column()
            .relative()
            .size_full()
            .overflow_hidden()
            .bg(rgb(BG))
            .text_color(rgb(TEXT))
            .font_family(".AppleSystemUIFont")
            .text_size(rems(13. / 16.))
            .track_focus(&self.focus)
            .key_context("Nekora")
            .on_mouse_move(cx.listener(|this, event, window, cx| {
                this.resize_graph_column(event, window, cx);
                this.resize_panel(event, window, cx);
                if event.pressed_button == Some(MouseButton::Left) {
                    this.drag_history_scroll(event.position, cx);
                } else {
                    this.history_scroll_drag = None;
                }
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| this.finish_resize(cx)),
            )
            .on_mouse_up_out(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| this.finish_resize(cx)),
            )
            .on_action(|_: &FocusNext, w, _| w.focus_next())
            .on_action(|_: &FocusPrevious, w, _| w.focus_prev())
            .on_action(cx.listener(|this, _: &Escape, w, cx| {
                if this.settings_open {
                    this.settings_open = false;
                } else if !this.branch_menu && this.notice.is_none() {
                    this.back_to_graph(cx);
                }
                this.branch_menu = false;
                this.notice = None;
                w.focus(&this.focus);
                cx.notify();
            }))
            .on_action(cx.listener(Self::open_settings))
            .on_action(cx.listener(Self::pick))
            .on_action(cx.listener(Self::refresh))
            .on_action(cx.listener(Self::toggle_sidebar))
            .on_action(cx.listener(Self::search))
            .on_action(cx.listener(Self::home))
            .on_action(cx.listener(Self::close))
            .child(self.chrome(cx))
            .child(self.toolbar(cx))
            .child(if self.active.is_none() {
                self.dashboard(cx)
            } else {
                self.workspace(window, cx)
            })
            .child(
                row()
                    .h(rems(32. / 16.))
                    .flex_none()
                    .px(px(12.))
                    .gap(rems(12. / 16.))
                    .border_t_1()
                    .border_color(rgb(LINE))
                    .bg(rgb(BAR))
                    .child(
                        button("working-tree", &status, "circle-check")
                            .text_size(rems(11. / 16.))
                            .text_color(rgb(MINT))
                            .on_click(cx.listener(|this, _, _, cx| {
                                if let Some(id) = this.active {
                                    this.choose(id, Selection::Working, cx);
                                }
                            })),
                    )
                    .child(div().flex_1())
                    .when_some(self.current(), |s, t| {
                        s.child(muted(if t.busy {
                            "Gitを実行中…"
                        } else if t.loading {
                            "更新中…"
                        } else {
                            ""
                        }))
                    })
                    .child(muted("⌘B サイドバー   ⌘R 更新"))
                    .child(
                        button("open-settings", "設定", "settings").on_click(cx.listener(
                            |this, _, window, cx| this.open_settings(&OpenSettings, window, cx),
                        )),
                    ),
            )
            .when(self.branch_menu, |s| s.child(self.branch_popup(cx)))
            .when_some(self.notice.clone(), |s, (message, error)| {
                s.child(
                    row()
                        .absolute()
                        .bottom(px(44.))
                        .right(px(18.))
                        .max_w(px(640.))
                        .p(px(14.))
                        .gap(rems(12. / 16.))
                        .bg(rgb(if error { 0x422e32 } else { 0x30443b }))
                        .border_1()
                        .border_color(rgb(if error { 0x87595f } else { 0x638b79 }))
                        .rounded(px(8.))
                        .shadow_lg()
                        .child(div().flex_1().text_size(rems(12. / 16.)).child(message))
                        .child(button("dismiss-notice", "", "x").on_click(cx.listener(
                            |this, _, _, cx| {
                                this.notice = None;
                                cx.notify();
                            },
                        ))),
                )
            })
            .when(self.settings_open, |s| s.child(self.settings(cx)))
    }
}
