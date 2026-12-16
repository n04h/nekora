mod ai_window;
mod context_menu;
mod diff_scrollbar;
mod diff_view;
mod history;
mod markdown_view;
mod repository_events;
mod settings;

use crate::i18n::{LanguagePreference, tr, tr_format};
use crate::{
    branch_tree,
    diff::{self, Mode as DiffMode},
    file_tree::{self, Group as FileGroup, View as FileView},
    git::{self, Detail, Operation, Repository, Selection},
    input::TextInput,
    state::{PanelWidths, SaveOutcome, Session},
    trust::RepositoryIdentity,
};
use async_channel::Sender;
use diff_view::PatchState;
use gpui::prelude::*;
use gpui::*;
use std::{collections::HashSet, path::PathBuf, time::Duration};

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
    History(usize, u64, Result<git::HistoryPage, String>),
    OlderHistory(usize, u64, Result<git::HistoryPage, String>),
    Patch(usize, u64, Result<diff::Preview, String>),
    Operated(
        usize,
        Operation,
        Result<(String, Option<git::CommitEdit>), String>,
    ),
}
enum DetailRequest {
    Select,
    Reload { background: bool },
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum HistoryPageLoad {
    #[default]
    Idle,
    Loading,
    Failed,
}

struct Tab {
    id: usize,
    path: PathBuf,
    identity: Option<RepositoryIdentity>,
    repo: Option<Repository>,
    graph: history::HistoryGraph,
    history_revision: u64,
    older_history_load: HistoryPageLoad,
    history_x: ScrollHandle,
    graph_column_width: Option<f32>,
    expanded_branches: HashSet<(bool, String)>,
    branch_sections: [branch_tree::Section; 2],
    collapsed_files: HashSet<(FileGroup, String)>,
    message_width: Option<(usize, f32)>,
    pending_reveal: bool,
    selection: Option<Selection>,
    detail: Option<Detail>,
    file: usize,
    staged: bool,
    patch: PatchState,
    show_diff: bool,
    diff_mode: DiffMode,
    image_diff_mode: DiffMode,
    markdown_diff_mode: DiffMode,
    split_scroll: ListState,
    generation: u64,
    loading: bool,
    busy: bool,
    undo: Option<git::CommitEdit>,
    redo: Option<git::CommitEdit>,
    detail_loading: bool,
    history_scroll: UniformListScrollHandle,
    diff_scroll: UniformListScrollHandle,
    message_editor: Option<MessageEditor>,
    commit_input: Entity<TextInput>,
    restore_file: Option<(String, bool)>,
    auto_refresh_pending: bool,
    background_reload: bool,
    preserve_diff_scroll: bool,
    restore_split_scroll: Option<ListOffset>,
}

impl Tab {
    fn diff_mode_for(&self, preview: Option<DiffMode>) -> DiffMode {
        match preview {
            Some(DiffMode::Image) => self.image_diff_mode,
            Some(DiffMode::Markdown) => self.markdown_diff_mode,
            _ => self.diff_mode,
        }
    }
}
struct MessageEditor {
    oid: String,
    branch: String,
    original: String,
    input: Entity<TextInput>,
}
#[derive(Clone, Copy)]
enum PanelSide {
    Sidebar,
    Inspector,
}

struct GitActionMenu {
    tab_id: usize,
    position: Point<Pixels>,
    title: String,
    oid: String,
    branch: Option<(String, bool)>,
    delete_branches: Vec<(String, bool)>,
    local_folder: Option<context_menu::LocalBranchFolder>,
    confirmation: Option<Operation>,
    merge_check: Option<Task<()>>,
    worktree: Option<git::Worktree>,
    diff_hunk: Option<diff_view::DiffHunkTarget>,
}

struct Notice {
    message: String,
    error: bool,
    // Replacing or closing the notice drops the task and cancels its timer.
    _dismiss: Task<()>,
}

impl Notice {
    fn new(message: String, error: bool, cx: &mut Context<Nekora>) -> Self {
        let duration = Duration::from_secs(if error { 8 } else { 4 });
        let timer = cx.background_executor().timer(duration);
        let dismiss = cx.spawn(async move |app, cx| {
            timer.await;
            let _ = app.update(cx, |app, cx| {
                app.notice = None;
                cx.notify();
            });
        });
        Self {
            message,
            error,
            _dismiss: dismiss,
        }
    }
}

pub struct Nekora {
    window: AnyWindowHandle,
    tabs: Vec<Tab>,
    active: Option<usize>,
    next_id: usize,
    session: Session,
    draft_save: Option<Task<()>>,
    session_path: Option<PathBuf>,
    tx: Sender<Message>,
    focus: FocusHandle,
    search: Entity<TextInput>,
    query: String,
    history_search: Option<history::HistorySearch>,
    sidebar: bool,
    collapsed: HashSet<&'static str>,
    notice: Option<Notice>,
    branch_menu: bool,
    git_action_menu: Option<GitActionMenu>,
    settings_window: Option<WindowHandle<settings::SettingsWindow>>,
    ai_window: Option<WindowHandle<ai_window::AiWindow>>,
    restore_focus: bool,
    graph_resize: Option<(usize, f32, f32)>,
    panel_resize: Option<(PanelSide, f32, f32)>,
    history_scroll_drag: Option<(usize, f32)>,
    diff_scroll_drag: Option<diff_scrollbar::Drag>,
    hovered_graph_ref: Option<(usize, usize)>,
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

fn branch_label(branch: &str) -> &str {
    if branch == "detached HEAD" {
        tr!("detached HEAD", "HEAD（ブランチなし）")
    } else {
        branch
    }
}

#[derive(Clone, Copy)]
struct DiffStatColumns {
    added: Rems,
    deleted: Rems,
}

impl DiffStatColumns {
    const FONT_SIZE: f32 = 10.;

