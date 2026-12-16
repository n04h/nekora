mod ai;
mod branch_tree;
mod diff;
mod file_tree;
mod git;
mod graph;
mod i18n;
mod image_preview;
mod input;
mod markdown_preview;
mod state;
mod trust;
mod ui;
#[cfg(feature = "sparkle")]
mod updater;
#[cfg(feature = "sparkle")]
gpui::actions!(nekora, [CheckForUpdates]);
use crate::i18n::tr;
use gpui::*;
use rust_embed::RustEmbed;
use std::{borrow::Cow, path::PathBuf};

#[derive(RustEmbed)]
#[folder = "assets/"]
struct Assets;
impl AssetSource for Assets {
    fn load(&self, path: &str) -> anyhow::Result<Option<Cow<'static, [u8]>>> {
        Ok(Self::get(path).map(|f| f.data))
    }
    fn list(&self, path: &str) -> anyhow::Result<Vec<SharedString>> {
        Ok(Self::iter()
            .filter(|p| p.starts_with(path))
            .map(|p| p.to_string().into())
            .collect())
    }
}
fn bind_keys(cx: &mut App) {
    input::bind_keys(cx);
    cx.bind_keys([
        KeyBinding::new("tab", ui::FocusNext, None),
        KeyBinding::new("shift-tab", ui::FocusPrevious, None),
        KeyBinding::new("escape", ui::Escape, None),
        KeyBinding::new("cmd-,", ui::OpenSettings, None),
        KeyBinding::new("cmd-o", ui::OpenRepository, None),
        KeyBinding::new("cmd-r", ui::Refresh, None),
        KeyBinding::new("cmd-b", ui::ToggleSidebar, None),
        KeyBinding::new("cmd-f", ui::Search, None),
        KeyBinding::new("cmd-c", input::Copy, Some("Nekora")),
        KeyBinding::new("cmd-1", ui::GoHome, None),
        KeyBinding::new("cmd-w", ui::CloseTab, None),
        KeyBinding::new("cmd-q", ui::Quit, None),
    ]);
}

fn main() {
    let mut session_enabled = true;
    let mut paths = Vec::new();
    let mut args = std::env::args_os().skip(1);
    while let Some(arg) = args.next() {
        if arg == "--no-session" {
            session_enabled = false;
        } else if arg == "-AppleLanguages" {
            // macOS reads this launch preference separately from repository arguments.
            args.next();
        } else {
            paths.push(PathBuf::from(arg));
        }
    }
    let session_path = session_enabled.then(state::Session::path).flatten();
    let session = session_path
        .as_deref()
        .map(state::Session::load_from)
        .unwrap_or_default();
    #[cfg(target_os = "macos")]
    i18n::configure(session.language);
    Application::new()
        .with_assets(Assets)
        .run(move |cx: &mut App| {
            bind_keys(cx);
            cx.on_action(|_: &ui::Quit, cx| cx.quit());
            #[cfg(feature = "sparkle")]
            {
                updater::start();
                cx.on_action(|_: &CheckForUpdates, _| updater::check());
            }
            cx.set_menus(vec![Menu {
                name: "Nekora".into(),
                items: vec![
                    MenuItem::action(
                        tr!("Open Repository", "リポジトリを開く"),
                        ui::OpenRepository,
                    ),
                    MenuItem::action(tr!("Settings…", "設定…"), ui::OpenSettings),
                    #[cfg(feature = "sparkle")]
                    MenuItem::action(
                        tr!("Check for Updates…", "アップデートを確認…"),
                        CheckForUpdates,
                    ),
                    MenuItem::separator(),
                    MenuItem::action(tr!("Quit Nekora", "Nekoraを終了"), ui::Quit),
                ],
            }]);
            let bounds = Bounds::centered(None, size(px(1440.), px(960.)), cx);
            let main_window = cx
                .open_window(
                    WindowOptions {
                        window_bounds: Some(WindowBounds::Windowed(bounds)),
                        window_min_size: Some(size(px(1100.), px(700.))),
                        titlebar: Some(TitlebarOptions {
                            title: Some("Nekora".into()),
                            appears_transparent: true,
                            traffic_light_position: Some(point(px(16.), px(16.))),
                        }),
                        ..Default::default()
                    },
                    |window, cx| {
                        cx.new(|cx| ui::Nekora::new(paths, session, session_path, window, cx))
                    },
                )
                .expect(tr!(
                    "Could not open the window",
                    "ウィンドウを開けませんでした"
                ));
            cx.on_window_closed(move |cx| {
                if !cx.windows().contains(&main_window.into()) {
                    cx.quit();
                }
            })
            .detach();
            cx.activate(true);
        });
}
