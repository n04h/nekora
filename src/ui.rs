use crate::{
    branch_tree,
    diff::{self, Mode as DiffMode, SplitRow},
    file_tree::{self, Group as FileGroup, View as FileView},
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
    Patch(usize, u64, Result<PatchPreview, String>),
    Operated(
        usize,
        Operation,
        Result<(String, Option<git::CommitEdit>), String>,
    ),
}
struct PatchPreview {
    lines: Vec<DiffLine>,
    hunk_actions: Vec<Option<usize>>,
    staging: Option<git::HunkPatch>,
}
const WORKING_OID: &str = "nekora:working";
fn with_working_row(repo: &Repository, mut commits: Vec<git::Commit>) -> Vec<git::Commit> {
    if !repo.changes.is_empty()
        && (repo.head.is_empty() || commits.iter().any(|c| c.oid == repo.head))
    {
        commits.insert(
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
    commits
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
    collapsed_files: HashSet<(FileGroup, String)>,
    message_width: Option<f32>,
    pending_reveal: bool,
    selection: Option<Selection>,
    detail: Option<Detail>,
    file: usize,
    staged: bool,
    lines: Vec<DiffLine>,
    hunk_actions: Vec<Option<usize>>,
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
    detail_loading: bool,
    history_scroll: UniformListScrollHandle,
    diff_scroll: UniformListScrollHandle,
    message_editor: Option<MessageEditor>,
    commit_input: Entity<TextInput>,
    working_patch: Option<Rc<git::HunkPatch>>,
    restore_file: Option<(String, bool)>,
    auto_refresh_pending: bool,
    background_reload: bool,
    preserve_diff_scroll: bool,
    restore_split_scroll: Option<ListOffset>,
}
struct MessageEditor {
    oid: String,
    branch: String,
    original: String,
    input: Entity<TextInput>,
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

#[derive(Clone)]
struct GitActionMenu {
    tab_id: usize,
    position: Point<Pixels>,
    title: String,
    oid: String,
    branch: Option<(String, bool)>,
    delete_branches: Vec<(String, bool)>,
    confirmation: Option<Operation>,
    worktree: Option<git::Worktree>,
}

pub struct Nekora {
    tabs: Vec<Tab>,
    active: Option<usize>,
    next_id: usize,
    session: Session,
    draft_save: Option<Task<()>>,
    session_enabled: bool,
    tx: Sender<Message>,
    rx: Receiver<Message>,
    focus: FocusHandle,
    search: Entity<TextInput>,
    query: String,
    sidebar: bool,
    collapsed: HashSet<String>,
    notice: Option<(String, bool)>,
    branch_menu: bool,
    git_action_menu: Option<GitActionMenu>,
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

struct WorktreeHint(Vec<git::Worktree>);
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

struct SignatureHint(git::CommitSignature);
impl Render for SignatureHint {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let signature = &self.0;
        let mut fields = vec![];
        for (label, value) in [
            ("方式", &signature.format),
            ("署名者", &signature.signer),
            ("鍵", &signature.key),
            ("フィンガープリント", &signature.fingerprint),
            ("主鍵のフィンガープリント", &signature.primary_fingerprint),
            ("Gitの信頼度", &signature.trust),
        ] {
            if !value.is_empty() {
                fields.push(format!("{label}: {value}"));
            }
        }
        column()
            .max_w(px(520.))
            .p(px(12.))
            .gap(rems(6. / 16.))
            .bg(rgb(CONTROL))
            .text_color(rgb(TEXT))
            .border_1()
            .border_color(rgb(LINE))
            .rounded(px(6.))
            .shadow_lg()
            .text_size(rems(11. / 16.))
            .whitespace_normal()
            .child(
                div()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(signature.status.label()),
            )
            .children(fields.into_iter().map(|field| div().child(field)))
            .when(!signature.details.is_empty(), |s| {
                s.child(
                    div()
                        .mt(rems(4. / 16.))
                        .text_color(rgb(SECOND))
                        .child(signature.details.clone()),
                )
            })
    }
}

fn signature_badge(signature: &git::CommitSignature) -> AnyElement {
    use git::SignatureStatus;
    let color = match signature.status {
        SignatureStatus::Verified => MINT,
        SignatureStatus::Unsigned | SignatureStatus::Unknown => MUTED,
        SignatureStatus::Bad | SignatureStatus::RevokedKey => 0xee9a98,
        _ => 0xe4c780,
    };
    let signature = signature.clone();
    div()
        .id("commit-signature")
        .flex_none()
        .px(px(5.))
        .py(rems(2. / 16.))
        .rounded(px(4.))
        .bg(rgb(BG))
        .text_size(rems(10. / 16.))
        .text_color(rgb(color))
        .child(signature.status.label())
        .when(signature.status != SignatureStatus::Unsigned, |s| {
            s.cursor(CursorStyle::PointingHand)
                .tooltip(move |_, cx| cx.new(|_| SignatureHint(signature.clone())).into())
        })
        .into_any_element()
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
            draft_save: None,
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
            query: String::new(),
            sidebar: true,
            collapsed: HashSet::new(),
            notice: None,
            branch_menu: false,
            git_action_menu: None,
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
        cx.observe_window_activation(window, |this, window, cx| {
            if window.is_window_active() {
                for tab in &mut this.tabs {
                    tab.auto_refresh_pending = true;
                }
                this.refresh_pending_tabs(cx);
            }
        })
        .detach();
        cx.on_app_quit(|this, _| {
            if this.draft_save.is_some() {
                this.save();
            }
            std::future::ready(())
        })
        .detach();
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
        self.draft_save = None;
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
        self.git_action_menu = None;
        let path = path.canonicalize().unwrap_or(path);
        if let Some(t) = self.tabs.iter().find(|t| t.path == path) {
            self.active = Some(t.id);
            cx.notify();
            return;
        }
        let id = self.next_id;
        self.next_id += 1;
        let commit_input = cx.new(|cx| TextInput::new("変更内容を入力…", cx).multiline());
        if let Some(draft) = self.session.commit_drafts.get(&path) {
            commit_input.update(cx, |input, _| input.set_content(draft));
        }
        cx.observe(&commit_input, move |this, input, cx| {
            if this.session_enabled
                && let Some(tab) = this.tabs.iter().find(|t| t.id == id)
            {
                let content = input.read(cx).content.as_ref();
                let saved = this.session.commit_drafts.get(&tab.path);
                if saved.map_or("", String::as_str) != content {
                    if content.is_empty() {
                        this.session.commit_drafts.remove(&tab.path);
                    } else {
                        this.session
                            .commit_drafts
                            .insert(tab.path.clone(), content.to_owned());
                    }
                    this.draft_save = Some(cx.spawn(async move |weak, cx| {
                        Timer::after(Duration::from_millis(500)).await;
                        let _ = weak.update(cx, |this, cx| {
                            this.save();
                            cx.notify();
                        });
                    }));
                }
            }
            cx.notify();
        })
        .detach();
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
            collapsed_files: HashSet::new(),
            message_width: None,
            pending_reveal: false,
            selection: None,
            detail: None,
            file: 0,
            staged: false,
            lines: vec![],
            hunk_actions: vec![],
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
            detail_loading: false,
            history_scroll: UniformListScrollHandle::new(),
            diff_scroll: UniformListScrollHandle::new(),
            message_editor: None,
            commit_input,
            working_patch: None,
            restore_file: None,
            auto_refresh_pending: false,
            background_reload: false,
            preserve_diff_scroll: false,
            restore_split_scroll: None,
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
        self.load_repository(id, false, cx);
    }
    fn refresh_pending_tabs(&mut self, cx: &mut Context<Self>) {
        if self.git_action_menu.is_some()
            || self.settings_open
            || self.panel_resize.is_some()
            || self.graph_resize.is_some()
            || self.history_scroll_drag.is_some()
        {
            return;
        }
        let ids: Vec<_> = self
            .tabs
            .iter()
            .filter(|tab| {
                tab.auto_refresh_pending
                    && !tab.busy
                    && !tab.loading
                    && !tab.patch_loading
                    && !tab.detail_loading
            })
            .map(|tab| tab.id)
            .collect();
        for id in ids {
            self.load_repository(id, true, cx);
        }
    }
    fn load_repository(&mut self, id: usize, background: bool, cx: &mut Context<Self>) {
        if let Some(tab) = self.tabs.iter_mut().find(|t| t.id == id) {
            if tab.loading || tab.busy {
                return;
            }
            tab.loading = true;
            tab.auto_refresh_pending = false;
            tab.background_reload = background;
            tab.pending_reveal = false;
            let path = tab.path.clone();
            let tx = self.tx.clone();
            let selection = tab.selection.clone();
            let old_head = tab.repo.as_ref().map(|repo| repo.head.clone());
            std::thread::spawn(move || {
                let _ = tx.send(Message::Loaded(
                    id,
                    git::load(&path)
                        .map(|mut repo| {
                            // Keep a selected historical commit in view when returning to the app.
                            if background
                                && let Some(Selection::Commit(oid) | Selection::Stash(oid)) =
                                    selection
                                && Some(&oid) != old_head.as_ref()
                                && !repo.commits.iter().any(|c| c.oid == oid)
                                && let Ok(history) = git::history_at(&path, &oid)
                            {
                                repo.commits = history;
                            }
                            repo
                        })
                        .map_err(|e| e.to_string()),
                ));
            });
            cx.notify();
        }
    }
    fn choose(&mut self, id: usize, selection: Selection, cx: &mut Context<Self>) {
        if let Some(tab) = self.tabs.iter_mut().find(|tab| tab.id == id) {
            tab.restore_file = None;
            tab.preserve_diff_scroll = false;
            tab.restore_split_scroll = None;
        }
        self.load_detail(id, selection, false, cx);
    }
    fn load_detail(
        &mut self,
        id: usize,
        selection: Selection,
        background: bool,
        cx: &mut Context<Self>,
    ) {
        if !background && self.active == Some(id) && selection != Selection::Working {
            self.restore_focus = true;
        }
        if let Some(tab) = self.tabs.iter_mut().find(|t| t.id == id) {
            tab.pending_reveal = false;
            tab.selection = Some(selection.clone());
            tab.show_diff &= background;
            tab.generation += 1;
            tab.patch_generation += 1;
            tab.detail = None;
            tab.detail_loading = true;
            tab.lines.clear();
            tab.hunk_actions.clear();
            tab.working_patch = None;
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
        let selection = if self
            .tabs
            .iter()
            .find(|tab| tab.id == id)
            .and_then(|tab| tab.repo.as_ref())
            .is_some_and(|repo| repo.stashes.iter().any(|stash| stash.oid == oid))
        {
            Selection::Stash(oid.clone())
        } else {
            Selection::Commit(oid.clone())
        };
        self.choose(id, selection, cx);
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
            tab.hunk_actions.clear();
            tab.working_patch = None;
            tab.split_rows.clear();
            let preserve_scroll = std::mem::take(&mut tab.preserve_diff_scroll);
            if preserve_scroll {
                tab.restore_split_scroll = Some(tab.split_scroll.logical_scroll_top());
            } else {
                tab.split_scroll.reset(0);
                tab.diff_scroll = UniformListScrollHandle::new();
            }
            tab.patch_loading = true;
            let mode = tab.diff_mode;
            let (path, generation, tx) = (tab.path.clone(), tab.patch_generation, self.tx.clone());
            std::thread::spawn(move || {
                let _ = tx.send(Message::Patch(
                    id,
                    generation,
                    (|| -> anyhow::Result<PatchPreview> {
                        let mut preview = if mode == DiffMode::Hunk {
                            git::patch(&path, &selection, &file, staged)?
                        } else {
                            git::patch_with_context(
                                &path,
                                &selection,
                                &file,
                                staged,
                                mode.context(),
                            )?
                        };
                        let staging = if selection == Selection::Working {
                            Some(git::hunk_patch(&path, &file, staged)?)
                        } else {
                            None
                        };
                        if mode == DiffMode::Hunk
                            && let Some(patch) = staging.as_ref().filter(|p| !p.hunks.is_empty())
                        {
                            preview.clone_from(&patch.patch);
                        }
                        let (lines, hunk_actions) = match &staging {
                            Some(patch) if !patch.hunks.is_empty() => {
                                diff::staging_lines(&preview, &patch.patch)
                            }
                            _ => {
                                let lines = git::diff_lines(&preview);
                                let actions = vec![None; lines.len()];
                                (lines, actions)
                            }
                        };
                        Ok(PatchPreview {
                            lines,
                            hunk_actions,
                            staging,
                        })
                    })()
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
        self.git_action_menu = None;
        if let Operation::Worktree { target, action } = &op {
            let target_open = self
                .tabs
                .iter()
                .find(|tab| git::same_path(&tab.path, &target.path));
            if target_open.is_some_and(|tab| tab.busy || tab.loading)
                || (matches!(action, git::WorktreeAction::Remove) && target_open.is_some())
            {
                self.notice = Some(("対象のWorktreeを開いているタブの操作を終え、削除する場合はそのタブを閉じてください".into(), true));
                cx.notify();
                return;
            }
        }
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
            #[cfg(feature = "sparkle")]
            crate::updater::git_busy(true);
            if !op.is_staging() {
                self.notice = Some((
                    match &op {
                        Operation::UpdateLocalFromRemote(name) => {
                            format!("{name} からFetchしてローカルブランチを更新中…")
                        }
                        _ => "Gitを実行中…".into(),
                    },
                    false,
                ));
            }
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
                        Ok(mut repo) => {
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
                            let commits = std::mem::take(&mut repo.commits);
                            repo.commits = with_working_row(&repo, commits);
                            tab.graph = graph::layout(&repo.commits)
                                .into_iter()
                                .map(Rc::new)
                                .collect();
                            tab.history_query = None;
                            tab.message_width = None;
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
                            tab.repo = Some(repo);
                            self.load_detail(id, selected, background, cx);
                            self.save();
                        }
                        Err(e) => {
                            let tab = self.tabs.iter_mut().find(|t| t.id == id).unwrap();
                            tab.loading = false;
                            tab.background_reload = false;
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
                        tab.detail_loading = false;
                        match result {
                            Ok(detail) => {
                                if matches!(
                                    tab.selection,
                                    Some(Selection::Commit(_) | Selection::Stash(_))
                                ) {
                                    // Annotated tags resolve to their commit, not the tag object.
                                    let oid = detail.commit.oid.clone();
                                    tab.selection = Some(
                                        if matches!(tab.selection, Some(Selection::Stash(_))) {
                                            Selection::Stash(oid.clone())
                                        } else {
                                            Selection::Commit(oid.clone())
                                        },
                                    );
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
                                let commits = tab
                                    .repo
                                    .as_ref()
                                    .map(|repo| with_working_row(repo, commits.clone()))
                                    .unwrap_or(commits);
                                tab.graph =
                                    graph::layout(&commits).into_iter().map(Rc::new).collect();
                                tab.history_query = None;
                                tab.message_width = None;
                                if let Some(repo) = tab.repo.as_mut() {
                                    repo.commits = commits;
                                }
                                if let Some(Selection::Commit(oid) | Selection::Stash(oid)) =
                                    tab.selection.clone()
                                {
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
                                tab.lines = p.lines;
                                tab.hunk_actions = p.hunk_actions;
                                tab.working_patch = p.staging.map(Rc::new);
                                tab.widest_line = diff::widest_line(&tab.lines);
                                tab.split_rows = diff::split_rows(&tab.lines);
                                tab.split_scroll.reset(tab.split_rows.len());
                                if let Some(offset) = tab.restore_split_scroll.take() {
                                    tab.split_scroll.scroll_to(offset);
                                }
                            }
                            Err(e) => self.notice = Some((e, true)),
                        }
                    }
                }
                Message::Operated(id, op, result) => {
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
                                let staging = op.is_staging();
                                if staging && tab.show_diff {
                                    tab.restore_file = tab
                                        .detail
                                        .as_ref()
                                        .and_then(|d| d.files.get(tab.file))
                                        .map(|f| (f.path.clone(), tab.staged));
                                }
                                if !staging {
                                    self.notice = Some((match op {
                                        Operation::Undo(_) => "コミットを取り消しました。変更内容はステージに残っています。",
                                        Operation::Redo(_) => "コミットを復元しました。",
                                        Operation::UpdateLocalFromRemote(_) | Operation::DeleteBranch { .. } | Operation::Worktree { .. } => &output,
                                        _ => "完了しました",
                                    }.into(), false));
                                }
                                if let Operation::Commit(message) = &op {
                                    tab.commit_input.update(cx, |input, cx| {
                                        if input.content.as_ref() == message {
                                            input.reset();
                                        }
                                        cx.notify();
                                    });
                                    tab.selection = None;
                                    tab.detail = None;
                                    tab.lines.clear();
                                }
                                if matches!(op, Operation::AmendMessage { .. }) {
                                    tab.message_editor = None;
                                    tab.selection = None;
                                    tab.detail = None;
                                    tab.lines.clear();
                                }
                                if matches!(op, Operation::UpdateLocalFromRemote(_)) {
                                    tab.selection = None;
                                    tab.detail = None;
                                    tab.lines.clear();
                                }
                            }
                            Err(e) => self.notice = Some((e, true)),
                        };
                        self.reload(id, cx);
                        if let Operation::Worktree { target, .. } = &op {
                            let affected: Vec<_> = self
                                .tabs
                                .iter()
                                .filter(|tab| {
                                    tab.id != id
                                        && tab.repo.as_ref().is_some_and(|repo| {
                                            repo.worktrees.iter().any(|tree| {
                                                git::same_path(&tree.path, &target.path)
                                            })
                                        })
                                })
                                .map(|tab| tab.id)
                                .collect();
                            for other in affected {
                                if let Some(tab) = self.tabs.iter_mut().find(|tab| tab.id == other)
                                {
                                    tab.undo = None;
                                    tab.redo = None;
                                }
                                self.reload(other, cx);
                            }
                        }
                    }
                }
            }
            cx.notify();
        }
        self.refresh_pending_tabs(cx);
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
        self.git_action_menu = None;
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
        self.git_action_menu = None;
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
            tab.commit_input.update(cx, |_, cx| cx.notify());
            if let Some(editor) = &tab.message_editor {
                editor.input.update(cx, |_, cx| cx.notify());
            }
        }
        self.search.update(cx, |_, cx| cx.notify());
        self.save();
        cx.notify();
    }

    fn settings(&self, cx: &mut Context<Self>) -> AnyElement {
        let font_size = self.session.appearance.font_size();
        let update_settings: Option<AnyElement> = {
            #[cfg(feature = "sparkle")]
            {
                let enabled = crate::updater::automatic();
                Some(
                    row()
                        .justify_between()
                        .child("アップデートを自動で確認")
                        .child(
                            button(
                                "automatic-updates",
                                if enabled { "オン" } else { "オフ" },
                                "",
                            )
                            .on_click(cx.listener(
                                move |_, _, _, cx| {
                                    crate::updater::set_automatic(!enabled);
                                    cx.notify();
                                },
                            )),
                        )
                        .into_any_element(),
                )
            }
            #[cfg(not(feature = "sparkle"))]
            {
                None
            }
        };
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
                        .child(muted("文字サイズに合わせて、文字と行間が画面全体にすぐ反映されます。")))
                    .child(column().gap(rems(14. / 16.))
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
                    .children(update_settings)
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
        self.git_action_menu = None;
        if self.tabs.iter().any(|t| t.id == id && t.busy) {
            self.notice = Some(("Git操作が終わってからタブを閉じてください".into(), false));
            cx.notify();
            return;
        }
        let index = self.tabs.iter().position(|t| t.id == id).unwrap_or(0);
        if let Some(tab) = self.tabs.iter().find(|tab| tab.id == id) {
            self.session.commit_drafts.remove(&tab.path);
        }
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
            .when_some(self.current().filter(|t| t.repo.as_ref().is_some_and(|r| r.cherry_pick_in_progress)), |s, tab| {
                let id = tab.id;
                let oid = tab.repo.as_ref().unwrap().head.clone();
                s.child(button("cherry-pick-progress", "Cherry-pick中", "git-branch")
                    .text_color(rgb(MINT))
                    .on_click(cx.listener(move |this, event: &ClickEvent, _, cx| {
                        this.open_git_actions(id, "進行中のCherry-pick".into(), oid.clone(), None, event.position(), cx);
                    })))
            })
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
            .child(row().items_start().gap(rems(48. / 16.)).child(column().flex_1().min_w_0().gap(rems(1.))
                .child(row().justify_between().child(div().text_size(rems(1.)).font_weight(FontWeight::MEDIUM).child("最近のリポジトリ")).child(muted(format!("{}件",recent.len()))))
                .when(recent.is_empty(),|s|s.child(column().py(rems(56. / 16.)).gap(rems(1.)).child(icon("folder").size(px(32.)))
                    .child(div().text_size(rems(19. / 16.)).child(if self.query.is_empty(){"最初のリポジトリを開きましょう"}else{"一致するリポジトリがありません"}))
                    .child(muted(if self.query.is_empty(){"ローカルにあるGitリポジトリを選択してください。⌘Oでも開けます。"}else{"検索条件を変えてください。"}))))
                .children(recent.into_iter().enumerate().map(|(i,r)|{
                    let p=r.path.clone();let name=p.file_name().unwrap_or_default().to_string_lossy().to_string();
                    row().id(("recent",i)).h(rems(84. / 16.)).border_b_1().border_color(rgb(LINE)).gap(rems(1.)).px(px(12.)).rounded(px(6.))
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
                let branch_name = entry.path.clone();
                let update_branch = branch_name.clone();
                let click_oid = oid.clone();
                let hint: SharedString = if remote && !folder {
                    format!("{} · ダブルクリックでローカルを更新してCheckout", entry.path).into()
                } else {
                    entry.path.clone().into()
                };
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
                    .on_click(cx.listener(move |this, event: &ClickEvent, _, cx| {
                        if let Some(oid) = &click_oid {
                            if remote && matches!(event, ClickEvent::Mouse(e) if e.up.button == MouseButton::Left && e.up.click_count == 2) {
                                this.operate(id, Operation::UpdateLocalFromRemote(update_branch.clone()), cx);
                            } else {
                                this.jump_to_commit(id, oid.clone(), cx);
                            }
                        } else if let Some(tab) = this.tabs.iter_mut().find(|t| t.id == id) {
                            if !tab.expanded_branches.remove(&key) {
                                tab.expanded_branches.insert(key.clone());
                            }
                            cx.notify();
                        }
                    }))
                    .on_mouse_down(
                        MouseButton::Right,
                        cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                            if let Some(oid) = &oid {
                                cx.stop_propagation();
                                this.jump_to_commit(id, oid.clone(), cx);
                                this.open_git_actions(
                                    id,
                                    branch_name.clone(),
                                    oid.clone(),
                                    Some((branch_name.clone(), remote)),
                                    event.position,
                                    cx,
                                );
                            }
                        }),
                    )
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
                            let name = name.clone();
                            let click_oid = oid.clone();
                            button(("tag", i), &name, "tag")
                                .ml(px(10.))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.jump_to_commit(id, click_oid.clone(), cx)
                                }))
                                .on_mouse_down(
                                    MouseButton::Right,
                                    cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                                        cx.stop_propagation();
                                        this.jump_to_commit(id, oid.clone(), cx);
                                        this.open_git_actions(
                                            id,
                                            name.clone(),
                                            oid.clone(),
                                            None,
                                            event.position,
                                            cx,
                                        );
                                    }),
                                )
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
                                .when(
                                    tab.selection == Some(Selection::Stash(stash.oid.clone())),
                                    |s| s.bg(rgb(SELECT)),
                                )
                                .child(
                                    column()
                                        .min_w_0()
                                        .gap(rems(3. / 16.))
                                        .child(div().truncate().child(stash.subject.clone()))
                                        .child(muted(stash.name.clone())),
                                )
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.jump_to_commit(id, oid.clone(), cx)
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
                            let target = wt.clone();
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
                                        .when(wt.locked || wt.prunable, |s| {
                                            s.child(
                                                muted(if wt.locked {
                                                    "ロック中"
                                                } else {
                                                    "フォルダなし"
                                                })
                                                .text_size(rems(10. / 16.)),
                                            )
                                        })
                                        .child(muted(wt.branch.clone()).truncate())
                                        .child(
                                            muted(shorten_path(&path))
                                                .text_size(rems(10. / 16.))
                                                .truncate(),
                                        ),
                                )
                                .on_click(cx.listener(move |this, event: &ClickEvent, _, cx| {
                                    if !matches!(event, ClickEvent::Mouse(e) if e.up.button == MouseButton::Left && e.up.click_count == 2) { return; }
                                    if path.is_dir() { this.open(path.clone(), cx); }
                                    else { this.notice = Some(("Worktreeのフォルダがありません。右クリックから登録を削除できます".into(), true)); cx.notify(); }
                                }))
                                .on_mouse_down(
                                    MouseButton::Right,
                                    cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                                        cx.stop_propagation();
                                        this.open_worktree_actions(
                                            id,
                                            target.clone(),
                                            event.position,
                                            cx,
                                        );
                                        window.focus(&this.focus);
                                    }),
                                )
                        }))
                    }),
            )
            .into_any_element()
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
    fn history_row(&self, index: usize, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let tab = self.current().unwrap();
        let repo = tab.repo.as_ref().unwrap();
        let commit = &repo.commits[index];
        let g = tab.graph[index].clone();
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
        let worktrees: Vec<_> = repo
            .worktrees
            .iter()
            .filter(|tree| !tree.prunable && tree.head == commit.oid)
            .cloned()
            .collect();
        let has_worktrees = !worktrees.is_empty();
        let mut label = commit.stash.clone().unwrap_or_else(|| {
            commit
                .refs
                .iter()
                .find(|s| s.starts_with("HEAD"))
                .or(commit.refs.first())
                .cloned()
                .unwrap_or_default()
                .replace("HEAD -> ", "")
        });
        if label.is_empty()
            && let Some(tree) = worktrees.first()
        {
            label = format!(
                "Worktree: {}",
                tree.path.file_name().unwrap_or_default().to_string_lossy()
            );
        }
        let label_branch = repo
            .branches
            .iter()
            .find(|b| b.name == label)
            .map(|b| (b.name.clone(), b.remote));
        let branches_at_commit = |remote| {
            repo.branches
                .iter()
                .filter(|branch| branch.oid == commit.oid && branch.remote == remote)
                .map(|branch| branch.name.as_str())
                .collect::<Vec<_>>()
                .join("\n")
        };
        let local_names = branches_at_commit(false);
        let remote_names = branches_at_commit(true);
        let has_local = !local_names.is_empty();
        let has_remote = !remote_names.is_empty();
        let local_hint: SharedString = format!("ローカルブランチ\n{local_names}").into();
        let remote_hint: SharedString = format!("リモートブランチ\n{remote_names}").into();
        let label_oid = oid.clone();
        let label_title = label.clone();
        let update_branch = label_branch.clone();
        let click_selection = selection.clone();
        let label_selection = selection.clone();
        let update_selection = selection.clone();
        let commit_title = commit.subject.clone();
        let graph_width = tab.graph_width();
        let has_label = !label.is_empty();
        let is_tag = label.starts_with("tag: ");
        let expanded = self.hovered_graph_ref == Some((id, index));
        let label_max_width = (f32::from(tab.history_x.bounds().size.width) - 24.).max(142.);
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
            .on_click(cx.listener(move |this, _, _, cx| {
                this.choose(id, click_selection.clone(), cx)
            }))
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                    cx.stop_propagation();
                    this.choose(id, selection.clone(), cx);
                    if working { return; }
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
                                                bounds.top() + px(row_height / 2. - 0.5),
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
                            .top(px((row_height - 22. * scale) / 2.))
                            .h(rems(22. / 16.))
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
                            .on_click(cx.listener(move |this, event: &ClickEvent, _, cx| {
                                cx.stop_propagation();
                                if let Some((name, true)) = &update_branch
                                    && matches!(event, ClickEvent::Mouse(e) if e.up.button == MouseButton::Left && e.up.click_count == 2)
                                {
                                    this.operate(id, Operation::UpdateLocalFromRemote(name.clone()), cx);
                                } else {
                                    this.choose(id, update_selection.clone(), cx);
                                }
                            }))
                            .on_mouse_down(
                                MouseButton::Right,
                                cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                                    cx.stop_propagation();
                                    this.choose(id, label_selection.clone(), cx);
                                    this.open_graph_git_actions(
                                        id,
                                        label_title.clone(),
                                        label_oid.clone(),
                                        label_branch.clone(),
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
                            .child(
                                div()
                                    .truncate()
                                    .flex_1()
                                    .text_size(rems(11. / 16.))
                                    .child(label),
                            )
                            .when(has_local, |s| {
                                s.child(
                                    div()
                                        .id(("graph-local-icon", index))
                                        .flex_none()
                                        .child(icon("git-branch").size(px(11.)))
                                        .tooltip(move |_, cx| cx.new(|_| ToolbarHint(local_hint.clone())).into()),
                                )
                            })
                            .when(has_remote, |s| {
                                s.child(
                                    div()
                                        .id(("graph-remote-icon", index))
                                        .flex_none()
                                        .child(icon("cloud").size(px(11.)))
                                        .tooltip(move |_, cx| cx.new(|_| ToolbarHint(remote_hint.clone())).into()),
                                )
                            })
                            .when(!has_local && !has_remote && (!has_worktrees || is_stash || is_tag), |s| {
                                s.child(icon(if is_stash { "archive" } else if is_tag { "tag" } else { "git-branch" }).size(px(11.)))
                            })
                            .when(has_worktrees, |s| {
                                let hint = worktrees.clone();
                                let click_targets = worktrees.clone();
                                let right_targets = worktrees.clone();
                                let click_oid = commit.oid.clone();
                                let right_oid = commit.oid.clone();
                                s.child(row().id(("graph-worktree", index)).flex_none().gap(px(2.)).cursor_pointer()
                                    .child(icon("monitor").size(px(12.)))
                                    .when(worktrees.len() > 1, |s| s.child(div().text_size(rems(9. / 16.)).child(worktrees.len().to_string())))
                                    .tooltip(move |_, cx| cx.new(|_| WorktreeHint(hint.clone())).into())
                                    .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                                        cx.stop_propagation();
                                        if click_targets.len() == 1 { this.open_worktree_actions(id, click_targets[0].clone(), event.position(), cx); }
                                        else { this.open_graph_git_actions(id, "Worktree".into(), click_oid.clone(), None, event.position(), cx); }
                                        window.focus(&this.focus);
                                    }))
                                    .on_mouse_down(MouseButton::Right, cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                                        cx.stop_propagation();
                                        if right_targets.len() == 1 { this.open_worktree_actions(id, right_targets[0].clone(), event.position, cx); }
                                        else { this.open_graph_git_actions(id, "Worktree".into(), right_oid.clone(), None, event.position, cx); }
                                        window.focus(&this.focus);
                                    })))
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
                                    .when(is_stash, |s| s.child(icon("archive").size(px(12.)).text_color(rgb(color))))
                                    .when(!merge && !is_stash && !working, |s| s.child(initials(&commit.author))),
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
                    .child(if working { format!("// WIP    Unstaged {}   ·   Staged {}", repo.changes.iter().filter(|f| f.unstaged).count(), repo.changes.iter().filter(|f| f.staged).count()) } else { commit.subject.clone() }),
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
                        cx.processor(|this, index, _, cx| {
                            let tab = this.current().unwrap();
                            match tab.split_rows[index] {
                                SplitRow::Meta(i) => {
                                    this.diff_hunk_header(tab, i, cx).into_any_element()
                                }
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
                        cx.processor(|this, range: std::ops::Range<usize>, window, cx| {
                            let tab = this.current().unwrap();
                            let viewport_width = f32::from(window.viewport_size().width)
                                - this.panel_widths(window).inspector;
                            let offset = tab.diff_scroll.0.borrow().base_handle.offset().x;
                            range
                                .map(|i| {
                                    let l = &tab.lines[i];
                                    if l.kind == '@' {
                                        // Keep the operation in view while long code lines scroll.
                                        return this
                                            .diff_hunk_header(tab, i, cx)
                                            .relative()
                                            .left(-offset)
                                            .w(px(viewport_width.max(0.)))
                                            .into_any_element();
                                    }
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
                                        .into_any_element()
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
    fn begin_message_edit(&mut self, id: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(tab) = self
            .tabs
            .iter_mut()
            .find(|tab| tab.id == id && !tab.busy && !tab.loading)
        else {
            return;
        };
        let (Some(repo), Some(detail)) = (&tab.repo, &tab.detail) else {
            return;
        };
        if tab.selection != Some(Selection::Commit(repo.head.clone()))
            || detail.commit.oid != repo.head
        {
            return;
        }
        let input = cx.new(|cx| {
            let mut input = TextInput::new("件名と本文を入力…", cx).multiline();
            input.set_content(&detail.message);
            input
        });
        cx.observe(&input, |_, _, cx| cx.notify()).detach();
        window.focus(&input.focus_handle(cx));
        tab.message_editor = Some(MessageEditor {
            oid: repo.head.clone(),
            branch: repo.branch.clone(),
            original: detail.message.clone(),
            input,
        });
        cx.notify();
    }

    fn message_content(&self, tab: &Tab, detail: &Detail, cx: &mut Context<Self>) -> AnyElement {
        let id = tab.id;
        let commit = &detail.commit;
        if let Some(editor) = tab
            .message_editor
            .as_ref()
            .filter(|editor| editor.oid == commit.oid)
        {
            let text = editor.input.read(cx).content.to_string();
            let ready = !tab.busy
                && !tab.loading
                && tab
                    .repo
                    .as_ref()
                    .is_some_and(|repo| repo.head == editor.oid && repo.branch == editor.branch)
                && !text.trim().is_empty()
                && !text.lines().next().unwrap_or_default().trim().is_empty()
                && text != editor.original;
            let op = Operation::AmendMessage {
                expected_head: editor.oid.clone(),
                expected_branch: editor.branch.clone(),
                message: text.clone(),
            };
            return column().gap(rems(10. / 16.))
                .child(muted("コミットメッセージを編集"))
                .child(div().p(px(8.)).bg(rgb(BG)).border_1().border_color(rgb(MINT)).rounded(px(6.))
                    .child(if tab.busy { div().whitespace_normal().child(text).into_any_element() } else { editor.input.clone().into_any_element() }))
                .child(muted("保存するとコミットIDが変わります。ステージ済みの変更は含めません。署名はGit設定に従います。"))
                .child(row().gap(rems(6. / 16.))
                    .child(primary("save-message", "メッセージを更新").opacity(if ready { 1. } else { 0.4 })
                        .on_click(cx.listener(move |this, _, window, cx| {
                            if ready { window.focus(&this.focus); this.operate(id, op.clone(), cx); }
                        })))
                    .child(button("cancel-message", "キャンセル", "x").opacity(if tab.busy { 0.4 } else { 1. })
                        .on_click(cx.listener(move |this, _, window, cx| {
                            if let Some(tab) = this.tabs.iter_mut().find(|tab| tab.id == id && !tab.busy) { tab.message_editor = None; window.focus(&this.focus); cx.notify(); }
                        }))))
                .into_any_element();
        }
        column()
            .gap(rems(12. / 16.))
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
            .into_any_element()
    }

    fn file_view_switch(&self, cx: &mut Context<Self>) -> Div {
        row()
            .flex_none()
            .gap(rems(2. / 16.))
            .p(px(2.))
            .rounded(px(5.))
            .bg(rgb(BG))
            .children(
                [(FileView::List, "リスト"), (FileView::Tree, "ツリー")]
                    .into_iter()
                    .map(|(view, label)| {
                        row()
                            .id(label)
                            .tab_index(0)
                            .h(rems(24. / 16.))
                            .px(px(7.))
                            .rounded(px(4.))
                            .border_1()
                            .border_color(gpui::transparent_black())
                            .focus(|s| s.border_color(rgb(MINT)))
                            .text_size(rems(11. / 16.))
                            .text_color(rgb(SECOND))
                            .cursor_pointer()
                            .hover(|s| s.bg(rgb(CONTROL)))
                            .when(self.session.file_view == view, |s| {
                                s.bg(rgb(SELECT)).text_color(rgb(MINT))
                            })
                            .child(label)
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.session.file_view = view;
                                this.save();
                                cx.notify();
                            }))
                    }),
            )
    }

    fn file_rows(
        &self,
        tab: &Tab,
        detail: &Detail,
        group: FileGroup,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let id = tab.id;
        let tree = self.session.file_view == FileView::Tree;
        let enabled = !tab.busy && !tab.loading;
        let selected = tab.show_diff && group.staged().is_none_or(|staged| staged == tab.staged);
        file_tree::entries(
            &detail.files,
            group,
            self.session.file_view,
            &tab.collapsed_files,
        )
        .into_iter()
        .map(|entry| {
            let hint: SharedString = entry.path.clone().into();
            let base = row()
                .min_h(rems(32. / 16.))
                .pl(px(7. + entry.depth.min(6) as f32 * 10.))
                .pr(px(7.))
                .gap(rems(6. / 16.))
                .rounded(px(5.));
            let Some(index) = entry.file else {
                let key = (group, entry.path.clone());
                let closed = tab.collapsed_files.contains(&key);
                let contains_selected = selected
                    && detail
                        .files
                        .get(tab.file)
                        .is_some_and(|f| f.path.starts_with(&format!("{}/", entry.path)));
                return base
                    .id(SharedString::from(format!(
                        "file-folder-{id}-{}-{}",
                        group.key(),
                        entry.path
                    )))
                    .tab_index(0)
                    .border_1()
                    .border_color(gpui::transparent_black())
                    .focus(|s| s.border_color(rgb(MINT)))
                    .cursor_pointer()
                    .hover(|s| s.bg(rgb(CONTROL)))
                    .text_color(rgb(SECOND))
                    .when(closed && contains_selected, |s| s.text_color(rgb(MINT)))
                    .tooltip(move |_, cx| cx.new(|_| ToolbarHint(hint.clone())).into())
                    .child(
                        div()
                            .w(px(10.))
                            .flex_none()
                            .child(if closed { "›" } else { "⌄" }),
                    )
                    .child(icon("folder").size(px(13.)))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_size(rems(12. / 16.))
                            .child(entry.name),
                    )
                    .child(muted(entry.count.to_string()).text_size(rems(10. / 16.)))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if let Some(tab) = this.tabs.iter_mut().find(|t| t.id == id)
                            && !tab.collapsed_files.remove(&key)
                        {
                            tab.collapsed_files.insert(key.clone());
                        }
                        cx.notify();
                    }))
                    .into_any_element();
            };
            let file = &detail.files[index];
            let path = file.path.clone();
            base.id(SharedString::from(format!(
                "inspector-file-{id}-{}-{index}",
                group.key()
            )))
            .tab_index(0)
            .border_1()
            .border_color(gpui::transparent_black())
            .focus(|s| s.border_color(rgb(MINT)))
            .cursor_pointer()
            .when(selected && tab.file == index, |s| s.bg(rgb(SELECT)))
            .hover(|s| s.bg(rgb(CONTROL)))
            .tooltip(move |_, cx| cx.new(|_| ToolbarHint(hint.clone())).into())
            .when(tree, |s| s.child(div().w(px(10.)).flex_none()))
            .child(icon("file").size(px(13.)))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_size(rems(12. / 16.))
                    .child(entry.name),
            )
            .when_some(group.staged(), |s, staged| {
                s.child(
                    button(
                        SharedString::from(format!("stage-file-{}-{index}", group.key())),
                        if staged { "解除" } else { "ステージ" },
                        if staged { "x" } else { "plus" },
                    )
                    .flex_none()
                    .text_size(rems(10. / 16.))
                    .when(!enabled, |s| s.opacity(0.4).cursor_default().tab_index(-1))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        if enabled {
                            this.operate(
                                id,
                                if staged {
                                    Operation::Unstage(path.clone())
                                } else {
                                    Operation::Stage(path.clone())
                                },
                                cx,
                            );
                        }
                    })),
                )
            })
            .when(group == FileGroup::Commit, |s| {
                s.child(
                    div()
                        .text_size(rems(10. / 16.))
                        .text_color(rgb(0xa8dcb7))
                        .child(format!("+{}", file.added)),
                )
                .child(
                    div()
                        .text_size(rems(10. / 16.))
                        .text_color(rgb(0xee9a98))
                        .child(format!("−{}", file.deleted)),
                )
            })
            .on_click(cx.listener(move |this, _, _, cx| {
                if enabled {
                    this.choose_file(id, index, group.staged().unwrap_or(false), cx);
                }
            }))
            .into_any_element()
        })
        .collect()
    }

    fn working_inspector(
        &self,
        tab: &Tab,
        detail: &Detail,
        width: f32,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let id = tab.id;
        let enabled = !tab.busy && !tab.loading;
        let can_commit = enabled
            && detail.files.iter().any(|f| f.staged)
            && !detail.files.iter().any(|f| f.conflicted())
            && !tab.commit_input.read(cx).content.trim().is_empty();
        let input = tab.commit_input.clone();
        column()
            .w(px(width))
            .flex_none()
            .h_full()
            .min_h_0()
            .bg(rgb(PANEL))
            .border_l_1()
            .border_color(rgb(LINE))
            .child(
                column()
                    .flex_none()
                    .p(px(16.))
                    .gap(rems(8. / 16.))
                    .child(
                        row()
                            .justify_between()
                            .child(
                                div()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child("作業中の変更"),
                            )
                            .child(muted(format!("{} files", detail.files.len()))),
                    )
                    .child(
                        div()
                            .text_size(rems(11. / 16.))
                            .text_color(rgb(SECOND))
                            .child("コミットメッセージ"),
                    )
                    .child(
                        div()
                            .id("commit-draft-scroll")
                            .max_h(rems(132. / 16.))
                            .overflow_y_scroll()
                            .p(px(8.))
                            .bg(rgb(BG))
                            .border_1()
                            .border_color(rgb(LINE))
                            .rounded(px(6.))
                            .child(input.clone()),
                    )
                    .child(
                        primary(
                            "commit-staged",
                            if tab.busy {
                                "Gitを実行中…"
                            } else {
                                "ステージした変更をコミット"
                            },
                        )
                        .opacity(if can_commit { 1. } else { 0.4 })
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if can_commit {
                                this.operate(
                                    id,
                                    Operation::Commit(input.read(cx).content.to_string()),
                                    cx,
                                );
                            }
                        })),
                    ),
            )
            .child(
                row()
                    .flex_none()
                    .px(px(12.))
                    .py(rems(4. / 16.))
                    .justify_end()
                    .child(self.file_view_switch(cx)),
            )
            .child(
                column()
                    .id(("working-files", id))
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .px(px(12.))
                    .pb(px(16.))
                    .gap(rems(12. / 16.))
                    .children([false, true].into_iter().map(|staged| {
                        let count = detail
                            .files
                            .iter()
                            .filter(|f| if staged { f.staged } else { f.unstaged })
                            .count();
                        let can_apply_all = enabled && count > 0;
                        column()
                            .gap(rems(4. / 16.))
                            .child(
                                row()
                                    .py(rems(6. / 16.))
                                    .flex_wrap()
                                    .border_b_1()
                                    .border_color(rgb(LINE))
                                    .gap(rems(6. / 16.))
                                    .child(
                                        row()
                                            .flex_1()
                                            .min_w(rems(110. / 16.))
                                            .gap(rems(6. / 16.))
                                            .child(icon(if staged {
                                                "circle-check"
                                            } else {
                                                "file-code"
                                            }))
                                            .child(
                                                div().font_weight(FontWeight::SEMIBOLD).child(
                                                    if staged { "Staged" } else { "Unstaged" },
                                                ),
                                            )
                                            .child(muted(count.to_string())),
                                    )
                                    .child(
                                        button(
                                            if staged {
                                                "unstage-all-files"
                                            } else {
                                                "stage-all-files"
                                            },
                                            if staged {
                                                "すべて解除"
                                            } else {
                                                "すべてステージ"
                                            },
                                            if staged { "x" } else { "plus" },
                                        )
                                        .flex_none()
                                        .text_size(rems(10. / 16.))
                                        .when(!can_apply_all, |s| {
                                            s.opacity(0.4).cursor_default().tab_index(-1)
                                        })
                                        .when(
                                            can_apply_all,
                                            |s| {
                                                s.on_click(cx.listener(move |this, _, _, cx| {
                                                    this.operate(
                                                        id,
                                                        if staged {
                                                            Operation::UnstageAll
                                                        } else {
                                                            Operation::StageAll
                                                        },
                                                        cx,
                                                    );
                                                }))
                                            },
                                        ),
                                    ),
                            )
                            .when(count == 0, |s| {
                                s.child(muted("変更はありません").px(px(8.)).py(rems(6. / 16.)))
                            })
                            .children(self.file_rows(
                                tab,
                                detail,
                                if staged {
                                    FileGroup::Staged
                                } else {
                                    FileGroup::Unstaged
                                },
                                cx,
                            ))
                    })),
            )
            .into_any_element()
    }
    fn diff_hunk_header(&self, tab: &Tab, line_index: usize, cx: &mut Context<Self>) -> Div {
        let line = &tab.lines[line_index];
        let Some(hunk) = tab.hunk_actions.get(line_index).copied().flatten() else {
            return diff_meta(line);
        };
        let Some(file) = tab.detail.as_ref().and_then(|d| d.files.get(tab.file)) else {
            return diff_meta(line);
        };
        let Some(patch) = tab.working_patch.as_ref() else {
            return diff_meta(line);
        };
        let (id, staged) = (tab.id, tab.staged);
        let enabled = !tab.busy && !tab.loading && !tab.patch_loading;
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
        if working {
            return self.working_inspector(tab, detail, width, cx);
        }
        let commit = &detail.commit;
        let oid = commit.oid.clone();
        let can_edit = !working
            && !stash
            && !tab.busy
            && !tab.loading
            && tab
                .repo
                .as_ref()
                .is_some_and(|repo| repo.head == commit.oid && !repo.cherry_pick_in_progress);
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
                    .when(!working && !stash, |s| {
                        s.child(
                            button("edit-commit-message", "編集", "")
                                .text_size(rems(11. / 16.))
                                .opacity(if can_edit { 1. } else { 0.4 })
                                .tooltip(move |_, cx| {
                                    cx.new(|_| {
                                        ToolbarHint(
                                            if can_edit {
                                                "最新コミットのメッセージを編集"
                                            } else {
                                                "現在の最新コミット（HEAD）のみ編集できます"
                                            }
                                            .into(),
                                        )
                                    })
                                    .into()
                                })
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    if can_edit {
                                        this.begin_message_edit(id, window, cx);
                                    }
                                })),
                        )
                    })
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
                            row()
                                .gap(rems(6. / 16.))
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .truncate()
                                        .child(format!("{}  <{}>", commit.author, commit.email)),
                                )
                                .when_some(detail.signature.as_ref(), |s, signature| {
                                    s.child(signature_badge(signature))
                                }),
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
                .child(self.message_content(tab, detail, cx))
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
                            .gap(rems(6. / 16.))
                            .child(
                                div()
                                    .text_size(rems(12. / 16.))
                                    .font_weight(FontWeight::MEDIUM)
                                    .child("変更ファイル"),
                            )
                            .child(muted(detail.files.len().to_string()).text_size(rems(10. / 16.)))
                            .child(div().flex_1())
                            .child(self.file_view_switch(cx)),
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
                    .children(self.file_rows(tab, detail, FileGroup::Commit, cx)),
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
    fn open_worktree_actions(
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
            confirmation: None,
            worktree: Some(target),
        });
        cx.notify();
    }

    fn worktree_actions(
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
                    .child(div().font_weight(FontWeight::SEMIBOLD).text_size(rems(1.)).child(if remove { "Worktreeを削除しますか？" } else { "ブランチを解放しますか？" }))
                    .child(div().child(target.path.display().to_string()))
                    .child(muted(format!("{} · {}", target.branch, &target.head[..target.head.len().min(7)])))
                    .child(div().child(if remove {
                        if target.prunable { "フォルダが存在しないWorktreeの登録を削除します。ブランチは残ります。" }
                        else { "このWorktreeのフォルダを削除します。ブランチは残ります。変更や未追跡ファイルがある場合は削除しません。" }
                    } else { "このWorktreeをdetached HEADにして、ブランチを解放します。同じコミットに留まり、作業中のファイルやステージは保持します。" }))
                    .child(row().justify_end().gap(rems(8. / 16.))
                        .child(button("cancel-worktree-action", "キャンセル", "x").on_click(cx.listener(|this, _, window, cx| {
                            this.git_action_menu = None; window.focus(&this.focus); cx.notify();
                        })))
                        .child(button("confirm-worktree-action", if remove { "削除する" } else { "ブランチを解放" }, if remove { "x" } else { "git-branch" })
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
            "ブランチを解放（detached HEAD）",
            "git-branch",
            WorktreeAction::Detach,
            ready && exists && !target.branch.is_empty() && target.branch != "detached HEAD",
        )];
        if target.locked {
            actions.push((
                "ロックを解除",
                "lock-open",
                WorktreeAction::Unlock,
                ready && !target.main,
            ));
        } else {
            actions.push((
                "Worktreeをロック",
                "lock",
                WorktreeAction::Lock,
                ready && exists && !target.main,
            ));
        }
        actions.push((
            if target.main {
                "Worktreeを削除（メインは削除不可）"
            } else if opened.is_some() {
                "Worktreeを削除（先にタブを閉じてください）"
            } else if target.locked {
                "Worktreeを削除（ロック中）"
            } else if target.prunable {
                "存在しないWorktreeの登録を削除"
            } else {
                "Worktreeを削除"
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
                                "Worktree · メイン"
                            } else if target.locked {
                                "Worktree · ロック中"
                            } else if target.prunable {
                                "Worktree · フォルダなし"
                            } else {
                                "Worktree"
                            }))
                            .child(
                                div()
                                    .font_weight(FontWeight::MEDIUM)
                                    .child(target.branch.clone()),
                            )
                            .child(muted(target.path.display().to_string())),
                    )
                    .child(div().h(px(1.)).bg(rgb(LINE)))
                    .child(
                        button("open-worktree", "このWorktreeを開く", "folder")
                            .when(!exists, |s| s.opacity(0.4).cursor_default().tab_index(-1))
                            .on_click(cx.listener(move |this, _, window, cx| {
                                if exists {
                                    this.open(target_open.path.clone(), cx);
                                    window.focus(&this.focus);
                                }
                            })),
                    )
                    .child(
                        button("reveal-worktree-head", "グラフで表示", "git-branch")
                            .when(oid.is_empty(), |s| {
                                s.opacity(0.4).cursor_default().tab_index(-1)
                            })
                            .on_click(cx.listener(move |this, _, window, cx| {
                                if !oid.is_empty() {
                                    this.git_action_menu = None;
                                    this.jump_to_commit(id, oid.clone(), cx);
                                    window.focus(&this.focus);
                                }
                            })),
                    )
                    .child(
                        button("reveal-worktree", "Finderで表示", "folder")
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
                        button("copy-worktree-path", "パスをコピー", "copy").on_click(cx.listener(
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
                        button("close-worktree-actions", "閉じる", "x").on_click(cx.listener(
                            |this, _, window, cx| {
                                this.git_action_menu = None;
                                window.focus(&this.focus);
                                cx.notify();
                            },
                        )),
                    ),
            )
            .into_any_element()
    }

    fn open_git_actions(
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
            branch,
            confirmation: None,
            worktree: None,
        });
        cx.notify();
    }

    fn open_graph_git_actions(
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

    fn delete_branch_confirmation(
        &self,
        menu: &GitActionMenu,
        op: &Operation,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let Operation::DeleteBranch {
            name,
            remote,
            expected_oid,
        } = op
        else {
            return div().into_any_element();
        };
        let id = menu.tab_id;
        let op = op.clone();
        let ready = self
            .tabs
            .iter()
            .find(|tab| tab.id == id)
            .is_some_and(|tab| !tab.busy && !tab.loading);
        div().id("delete-branch-overlay").absolute().inset_0().occlude()
            .flex().items_center().justify_center().bg(rgba(0x00000080))
            .on_click(cx.listener(|this, _, window, cx| { this.git_action_menu = None; window.focus(&this.focus); cx.notify(); }))
            .child(column().id("delete-branch-confirmation").w(px(460.)).max_w_full().max_h_full().overflow_y_scroll()
                .p(px(24.)).gap(rems(1.)).bg(rgb(PANEL)).border_1().border_color(rgb(LINE)).rounded(px(10.)).shadow_lg().occlude()
                .on_click(|_, _, cx| cx.stop_propagation())
                .child(div().font_weight(FontWeight::SEMIBOLD).text_size(rems(1.)).child(if *remote { "リモートブランチを削除しますか？" } else { "ローカルブランチを削除しますか？" }))
                .child(row().gap(rems(8. / 16.)).child(icon(if *remote { "cloud" } else { "git-branch" }))
                    .child(div().min_w_0().child(name.clone())))
                .child(muted(format!("コミット {}", &expected_oid[..expected_oid.len().min(7)])))
                .child(div().child(if *remote {
                    "サーバー上のブランチを削除します。このリモートを利用する他の人にも反映されます。ローカルブランチは残ります。"
                } else {
                    "ローカルブランチを削除します。リモートブランチは残ります。未マージのブランチや、Worktreeで使用中のブランチは削除できません。"
                }))
                .child(row().justify_end().gap(rems(8. / 16.))
                    .child(button("cancel-delete-branch", "キャンセル", "x").on_click(cx.listener(|this, _, window, cx| {
                        this.git_action_menu = None; window.focus(&this.focus); cx.notify();
                    })))
                    .child(button("confirm-delete-branch", "削除する", "x").text_color(rgb(0xff9292))
                        .when(!ready, |s| s.opacity(0.4).cursor_default().tab_index(-1))
                        .on_click(cx.listener(move |this, _, window, cx| {
                            cx.stop_propagation();
                            window.focus(&this.focus);
                            if ready { this.operate(id, op.clone(), cx); }
                        }))))
            ).into_any_element()
    }

    fn git_actions(
        &self,
        menu: &GitActionMenu,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        if let Some(target) = &menu.worktree {
            return self.worktree_actions(menu, target, window, cx);
        }
        if let Some(op) = &menu.confirmation {
            return self.delete_branch_confirmation(menu, op, cx);
        }
        let Some(tab) = self.current().filter(|tab| tab.id == menu.tab_id) else {
            return div().into_any_element();
        };
        let Some(repo) = &tab.repo else {
            return div().into_any_element();
        };
        let ready = !tab.busy && !tab.loading;
        let progress = repo.cherry_pick_in_progress;
        let stash = repo.stashes.iter().find(|stash| stash.oid == menu.oid);
        let merge = repo
            .commits
            .iter()
            .find(|c| c.oid == menu.oid)
            .is_some_and(|c| c.parents.len() > 1);
        let (checkout_label, checkout, current) = match &menu.branch {
            Some((name, true)) => (
                "Checkout（追跡ブランチを作成）",
                Operation::CheckoutRemote(name.clone()),
                false,
            ),
            Some((name, false)) => (
                "Checkout",
                Operation::Checkout(name.clone()),
                name == &repo.branch,
            ),
            None => (
                "Checkout（detached HEAD）",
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
                    "Cherry-pick（マージコミットは対象外）"
                } else {
                    "Cherry-pick → 現在のHEAD"
                },
                "copy",
                Operation::CherryPick(menu.oid.clone()),
                ready && !progress && !merge && menu.oid != repo.head,
            ),
        ];
        if let Some((name, true)) = &menu.branch {
            actions.insert(
                1,
                (
                    "ローカルを更新してCheckout",
                    "arrow-down",
                    Operation::UpdateLocalFromRemote(name.clone()),
                    ready && !progress,
                ),
            );
        }
        if progress {
            actions.push((
                "Cherry-pickを続行",
                "circle-check",
                Operation::ContinueCherryPick,
                ready,
            ));
            actions.push(("Cherry-pickを中断", "x", Operation::AbortCherryPick, ready));
        }
        if stash.is_some() {
            actions = vec![(
                "Stashを適用",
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
                    name: name.clone(),
                    remote: *remote,
                    expected_oid: branch.oid.clone(),
                };
                Some(
                    button(
                        SharedString::from(format!("delete-branch-{remote}-{name}")),
                        &format!(
                            "{}を削除: {name}{}",
                            if *remote {
                                "リモート"
                            } else {
                                "ローカル"
                            },
                            if used { "（使用中）" } else { "" }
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
                        if enabled && let Some(menu) = &mut this.git_action_menu {
                            menu.confirmation = Some(op.clone());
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
                let hint: SharedString = format!("{}\n{}", tree.branch, tree.path.display()).into();
                button(
                    ("graph-worktree-action", index),
                    &format!("Worktreeを操作: {}", shorten_path(&tree.path)),
                    "monitor",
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
        let scale = f32::from(window.rem_size()) / 16.;
        let viewport = window.viewport_size();
        let width = 380_f32.min(f32::from(viewport.width) - 24.);
        let x = f32::from(menu.position.x)
            .clamp(12., (f32::from(viewport.width) - width - 12.).max(12.));
        let y = f32::from(menu.position.y).clamp(
            50.,
            (f32::from(viewport.height)
                - ((if progress || menu.branch.as_ref().is_some_and(|(_, remote)| *remote) {
                    300.
                } else {
                    230.
                }) + delete_actions.len() as f32 * 36.
                    + worktree_buttons.len() as f32 * 52.)
                    * scale
                - 12.)
                .max(50.),
        );
        let id = menu.tab_id;
        let oid = menu.oid.clone();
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
                    .child(
                        column()
                            .px(px(10.))
                            .py(rems(8. / 16.))
                            .gap(rems(4. / 16.))
                            .child(muted(if stash.is_some() {
                                "Stash"
                            } else {
                                match menu.branch {
                                    Some((_, true)) => "リモートブランチ",
                                    Some((_, false)) => "ローカルブランチ",
                                    None => "コミット / タグ",
                                }
                            }))
                            .child(
                                div()
                                    .font_weight(FontWeight::MEDIUM)
                                    .child(menu.title.clone()),
                            )
                            .child(muted(format!(
                                "{} · 適用先: {}",
                                &menu.oid[..menu.oid.len().min(7)],
                                repo.branch
                            ))),
                    )
                    .child(div().h(px(1.)).bg(rgb(LINE)))
                    .children(actions.into_iter().enumerate().map(
                        |(index, (label, icon, op, enabled))| {
                            button(("git-action", index), label, icon)
                                .min_h(rems(28. / 16.))
                                .h_auto()
                                .py(rems(4. / 16.))
                                .when(!enabled, |s| s.opacity(0.4).cursor_default().tab_index(-1))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    cx.stop_propagation();
                                    if enabled {
                                        this.operate(id, op.clone(), cx);
                                    }
                                }))
                        },
                    ))
                    .when(!delete_actions.is_empty(), |s| {
                        s.child(div().h(px(1.)).bg(rgb(LINE)))
                    })
                    .children(delete_actions)
                    .when(!worktree_buttons.is_empty(), |s| {
                        s.child(div().h(px(1.)).bg(rgb(LINE)))
                    })
                    .children(worktree_buttons)
                    .child(
                        button("copy-action-oid", "コミットSHAをコピー", "copy").on_click(
                            cx.listener(move |this, _, _, cx| {
                                cx.stop_propagation();
                                cx.write_to_clipboard(ClipboardItem::new_string(oid.clone()));
                                this.git_action_menu = None;
                                cx.notify();
                            }),
                        ),
                    )
                    .child(
                        button("dismiss-git-actions", "閉じる", "x").on_click(cx.listener(
                            |this, _, _, cx| {
                                cx.stop_propagation();
                                this.git_action_menu = None;
                                cx.notify();
                            },
                        )),
                    ),
            )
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
            .top(px(
                44. + 44. * f32::from(self.session.appearance.font_size()) / 13.
            ))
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
                                || commit
                                    .stash
                                    .as_ref()
                                    .is_some_and(|stash| stash.to_lowercase().contains(&query))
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
                } else if this.git_action_menu.take().is_some() {
                    // Keep the selected commit and viewport when closing its menu.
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
            .when_some(self.git_action_menu.as_ref(), |s, menu| {
                s.child(self.git_actions(menu, window, cx))
            })
            .when(self.settings_open, |s| s.child(self.settings(cx)))
    }
}