    fn for_working_files(files: &[git::FileChange]) -> Self {
        let mut max_added = 0;
        let mut max_deleted = 0;
        for stats in files
            .iter()
            .flat_map(|file| [file.staged_stats, file.unstaged_stats])
            .flatten()
        {
            max_added = max_added.max(stats.added);
            max_deleted = max_deleted.max(stats.deleted);
        }
        let width = |count: usize| {
            let digits = count.checked_ilog10().unwrap_or(0) + 1;
            // Reserve a glyph for the sign and use the same Menlo advances in both groups.
            rems((digits.max(2) + 1) as f32 * 0.62 * Self::FONT_SIZE / 16.)
        };
        Self {
            added: width(max_added),
            deleted: width(max_deleted),
        }
    }
}

fn diff_stats_badges(
    stats: git::DiffStats,
    font_size: f32,
    columns: Option<DiffStatColumns>,
) -> Div {
    row()
        .when_else(
            columns.is_some(),
            |s| s.flex_initial().min_w_0().font_family("Menlo"),
            |s| s.flex_none(),
        )
        .gap(rems(4. / 16.))
        .text_size(rems(font_size / 16.))
        .whitespace_nowrap()
        .children(
            [
                (
                    format!("+{}", stats.added),
                    0xa8dcb7,
                    columns.map(|c| c.added),
                ),
                (
                    format!("−{}", stats.deleted),
                    0xee9a98,
                    columns.map(|c| c.deleted),
                ),
            ]
            .map(|(label, color, width)| {
                div()
                    .text_color(rgb(color))
                    .when_some(width, |s, width| {
                        s.w(width).min_w_0().truncate().text_right()
                    })
                    .child(label)
            }),
        )
}
// GPUI's test window resolves these selectors after layout.
fn identified(element: Div, id: impl Into<ElementId>) -> Stateful<Div> {
    let id = id.into();
    element.debug_selector(|| id.to_string()).id(id)
}
fn button(id: impl Into<ElementId>, label: &str, name: &str) -> Stateful<Div> {
    button_control(id)
        .child(icon(name))
        .when(!label.is_empty(), |s| s.child(label.to_owned()))
}
fn button_control(id: impl Into<ElementId>) -> Stateful<Div> {
    identified(row(), id)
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
}
fn primary(id: impl Into<ElementId>, label: &str) -> Stateful<Div> {
    identified(row(), id)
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

struct SignatureHint(git::CommitSignature);
impl Render for SignatureHint {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let signature = &self.0;
        let mut fields = vec![];
        for (label, value) in [
            (tr!("Format", "方式"), &signature.format),
            (tr!("Signer", "署名者"), &signature.signer),
            (tr!("Key", "鍵"), &signature.key),
            (
                tr!("Fingerprint", "フィンガープリント"),
                &signature.fingerprint,
            ),
            (
                tr!("Primary Key Fingerprint", "主鍵のフィンガープリント"),
                &signature.primary_fingerprint,
            ),
            (tr!("Git Trust Level", "Gitの信頼度"), &signature.trust),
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
        0..=59 => tr!("Just now", "たった今").into(),
        60..=3599 => tr_format!("{} min ago", "{}分前", seconds / 60),
        3600..=86399 => tr_format!("{} hr ago", "{}時間前", seconds / 3600),
        _ => tr_format!("{} d ago", "{}日前", seconds / 86400),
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
        session: Session,
        session_path: Option<PathBuf>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let (tx, rx) = async_channel::unbounded();
        let search = cx.new(|cx| TextInput::new(tr!("Search commits…", "コミットを検索…"), cx));
        cx.observe(&search, |this, search, cx| {
            let query = search.read(cx).content.to_string();
            if this.query == query {
                return;
            }
            this.query = query;
            this.history_search = None;
            this.history_scroll_drag = None;
            this.hovered_graph_ref = None;
            if !this.query.is_empty() {
                for tab in &mut this.tabs {
                    tab.pending_reveal = false;
                }
            }
            cx.notify();
        })
        .detach();
        let mut app = Self {
            window: window.window_handle(),
            tabs: vec![],
            active: None,
            next_id: 1,
            draft_save: None,
            session,
            session_path,
            tx,
            focus: cx.focus_handle(),
            search,
            query: String::new(),
            history_search: None,
            sidebar: true,
            collapsed: HashSet::new(),
            notice: None,
            branch_menu: false,
            git_action_menu: None,
            settings_window: None,
            ai_window: None,
            restore_focus: false,
            graph_resize: None,
            panel_resize: None,
            history_scroll_drag: None,
            diff_scroll_drag: None,
            hovered_graph_ref: None,
        };
        window.focus(&app.focus);
        let restore = if paths.is_empty() {
            app.session.tabs.clone()
        } else {
            paths
        };
        app.request_open(restore, window, cx);
        cx.observe_window_activation(window, |this, window, cx| {
            if window.is_window_active() {
                for tab in &mut this.tabs {
                    tab.auto_refresh_pending = true;
                }
                this.refresh_pending_tabs(cx);
            }
        })
        .detach();
        cx.on_app_quit(|this, cx| {
            if this.draft_save.is_some() {
                this.save(cx);
            }
            std::future::ready(())
        })
        .detach();
        // A menu, drag or pending Git request can defer an activation refresh.
        // Retry when the UI changes, including when those interactions finish.
        cx.observe_self(Self::refresh_pending_tabs).detach();
        cx.spawn(async move |weak, cx| {
            while let Ok(first) = rx.recv().await {
                if weak
                    .update(cx, |this, cx| {
                        this.receive(first, cx);
                        while let Ok(message) = rx.try_recv() {
                            this.receive(message, cx);
                        }
                        cx.notify();
                    })
                    .is_err()
                {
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
    fn save(&mut self, cx: &mut Context<Self>) -> bool {
        if self.session_path.is_none() {
            return true;
        }
        self.draft_save = None;
        self.session.tabs = self
            .tabs
            .iter()
            .filter(|t| t.repo.is_some())
            .map(|t| t.path.clone())
            .collect();
        self.persist_session(cx)
    }

    fn persist_session(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(path) = self.session_path.as_deref() else {
            return true;
        };
        let (message, saved) = match self.session.save_to(path) {
            Ok(SaveOutcome::Saved) => return true,
            Ok(SaveOutcome::DraftConflict) => (
                tr!(
                    "Another window changed the same draft. Copy your unsaved draft before reopening.",
                    "別のウィンドウで変更された下書きは保存できませんでした。入力内容をコピーしてから開き直してください。"
                ).into(),
                true,
            ),
            Err(e) => (
                tr_format!(
                    "Could not save the session: {e}",
                    "セッションを保存できません: {e}"
                ),
                false,
            ),
        };
        self.notice = Some(Notice::new(message, true, cx));
        saved
    }
    fn request_open(
        &mut self,
        paths: impl IntoIterator<Item = PathBuf>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let mut pending = Vec::new();
        for path in paths {
            let path = match path.canonicalize() {
                Ok(path) => path,
                Err(error) => {
                    self.notice = Some(Notice::new(
                        tr_format!(
                            "Could not open {path:?}: {error}",
                            "{path:?} を開けません: {error}"
                        ),
                        true,
                        cx,
                    ));
                    continue;
                }
            };
            if !pending.contains(&path) {
                pending.push(path);
            }
        }
        cx.notify();
        if pending.is_empty() {
            return;
        }

        // A tab can start Git on activation or refresh. Create it only after consent.
        cx.spawn_in(window, async move |weak, cx| {
            for selected in pending {
                // Resolve each checkout just before opening it. Other prompts may
                // have been waiting for user input for an arbitrary time.
                let (path, identity) = RepositoryIdentity::discover(&selected)
                    .map(|(root, id)| (root.to_owned(), Some(id)))
                    .unwrap_or((selected, None));
                let prompt = weak.update_in(cx, |this, window, cx| {
                    if let Some(tab) = this.tabs.iter().find(|tab| tab.path == path) {
                        let id = tab.id;
                        if this.ensure_tab_trusted(id, cx) {
                            this.git_action_menu = None;
                            this.active = Some(id);
                            this.restore_focus = true;
                            cx.notify();
                        }
                        return None;
                    }
                    if identity.is_some() && this.session.trusted_repositories.get(&path) == identity.as_ref() {
                        this.open_trusted(path.clone(), identity.clone(), cx);
                        return None;
                    }
                    let remember = if identity.is_some() && this.session_path.is_some() {
                        tr!(" Nekora will remember this checkout.", " この作業コピーへの信頼を記憶します。")
                    } else {
                        ""
                    };
                    let detail = tr_format!(
                        "Git settings in this checkout can run programs as your user. Open it only if you trust its source.{remember}\n\n{path:?}",
                        "この作業コピーの Git 設定によって、利用者の権限でプログラムが実行されることがあります。提供元を信頼できる場合のみ開いてください。{remember}\n\n{path:?}"
                    );
                    Some(window.prompt(
                        PromptLevel::Warning,
                        tr!("Trust this repository?", "このリポジトリを信頼しますか？"),
                        Some(&detail),
                        &[
                            PromptButton::cancel(tr!("Cancel", "キャンセル")),
                            PromptButton::new(tr!("Trust and Open", "信頼して開く")),
                        ],
                        cx,
                    ))
                });
                let Ok(prompt) = prompt else { break };
                let Some(prompt) = prompt else { continue };
                let Ok(answer) = prompt.await else { break };
                let _ = weak.update_in(cx, |this, window, cx| {
                    if answer == 1 {
                        if RepositoryIdentity::read(&path) != identity {
                            this.request_open([path], window, cx);
                        } else {
                            this.open_trusted(path, identity, cx);
                        }
                    } else if let Some(index) = this
                        .session
                        .tabs
                        .iter()
                        .position(|p| git::same_path(p, &path))
                    {
                        this.session.tabs.remove(index);
                        this.persist_session(cx);
                        cx.notify();
                    }
                });
            }
        })
        .detach();
    }

    // A checkout can be replaced while a tab is still open. Discard the old
    // view and ask again, without replaying the action against a different repo.
    fn ensure_tab_trusted(&mut self, id: usize, cx: &mut Context<Self>) -> bool {
        let Some(index) = self.tabs.iter().position(|tab| tab.id == id) else {
            return false;
        };
        let tab = &self.tabs[index];
        if tab.identity.is_none() || RepositoryIdentity::read(&tab.path) == tab.identity {
            return true;
        }
        let mut tab = self.tabs.remove(index);
        tab.patch.release_texture(cx);
        self.git_action_menu = None;
        if self.active == Some(id) {
            self.active = None;
        }
        let window = self.window;
        let app = cx.weak_entity();
        cx.defer(move |cx| {
            let _ = window.update(cx, |_, window, cx| {
                let _ = app.update(cx, |this, cx| this.request_open([tab.path], window, cx));
            });
        });
        cx.notify();
        false
    }

    fn open_trusted(
        &mut self,
        path: PathBuf,
        identity: Option<RepositoryIdentity>,
        cx: &mut Context<Self>,
    ) {
        self.git_action_menu = None;
        self.restore_focus = true;
        if let Some(t) = self.tabs.iter().find(|t| t.path == path) {
            self.active = Some(t.id);
            cx.notify();
            return;
        }
        let id = self.next_id;
        self.next_id += 1;
        let commit_input = cx.new(|cx| {
            TextInput::new(tr!("Describe your changes…", "変更内容を入力…"), cx).multiline()
        });
        cx.observe(&commit_input, move |this, input, cx| {
            if this.session_path.is_some()
                && let Some(tab) = this.tabs.iter().find(|t| t.id == id && t.repo.is_some())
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
                            this.save(cx);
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
            identity,
            repo: None,
            graph: history::HistoryGraph::default(),
            history_revision: 0,
            older_history_load: HistoryPageLoad::Idle,
            history_x: ScrollHandle::new(),
            graph_column_width: None,
            expanded_branches: HashSet::new(),
            branch_sections: Default::default(),
            collapsed_files: HashSet::new(),
            message_width: None,
            pending_reveal: false,
            selection: None,
            detail: None,
            file: 0,
            staged: false,
            patch: PatchState::default(),
            show_diff: false,
            diff_mode: DiffMode::default(),
            image_diff_mode: DiffMode::Image,
            markdown_diff_mode: DiffMode::Hunk,
            split_scroll: ListState::new(0, ListAlignment::Top, px(400.)),
            generation: 0,
            loading: false,
            busy: false,
            undo: None,
            redo: None,
            detail_loading: false,
            history_scroll: UniformListScrollHandle::new(),
            diff_scroll: UniformListScrollHandle::new(),
            message_editor: None,
            commit_input,
            restore_file: None,
            auto_refresh_pending: false,
            background_reload: false,
            preserve_diff_scroll: false,
            restore_split_scroll: None,
        });
        self.active = Some(id);
        self.reload(id, cx);
    }
    fn pick(&mut self, _: &OpenRepository, window: &mut Window, cx: &mut Context<Self>) {
        let paths = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: true,
            prompt: Some(tr!("Open Git Repository", "Gitリポジトリを開く").into()),
        });
        cx.spawn_in(window, async move |weak, cx| {
            if let Ok(Ok(Some(paths))) = paths.await {
                let _ = weak.update_in(cx, |this, window, cx| this.request_open(paths, window, cx));
            }
        })
        .detach();
    }
    fn reload(&mut self, id: usize, cx: &mut Context<Self>) {
        self.load_repository(id, false, cx);
    }
    fn refresh_pending_tabs(&mut self, cx: &mut Context<Self>) {
        if self.git_action_menu.is_some()
            || self.panel_resize.is_some()
            || self.graph_resize.is_some()
            || self.history_scroll_drag.is_some()
            || self.diff_scroll_drag.is_some()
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
                    && !tab.patch.loading
                    && !tab.detail_loading
                    && tab.older_history_load != HistoryPageLoad::Loading
            })
            .map(|tab| tab.id)
            .collect();
        for id in ids {
            self.load_repository(id, true, cx);
        }
    }
    fn load_repository(&mut self, id: usize, background: bool, cx: &mut Context<Self>) {
        if !self.ensure_tab_trusted(id, cx) {
            return;
        }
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
            let history_range = tab
                .repo
                .as_ref()
                .and_then(|repo| repo.history_cursor.as_ref())
                .filter(|_| background)
                .map(|cursor| cursor.range.clone());
            std::thread::spawn(move || {
                let loaded = match history_range {
                    Some(range) => git::load_with_history(&path, range),
                    None => git::load(&path),
                };
                let _ = tx.try_send(Message::Loaded(
                    id,
                    loaded
                        .map(|mut repo| {
                            // Keep a selected historical commit in view when returning to the app.
                            if background
                                && let Some(Selection::Commit(oid) | Selection::Stash(oid)) =
                                    selection
                                && Some(&oid) != old_head.as_ref()
                                && !repo.commits.iter().any(|c| c.oid == oid)
                                && let Ok(history) = git::history_at(&path, &oid)
                            {
                                repo.replace_history(history);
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
        if !self.ensure_tab_trusted(id, cx) {
            return;
        }
        if let Some(tab) = self.tabs.iter_mut().find(|tab| tab.id == id) {
            tab.restore_file = None;
            tab.preserve_diff_scroll = false;
            tab.restore_split_scroll = None;
        }
        self.load_detail(id, selection, DetailRequest::Select, cx);
    }
    fn load_detail(
        &mut self,
        id: usize,
        selection: Selection,
        request: DetailRequest,
        cx: &mut Context<Self>,
    ) {
        let background = matches!(request, DetailRequest::Reload { background: true });
        if !background && self.active == Some(id) && selection != Selection::Working {
            self.restore_focus = true;
        }
        if let Some(tab) = self.tabs.iter_mut().find(|t| t.id == id) {
            tab.pending_reveal = false;
            let evidence = (background && tab.selection.as_ref() == Some(&selection))
                .then(|| tab.patch.ai_evidence.take())
                .flatten();
            tab.selection = Some(selection.clone());
            tab.show_diff &= background;
            tab.generation += 1;
            tab.patch.release_texture(cx);
            tab.patch.invalidate();
            tab.patch.ai_evidence = evidence;
            tab.detail = None;
            tab.detail_loading = true;
            tab.file = 0;
            tab.staged = false;
            let generation = tab.generation;
            // A repository reload already scanned the worktree. Use that exact
            // snapshot for both the WIP graph row and its inspector.
            if selection == Selection::Working
                && matches!(request, DetailRequest::Reload { .. })
                && let Some(repo) = &tab.repo
            {
                let detail = Detail::working(repo.changes.clone(), repo.staged_snapshot.clone());
                self.detail_loaded(id, generation, Ok(detail), cx);
                cx.notify();
                return;
            }
            let path = tab.path.clone();
            let tx = self.tx.clone();
            std::thread::spawn(move || {
                let _ = tx.try_send(Message::Detail(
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
        if !self.ensure_tab_trusted(id, cx) {
            return;
        }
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
            tab.patch.release_texture(cx);
            let preserve_scroll = std::mem::take(&mut tab.preserve_diff_scroll);
            let evidence = preserve_scroll
                .then(|| tab.patch.ai_evidence.take())
                .flatten();
            let generation = tab.patch.begin();
            tab.patch.ai_evidence = evidence;
            if preserve_scroll {
                tab.restore_split_scroll = Some(tab.split_scroll.logical_scroll_top());
            } else {
                tab.split_scroll.reset(0);
                tab.diff_scroll = UniformListScrollHandle::new();
            }
            let has_changes = if staged { file.staged } else { file.unstaged };
            if selection == Selection::Working && !has_changes {
                tab.patch.complete(generation);
                tab.split_scroll.reset(0);
                tab.restore_split_scroll = None;
                cx.notify();
                return;
            }
            let mode = tab.diff_mode_for(DiffMode::preview_for(&file.path));
            let (path, tx) = (tab.path.clone(), self.tx.clone());
            std::thread::spawn(move || {
                let _ = tx.try_send(Message::Patch(
                    id,
                    generation,
                    diff::Preview::load(&path, &selection, &file, staged, mode)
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
            let preview = tab
                .detail
                .as_ref()
                .and_then(|d| d.files.get(tab.file))
                .and_then(|file| DiffMode::preview_for(&file.path));
            if mode.is_preview() && preview != Some(mode) {
                return;
            }
            let current = match preview {
                Some(DiffMode::Image) => &mut tab.image_diff_mode,
                Some(DiffMode::Markdown) => &mut tab.markdown_diff_mode,
                _ => &mut tab.diff_mode,
            };
            if *current == mode {
                return;
            }
            let reload = current.context() != mode.context();
            *current = mode;
            let (file, staged) = (tab.file, tab.staged);
            if reload {
                self.choose_file(id, file, staged, cx);
            } else {
                tab.diff_scroll = UniformListScrollHandle::new();
                tab.split_scroll.reset(tab.patch.preview.list_len());
                tab.patch.clear_text_selection();
                tab.reveal_ai_line();
            }
            cx.notify();
        }
    }
    fn operate(&mut self, id: usize, op: Operation, cx: &mut Context<Self>) {
        self.git_action_menu = None;
        if !self.ensure_tab_trusted(id, cx) {
            return;
        }
        if let Operation::Worktree { target, action } = &op {
            let target_open = self
                .tabs
                .iter()
                .find(|tab| git::same_path(&tab.path, &target.path));
            if target_open.is_some_and(|tab| tab.busy || tab.loading)
                || (matches!(action, git::WorktreeAction::Remove) && target_open.is_some())
            {
                self.notice = Some(Notice::new(tr!("Finish the operation in the worktree’s tab. To remove the worktree, close that tab first.", "対象のワークツリーを開いているタブの操作を終え、削除する場合はそのタブを閉じてください").into(), true, cx));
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
                self.notice = Some(Notice::new(
                    tr!(
                        "Set up a Git remote such as origin first.",
                        "リモートが未設定です。Gitでoriginなどのリモートを設定してください。"
                    )
                    .into(),
                    true,
                    cx,
                ));
                cx.notify();
                return;
            }
            tab.busy = true;
            #[cfg(feature = "sparkle")]
            crate::updater::git_busy(true);
            if !op.is_staging() {
                self.notice = Some(Notice::new(
                    match &op {
                        Operation::UpdateLocalFromRemote(name) => {
                            tr_format!(
                                "Fetching {name} and updating the local branch…",
                                "{name} からフェッチしてローカルブランチを更新中…"
                            )
                        }
                        _ => tr!("Running Git…", "Gitを実行中…").into(),
                    },
                    false,
                    cx,
                ));
            }
            let (path, tx) = (tab.path.clone(), self.tx.clone());
            std::thread::spawn(move || {
                let result = git::operate_recorded(&path, &op).map_err(|e| e.to_string());
                let _ = tx.try_send(Message::Operated(id, op, result));
            });
            cx.notify();
        }
    }
    fn refresh(&mut self, _: &Refresh, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(tab) = self.current().filter(|tab| !tab.loading && !tab.busy) {
            let id = tab.id;
            tab.history_scroll
                .scroll_to_item_strict(0, ScrollStrategy::Top);
            if self
                .git_action_menu
                .as_ref()
                .is_some_and(|menu| menu.diff_hunk.is_some())
            {
                self.git_action_menu = None;
            }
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
        self.branch_menu = false;
        self.finish_resize(cx);
        let workspace = cx.weak_entity();
        // GPUI draws new windows synchronously. Let Settings read the workspace
        // after this update has released it.
        window.defer(cx, move |window, cx| {
            let Some(workspace) = workspace.upgrade() else {
                return;
            };
            Self::show_settings(workspace, window, false, cx);
        });
        cx.notify();
    }

    fn show_settings(workspace: Entity<Self>, window: &Window, ai: bool, cx: &mut App) {
        let existing = workspace.read(cx).settings_window;
        if existing.is_some_and(|settings| {
            settings
                .update(cx, |settings, window, cx| {
                    if ai {
                        settings.show_ai(cx);
                    }
                    window.activate_window();
                })
                .is_ok()
        }) {
            return;
        }
        let result = settings::SettingsWindow::open(workspace.downgrade(), window, ai, cx);
        workspace.update(cx, |workspace, cx| match result {
            Ok(settings) => workspace.settings_window = Some(settings),
            Err(err) => {
                workspace.settings_window = None;
                workspace.notice = Some(Notice::new(
                    tr_format!(
                        "Could not open Settings: {err}",
                        "設定ウインドウを開けません: {err}"
                    ),
                    true,
                    cx,
                ));
                cx.notify();
            }
        });
    }

    fn set_language(&mut self, language: LanguagePreference, cx: &mut Context<Self>) -> bool {
        if self.session.language == language {
            return true;
        }
        let previous = std::mem::replace(&mut self.session.language, language);
        if self.save(cx) {
            return true;
        }
        self.session.language = previous;
        cx.notify();
        false
    }

    fn set_font_size(&mut self, value: u8, cx: &mut Context<Self>) {
        self.session.appearance.font_size = value.clamp(11, 18);
        if let Some(search) = &mut self.history_search {
            search.reset_message_width();
        }
        for tab in &mut self.tabs {
            tab.message_width = None;
            tab.commit_input.update(cx, |_, cx| cx.notify());
            if let Some(editor) = &tab.message_editor {
                editor.input.update(cx, |_, cx| cx.notify());
            }
        }
        self.search.update(cx, |_, cx| cx.notify());
        self.save(cx);
        cx.notify();
    }

    fn close(&mut self, _: &CloseTab, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(id) = self.active {
            self.close_id(id, cx);
        }
    }
    fn close_id(&mut self, id: usize, cx: &mut Context<Self>) {
        self.git_action_menu = None;
        if self.tabs.iter().any(|t| t.id == id && t.busy) {
            self.notice = Some(Notice::new(
                tr!(
                    "Wait for the Git operation to finish before closing the tab",
                    "Git操作が終わってからタブを閉じてください"
                )
                .into(),
                false,
                cx,
            ));
            cx.notify();
            return;
        }
        let index = self.tabs.iter().position(|t| t.id == id).unwrap_or(0);
        if let Some(tab) = self.tabs.iter_mut().find(|tab| tab.id == id) {
            tab.patch.release_texture(cx);
            self.session.commit_drafts.remove(&tab.path);
        }
        self.tabs.retain(|t| t.id != id);
        if self.active == Some(id) {
            self.active = self.tabs.get(index.saturating_sub(1)).map(|t| t.id);
        }
        self.save(cx);
        cx.notify();
    }
    fn chrome(&self, cx: &mut Context<Self>) -> impl IntoElement {
        row()
            .h(px(44.))
            .flex_none()
            .bg(rgb(BG))
            .border_b_1()
            .border_color(rgb(LINE))
            .on_mouse_down(MouseButton::Left, |event, window, _| {
                if event.click_count == 2 {
                    if !window.is_fullscreen() {
                        window.zoom_window();
                    }
                } else {
                    window.start_window_move();
                }
            })
            .child(div().w(px(88.)))
            .child(
                button("home", "", "home")
                    .block_mouse_except_scroll()
                    .w(px(40.))
                    .justify_center()
                    .when(self.active.is_none(), |s| s.bg(rgb(SELECT)))
                    .on_click(cx.listener(|this, _, w, cx| this.home(&GoHome, w, cx))),
            )
            .child(div().w(px(116.)))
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
                        identified(row(), ("tab", id))
                            .block_mouse_except_scroll()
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
                        button("new-tab", "", "plus")
                            .block_mouse_except_scroll()
                            .ml(px(8.))
                            .on_click(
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
                let hint = if self.sidebar { tr!("Hide Sidebar (⌘B)", "サイドバーを隠す (⌘B)") } else { tr!("Show Sidebar (⌘B)", "サイドバーを表示 (⌘B)") };
                s.child(button("sidebar", "", "panel-left")
                    .w(px(32.))
                    .px_0()
                    .flex_none()
                    .justify_center()
                    .tooltip(move |_, cx| cx.new(|_| ToolbarHint(hint.into())).into())
                    .on_click(cx.listener(|this, _, w, cx| this.toggle_sidebar(&ToggleSidebar, w, cx))))
            })
            .when_some(self.current().and_then(|t| t.repo.as_ref()), |s, repo| {
                s.child(
                    button("branch-picker", branch_label(&repo.branch), "git-branch")
                        .max_w(px(180.))
                        .min_w(px(70.))
                        .flex_shrink()
                        .overflow_hidden()
                        .bg(rgb(CONTROL))
                        .child(icon("chevron-down"))
                        .when(repo.rebase_in_progress, |s| s.opacity(0.5).cursor_default().tab_index(-1))
                        .on_click(cx.listener(|this, _, _, cx| {
                            if this.current().and_then(|tab| tab.repo.as_ref()).is_some_and(|r| r.rebase_in_progress) {
                                return;
                            }
                            this.branch_menu = !this.branch_menu;
                            cx.notify();
                        })),
                )
            })
            .when(self.active.is_none(), |s| {
                s.child(row().gap(rems(8. / 16.)).child(icon("home")).child(tr!("Home", "ホーム")))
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
                                tr!("Undo", "元に戻す"),
                                "undo",
                                tab.undo.clone().map(Operation::Undo),
                            ),
                            (
                                "redo",
                                tr!("Redo", "やり直す"),
                                "redo",
                                tab.redo.clone().map(Operation::Redo),
                            ),
                            ("fetch", tr!("Fetch", "フェッチ"), "refresh-cw", Some(Operation::Fetch)),
                            ("pull", tr!("Pull", "プル"), "arrow-down", Some(Operation::Pull)),
                            ("push", tr!("Push", "プッシュ"), "arrow-up", Some(Operation::Push)),
                            (
                                "stash",
                                tr!("Stash", "スタッシュ"),
                                "archive",
                                has_changes.then_some(Operation::Stash),
                            ),
                            (
                                "pop",
                                tr!("Pop", "スタッシュを戻す"),
                                "archive-up",
                                has_stash.then_some(Operation::PopStash),
                            ),
                        ]
                        .into_iter()
                        .map(|(key, label, name, op)| {
                            let enabled = ready && op.is_some()
                                && (key == "fetch" || !tab.repo.as_ref().is_some_and(|r| r.rebase_in_progress));
                            let hint = match key {
                                "undo" => tr!("Undo the last commit made in this tab and keep its changes staged", "このタブで直前に作成したコミットを取り消す（変更はステージに保持）"),
                                "redo" => tr!("Restore the commit you just undid", "取り消したコミットを復元"),
                                "stash" => tr!("Stash changes, including untracked files", "未追跡ファイルを含む変更を一時保存"),
                                "pop" => tr!("Apply the latest stash and drop it on success", "最新のスタッシュを復元し、成功時に削除"),
                                "fetch" => tr!("Fetch remote updates", "リモートの更新を取得"),
                                "pull" => tr!("Pull remote updates (fast-forward only)", "リモートの更新を取り込む（fast-forwardのみ）"),
                                _ => tr!("Push local commits to the remote", "ローカルのコミットをリモートへ送信"),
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
            .when_some(self.current().filter(|t| t.repo.as_ref().is_some_and(|r| r.cherry_pick_in_progress || r.rebase_in_progress)), |s, tab| {
                let id = tab.id;
                let repo = tab.repo.as_ref().unwrap();
                let oid = repo.head.clone();
                let (selector, label) = if repo.rebase_in_progress {
                    ("rebase-progress", tr!("Rebase in Progress", "リベース中"))
                } else {
                    ("cherry-pick-progress", tr!("Cherry-pick in Progress", "チェリーピック中"))
                };
                s.child(button(selector, label, "git-branch")
                    .text_color(rgb(MINT))
                    .on_click(cx.listener(move |this, event: &ClickEvent, _, cx| {
                        this.open_git_actions(id, label.into(), oid.clone(), None, event.position(), cx);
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
            .child(row().justify_between().child(column().gap(rems(8. / 16.)).child(div().text_size(rems(30. / 16.)).font_weight(FontWeight::SEMIBOLD).child(tr!("Home", "ホーム")))
                .child(div().text_color(rgb(SECOND)).child(tr!("Pick up where you left off.", "いつものリポジトリから、続きを始めましょう。"))))
                .child(primary("open-repository",tr!("Open Repository", "リポジトリを開く")).on_click(cx.listener(|this,_,w,cx|this.pick(&OpenRepository,w,cx)))))
            .child(row().items_start().gap(rems(48. / 16.)).child(column().flex_1().min_w_0().gap(rems(1.))
                .child(row().justify_between().child(div().text_size(rems(1.)).font_weight(FontWeight::MEDIUM).child(tr!("Recent Repositories", "最近のリポジトリ"))).child(muted(tr_format!("{}", "{}件",recent.len()))))
                .when(recent.is_empty(),|s|s.child(column().py(rems(56. / 16.)).gap(rems(1.)).child(icon("folder").size(px(32.)))
                    .child(div().text_size(rems(19. / 16.)).child(if self.query.is_empty(){tr!("Open your first repository", "最初のリポジトリを開きましょう")}else{tr!("No matching repositories", "一致するリポジトリがありません")}))
                    .child(muted(if self.query.is_empty(){tr!("Choose a local Git repository or press ⌘O.", "ローカルにあるGitリポジトリを選択してください。⌘Oでも開けます。")}else{tr!("Try a different search.", "検索条件を変えてください。")}))))
                .children(recent.into_iter().enumerate().map(|(i,r)|{
                    let p=r.path.clone();let name=p.file_name().unwrap_or_default().to_string_lossy().to_string();
                    row().id(("recent",i)).h(rems(84. / 16.)).border_b_1().border_color(rgb(LINE)).gap(rems(1.)).px(px(12.)).rounded(px(6.))
                        .cursor_pointer().hover(|s|s.bg(rgb(BAR))).on_click(cx.listener(move|this,_,window,cx|this.request_open([p.clone()],window,cx)))
                        .child(icon("folder").size(px(24.))).child(column().flex_1().min_w_0().gap(rems(6. / 16.))
                            .child(div().text_size(rems(17. / 16.)).font_weight(FontWeight::MEDIUM).child(name)).child(muted(shorten_path(&r.path)))
                            .child(row().gap(rems(6. / 16.)).child(icon("git-branch").size(px(12.))).child(muted(branch_label(&r.branch).to_owned()))))
                        .child(muted(relative_time(r.opened)))
                })))
                .child(column().w(px(300.)).flex_none().gap(rems(22. / 16.)).child(div().text_size(rems(1.)).font_weight(FontWeight::MEDIUM).child(tr!("Last Session", "前回の作業")))
                    .when_some(self.session.recent.first(),|s,r|{
                        let p=r.path.clone();s.child(column().gap(rems(10. / 16.)).child(row().gap(rems(9. / 16.)).child(icon("folder")).child(div().text_size(rems(19. / 16.)).child(r.path.file_name().unwrap_or_default().to_string_lossy().to_string())))
                            .child(row().gap(rems(8. / 16.)).child(icon("git-branch")).child(branch_label(&r.branch).to_owned())).child(muted(shorten_path(&r.path))))
                            .child(column().gap(rems(8. / 16.)).child(muted(tr!("Latest Commit", "最新のコミット"))).child(div().line_height(rems(22. / 16.)).child(r.subject.clone())))
                            .child(primary("resume",tr!("Resume Work", "作業を再開")).on_click(cx.listener(move|this,_,window,cx|this.request_open([p.clone()],window,cx))))
                    }).when(self.session.recent.is_empty(),|s|s.child(muted(tr!("Repositories you open will appear here.", "開いたリポジトリがここに表示されます。"))))
                    .child(column().gap(rems(12. / 16.)).mt(rems(24. / 16.)).child(muted(tr!("Shortcuts", "ショートカット"))).child(shortcut(tr!("Open Repository", "リポジトリを開く"),"⌘O")).child(shortcut(tr!("Go to Home", "ホームへ戻る"),"⌘1")).child(shortcut(tr!("Refresh", "更新"),"⌘R")))))
            .into_any_element()
    }
    fn section(
        &self,
        key: &'static str,
        label: &'static str,
        count: usize,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let closed = self.collapsed.contains(key);
        row()
            .id(SharedString::from(format!("section-{key}")))
            .h(rems(28. / 16.))
            .flex_none()
            .px(px(12.))
            .gap(rems(6. / 16.))
            .bg(rgb(CONTROL))
            .border_b_1()
            .border_color(rgb(LINE))
            .text_size(rems(11. / 16.))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(rgb(SECOND))
            .tab_index(0)
            .focus(|s| s.bg(rgb(SELECT)))
            .cursor_pointer()
            .hover(|s| s.bg(rgb(0x33373a)))
            .child(label)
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
                if !this.collapsed.remove(key) {
                    this.collapsed.insert(key);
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
        tab.branch_sections[usize::from(remote)].rows
            .iter()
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
                    tr_format!("{} · Double-click to update and check out the local branch", "{} · ダブルクリックでローカルを更新してチェックアウト", entry.path).into()
                } else {
                    entry.path.clone().into()
                };
                identified(row(), SharedString::from(format!("branch-tree-{id}-{remote}-{}", entry.path)))
                    .h(rems(28. / 16.))
                    .pl(px(18. + entry.depth as f32 * 12.))
                    .pr(px(8.))
                    .gap(rems(6. / 16.))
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
                    .child(div().flex_1().min_w_0().truncate().child(entry.name.clone()))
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
                            if let Some(repo) = &tab.repo {
                                tab.branch_sections[usize::from(remote)] = branch_tree::section(&repo.branches, remote, &tab.expanded_branches);
                            }
                            cx.notify();
                        }
                    }))
                    .on_mouse_down(
                        MouseButton::Right,
                        cx.listener(move |this, event: &MouseDownEvent, window, cx| {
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
                            } else if !remote {
                                cx.stop_propagation();
                                this.open_local_folder_actions(id, &branch_name, event.position, cx);
                                window.focus(&this.focus);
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
            .pb(rems(8. / 16.))
            .children([
                (false, "local", tr!("Local Branches", "ローカルブランチ")),
                (true, "remote", tr!("Remote Branches", "リモートブランチ")),
            ].into_iter().map(
                |(remote, key, label)| {
                    column()
                        .gap(rems(1. / 16.))
                        .child(self.section(
                            key,
                            label,
                            tab.branch_sections[usize::from(remote)].count,
                            cx,
                        ))
                        .when(!self.collapsed.contains(key), |s| {
                            s.children(self.branch_rows(tab, repo, remote, cx))
                        })
                },
            ))
            .child(
                column()
                    .child(self.section("tags", tr!("Tags", "タグ"), repo.tags.len(), cx))
                    .when(!self.collapsed.contains("tags"), |s| {
                        s.children(repo.tags.iter().enumerate().map(|(i, tag)| {
                            let oid = tag.oid.clone();
                            let name = tag.name.clone();
                            let click_oid = oid.clone();
                            let target = tag.target.clone();
                            button(("tag", i), &name, "tag")
                                .pl(px(18.))
                                .rounded_none()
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
                                            target.clone(),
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
                    .child(self.section("stash", tr!("Stashes", "スタッシュ"), repo.stashes.len(), cx))
                    .when(!self.collapsed.contains("stash"), |s| {
                        s.when(repo.stashes.is_empty(), |s| {
                            s.child(
                                muted(tr!("No stashes", "保存した作業はありません"))
                                    .pl(px(18.))
                                    .pr(px(8.))
                                    .py(rems(4. / 16.)),
                            )
                        })
                        .children(repo.stashes.iter().enumerate().map(|(i, stash)| {
                            let oid = stash.oid.clone();
                            identified(row(), ("stash", i))
                                .min_h(rems(44. / 16.))
                                .flex_none()
                                .pl(px(18.))
                                .pr(px(8.))
                                .gap(rems(8. / 16.))
                                .cursor_pointer()
                                .hover(|s| s.bg(rgb(CONTROL)))
                                .child(icon("archive"))
                                .when(
                                    tab.selection == Some(Selection::Stash(stash.oid.clone())),
                                    |s| s.bg(rgb(SELECT)),
                                )
                                .child(
                                    column()
                                        .flex_1()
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
                    .child(self.section("worktree", tr!("Worktrees", "ワークツリー"), repo.worktrees.len(), cx))
                    .when(!self.collapsed.contains("worktree"), |s| {
                        s.children(repo.worktrees.iter().enumerate().map(|(i, wt)| {
                            let path = wt.path.clone();
                            let target = wt.clone();
                            let current = wt.path == repo.path;
                            identified(row(), ("worktree", i))
                                .min_h(rems(62. / 16.))
                                .flex_none()
                                .pl(px(18.))
                                .pr(px(8.))
                                .gap(rems(8. / 16.))
                                .cursor_pointer()
                                .hover(|s| s.bg(rgb(CONTROL)))
                                .child(icon("folder"))
                                .child(
                                    column()
                                        .flex_1()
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
                                                            .child(tr!("Current", "現在")),
                                                    )
                                                }),
                                        )
                                        .when(wt.locked || wt.prunable, |s| {
                                            s.child(
                                                muted(if wt.locked {
                                                    tr!("Locked", "ロック中")
                                                } else {
                                                    tr!("Folder Missing", "フォルダなし")
                                                })
                                                .text_size(rems(10. / 16.)),
                                            )
                                        })
                                        .child(muted(branch_label(&wt.branch).to_owned()).truncate())
                                        .child(
                                            muted(shorten_path(&path))
                                                .text_size(rems(10. / 16.))
                                                .truncate(),
                                        ),
                                )
                                .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                                    if !matches!(event, ClickEvent::Mouse(e) if e.up.button == MouseButton::Left && e.up.click_count == 2) { return; }
                                    if path.is_dir() { this.request_open([path.clone()], window, cx); }
                                    else { this.notice = Some(Notice::new(tr!("The worktree folder is missing. Right-click to remove its entry.", "ワークツリーのフォルダがありません。右クリックから登録を削除できます").into(), true, cx)); cx.notify(); }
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
    fn panel_widths(&self, window: &Window) -> PanelWidths {
        let visible = self.sidebar && self.current().is_some_and(|tab| !tab.show_diff);
        self.session
            .panels
            .fit(f32::from(window.viewport_size().width), visible)
    }

    fn finish_resize(&mut self, cx: &mut Context<Self>) {
        self.graph_resize = None;
        self.history_scroll_drag = None;
        self.finish_diff_scroll(cx);
        if self.panel_resize.take().is_some() {
            self.save(cx);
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
        let id = match side {
            PanelSide::Sidebar => "sidebar-resize",
            PanelSide::Inspector => "inspector-resize",
        };
        identified(div(), id)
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
                cx.new(|_| {
                    ToolbarHint(
                        tr!(
                            "Drag to resize · Double-click to reset",
                            "ドラッグで幅を調整 · ダブルクリックで元の幅に戻す"
                        )
                        .into(),
                    )
                })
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
                        this.save(cx);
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
            let mut input =
                TextInput::new(tr!("Enter subject and body…", "件名と本文を入力…"), cx).multiline();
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
                .child(muted(tr!("Edit Commit Message", "コミットメッセージを編集")))
                .child(div().p(px(8.)).bg(rgb(BG)).border_1().border_color(rgb(MINT)).rounded(px(6.))
                    .child(if tab.busy { div().whitespace_normal().child(text).into_any_element() } else { editor.input.clone().into_any_element() }))
                .child(muted(tr!("Saving changes the commit ID and keeps staged changes in the index. Signing follows your Git settings.", "保存するとコミットIDが変わります。ステージ済みの変更は含めません。署名はGit設定に従います。")))
                .child(row().gap(rems(6. / 16.))
                    .child(primary("save-message", tr!("Update Message", "メッセージを更新")).opacity(if ready { 1. } else { 0.4 })
                        .on_click(cx.listener(move |this, _, window, cx| {
                            if ready { window.focus(&this.focus); this.operate(id, op.clone(), cx); }
                        })))
                    .child(button("cancel-message", tr!("Cancel", "キャンセル"), "x").opacity(if tab.busy { 0.4 } else { 1. })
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
                [
                    (FileView::List, "file-view-list", tr!("List", "リスト")),
                    (FileView::Tree, "file-view-tree", tr!("Tree", "ツリー")),
                ]
                .into_iter()
                .map(|(view, id, label)| {
                    identified(row(), id)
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
                            this.save(cx);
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
        stat_columns: Option<DiffStatColumns>,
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
            let indent = entry.depth.min(6) as f32 * 10.;
            let base = row()
                .min_h(rems(32. / 16.))
                .px(px(7.))
                .gap(rems(6. / 16.))
                .rounded(px(5.));
            let Some(index) = entry.file else {
                let key = (group, entry.path.clone());
                let hint: SharedString = entry.path.clone().into();
                let closed = tab.collapsed_files.contains(&key);
                let contains_selected = selected
                    && detail
                        .files
                        .get(tab.file)
                        .is_some_and(|f| f.path.starts_with(&format!("{}/", entry.path)));
                return base
                    .pl(px(7. + indent))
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
            let stats = file.diff_stats(group.staged());
            let hint: SharedString = match (stat_columns, stats) {
                (Some(_), Some(stats)) => {
                    format!("{}  +{}  −{}", entry.path, stats.added, stats.deleted).into()
                }
                _ => entry.path.into(),
            };
            identified(
                base,
                SharedString::from(format!("inspector-file-{id}-{}-{index}", group.key())),
            )
            .tab_index(0)
            .border_1()
            .border_color(gpui::transparent_black())
            .focus(|s| s.border_color(rgb(MINT)))
            .cursor_pointer()
            .when(selected && tab.file == index, |s| s.bg(rgb(SELECT)))
            .hover(|s| s.bg(rgb(CONTROL)))
            .tooltip(move |_, cx| cx.new(|_| ToolbarHint(hint.clone())).into())
            .child(
                div().flex_1().min_w_0().overflow_hidden().child(
                    row()
                        .ml(px(indent))
                        .gap(rems(6. / 16.))
                        .when(tree, |s| s.child(div().w(px(10.)).flex_none()))
                        .child(icon("file").size(px(13.)))
                        .child(
                            div()
                                .min_w_0()
                                .truncate()
                                .text_size(rems(12. / 16.))
                                .child(entry.name),
                        ),
                ),
            )
            .when_some(stats, |s, stats| {
                s.child(
                    diff_stats_badges(stats, DiffStatColumns::FONT_SIZE, stat_columns)
                        .debug_selector(|| {
                            format!("inspector-file-stats-{id}-{}-{index}", group.key())
                        }),
                )
            })
            .when_some(group.staged(), |s, staged| {
                let label = if staged {
                    tr!("Unstage", "ステージを解除")
                } else {
                    tr!("Stage", "ステージに追加")
                };
                s.child(
                    button(
                        SharedString::from(format!("stage-file-{}-{index}", group.key())),
                        "",
                        if staged { "minus" } else { "plus" },
                    )
                    .w(rems(28. / 16.))
                    .px_0()
                    .flex_none()
                    .justify_center()
                    .tooltip(move |_, cx| cx.new(|_| ToolbarHint(label.into())).into())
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
        let stat_columns = DiffStatColumns::for_working_files(&detail.files);
        let enabled = !tab.busy && !tab.loading;
        let can_commit = enabled
            && !tab
                .repo
                .as_ref()
                .is_some_and(|repo| repo.rebase_in_progress)
            && detail.files.iter().any(|f| f.staged)
            && !detail.files.iter().any(|f| f.conflicted())
            && !tab.commit_input.read(cx).content.trim().is_empty();
        let input = tab.commit_input.clone();
        let expected = detail.staged_snapshot.clone();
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
                                    .child(tr!("Working Changes", "作業中の変更")),
                            )
                            .child(muted(format!("{} files", detail.files.len()))),
                    )
                    .child(
                        row()
                            .justify_between()
                            .child(
                                div()
                                    .text_size(rems(11. / 16.))
                                    .text_color(rgb(SECOND))
                                    .child(tr!("Commit Message", "コミットメッセージ")),
                            )
                            .when(self.session_path.is_some(), |s| {
                                s.child(self.ai_button(
                                    "ai-draft-commit",
                                    tr!("AI Draft", "AIで下書き"),
                                    enabled
                                        && detail.files.iter().any(|file| file.staged)
                                        && !detail.files.iter().any(|file| file.conflicted()),
                                    ai_window::Scope::Draft,
                                    cx,
                                ))
                            }),
                    )
                    .child(
                        identified(div(), "commit-draft-scroll")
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
                                tr!("Running Git…", "Gitを実行中…")
                            } else {
                                tr!("Commit Staged Changes", "ステージした変更をコミット")
                            },
                        )
                        .opacity(if can_commit { 1. } else { 0.4 })
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if can_commit {
                                this.operate(
                                    id,
                                    Operation::Commit {
                                        message: input.read(cx).content.to_string(),
                                        expected: expected.clone(),
                                    },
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
                                            .child(div().font_weight(FontWeight::SEMIBOLD).child(
                                                if staged {
                                                    tr!("Staged", "ステージ済み")
                                                } else {
                                                    tr!("Unstaged", "未ステージ")
                                                },
                                            ))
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
                                                tr!("Unstage All", "すべて解除")
                                            } else {
                                                tr!("Stage All", "すべてステージ")
                                            },
                                            if staged { "minus" } else { "plus" },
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
                                s.child(
                                    muted(tr!("No changes", "変更はありません"))
                                        .px(px(8.))
                                        .py(rems(6. / 16.)),
                                )
                            })
                            .children(self.file_rows(
                                tab,
                                detail,
                                if staged {
                                    FileGroup::Staged
                                } else {
                                    FileGroup::Unstaged
                                },
                                Some(stat_columns),
                                cx,
                            ))
                    })),
            )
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
                .child(muted(tr!("Loading…", "読み込み中…")))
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
            && tab.repo.as_ref().is_some_and(|repo| {
                repo.head == commit.oid && !repo.cherry_pick_in_progress && !repo.rebase_in_progress
            });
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
                                tr!("Changed Files", "変更ファイル")
                            } else if stash {
                                tr!("Stash", "スタッシュ")
                            } else {
                                tr!("Commit", "コミット")
                            }),
                    )
                    .child(div().flex_1())
                    .when(!working && !stash, |s| {
                        s.child(
                            button("edit-commit-message", tr!("Edit", "編集"), "")
                                .text_size(rems(11. / 16.))
                                .opacity(if can_edit { 1. } else { 0.4 })
                                .tooltip(move |_, cx| {
                                    cx.new(|_| {
                                        ToolbarHint(
                                            if can_edit {
                                                tr!(
                                                    "Edit the latest commit message",
                                                    "最新コミットのメッセージを編集"
                                                )
                                            } else {
                                                tr!(
                                                    "Only the current HEAD commit can be edited",
                                                    "現在の最新コミット（HEAD）のみ編集できます"
                                                )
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
                            muted(tr_format!(
                                "{}  ·  parent {}",
                                "{}  ·  親コミット {}",
                                relative_time(commit.timestamp),
                                commit
                                    .parents
                                    .first()
                                    .map(|s| s.chars().take(7).collect::<String>())
                                    .unwrap_or_else(|| tr!("None", "なし").into())
                            ))
                            .text_size(rems(11. / 16.)),
                        ),
                )
                .child(self.message_content(tab, detail, cx))
                .when(
                    !stash && self.session_path.is_some() && !detail.files.is_empty(),
                    |s| {
                        s.child(row().child(self.ai_button(
                            "ai-explain-commit",
                            tr!("Explain Commit with AI", "AIでコミットを解説"),
                            !tab.busy && !tab.loading,
                            ai_window::Scope::Commit,
                            cx,
                        )))
                    },
                )
            })
            .when(stash, |s| {
                let oid = commit.oid.clone();
                s.child(
                    primary(
                        "apply-stash",
                        tr!("Apply This Stash", "このスタッシュを適用"),
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.operate(id, Operation::ApplyStash(oid.clone()), cx)
                    })),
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
                                    .child(tr!("Changed Files", "変更ファイル")),
                            )
                            .child(muted(detail.files.len().to_string()).text_size(rems(10. / 16.)))
                            .child(div().flex_1())
                            .child(self.file_view_switch(cx)),
                    )
                    .when(detail.files.is_empty(), |s| {
                        s.child(
                            muted(if working {
                                tr!("Working tree is clean", "作業ツリーはクリーンです")
                            } else {
                                tr!("No changed files", "変更ファイルはありません")
                            })
                            .py(rems(12. / 16.)),
                        )
                    })
                    .children(self.file_rows(tab, detail, FileGroup::Commit, None, cx)),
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
                .child(muted(tr!("Loading repository…", "リポジトリを読み込み中…")))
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
                self.diff(
                    tab,
                    window.viewport_size().width - px(widths.inspector),
                    window,
                    cx,
                )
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
            .left(px(44.))
            .ml(rems(12. / 16.))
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
            .child(
                muted(tr!(
                    "Choose a branch to check out",
                    "チェックアウトするブランチ"
                ))
                .p(px(8.)),
            )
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
                button("close-branches", tr!("Close", "閉じる"), "x").on_click(cx.listener(
                    |this, _, _, cx| {
                        this.branch_menu = false;
                        cx.notify();
                    },
                )),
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
        self.prepare_history_search(cx);
        if let Some(tab) = self.tabs.iter_mut().find(|tab| Some(tab.id) == self.active) {
            tab.prepare_history(window);
        }
        if self.restore_focus {
            window.focus(&self.focus);
            self.restore_focus = false;
        }
        let placeholder = if self.active.is_none() {
            tr!("Search repositories…", "リポジトリを検索…")
        } else {
            tr!("Search commits…", "コミットを検索…")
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
                    tr!("Working tree is clean", "作業ツリーはクリーンです").into()
                } else {
                    tr_format!("Changed files: {}", "{}ファイルの変更", r.changes.len())
                }
            })
            .unwrap_or_else(|| tr!("Choose a repository", "リポジトリを選択してください").into());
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
                    this.drag_diff_scroll(event.position, window, cx);
                } else {
                    this.history_scroll_drag = None;
                    this.finish_diff_scroll(cx);
                }
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    this.finish_resize(cx);
                    this.finish_diff_text_selection();
                }),
            )
            .on_mouse_up_out(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    this.finish_resize(cx);
                    this.finish_diff_text_selection();
                }),
            )
            .on_action(|_: &FocusNext, w, _| w.focus_next())
            .on_action(|_: &FocusPrevious, w, _| w.focus_prev())
            .on_action(cx.listener(|this, _: &Escape, w, cx| {
                if this.git_action_menu.take().is_some() {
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
            .on_action(cx.listener(Self::copy_diff_text))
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
                            tr!("Running Git…", "Gitを実行中…")
                        } else if t.loading {
                            tr!("Refreshing…", "更新中…")
                        } else {
                            ""
                        }))
                    })
                    .child(muted(tr!("⌘R Refresh", "⌘R 更新")))
                    .child(
                        button("open-settings", tr!("Settings", "設定"), "settings").on_click(
                            cx.listener(|this, _, window, cx| {
                                this.open_settings(&OpenSettings, window, cx)
                            }),
                        ),
                    ),
            )
            .when(self.branch_menu, |s| s.child(self.branch_popup(cx)))
            .when_some(self.notice.as_ref(), |s, notice| {
                s.child(
                    row()
                        .absolute()
                        .bottom(px(44.))
                        .right(px(18.))
                        .max_w(px(640.))
                        .p(px(14.))
                        .gap(rems(12. / 16.))
                        .bg(rgb(if notice.error { 0x422e32 } else { 0x30443b }))
                        .border_1()
                        .border_color(rgb(if notice.error { 0x87595f } else { 0x638b79 }))
                        .rounded(px(8.))
                        .shadow_lg()
                        .child(
                            div()
                                .flex_1()
                                .text_size(rems(12. / 16.))
                                .child(notice.message.clone()),
                        )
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
    }
}

#[cfg(test)]
mod workflow_tests;
