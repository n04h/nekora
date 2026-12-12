use crate::i18n::{LanguagePreference, tr};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
};

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Recent {
    pub path: PathBuf,
    pub branch: String,
    pub subject: String,
    pub opened: i64,
}
#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Session {
    pub recent: Vec<Recent>,
    pub tabs: Vec<PathBuf>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub commit_drafts: BTreeMap<PathBuf, String>,
    #[serde(default)]
    pub panels: PanelWidths,
    #[serde(default)]
    pub appearance: Appearance,
    #[serde(default)]
    pub file_view: crate::file_tree::View,
    #[serde(default)]
    pub language: LanguagePreference,
    // Last local snapshot, excluding any changes made by other instances.
    #[serde(skip)]
    pub(crate) baseline: Option<Box<Session>>,
}

#[derive(Clone, Copy, Serialize, Deserialize)]
#[serde(default)]
pub struct Appearance {
    pub font_size: u8,
}
impl Default for Appearance {
    fn default() -> Self {
        Self { font_size: 13 }
    }
}
impl Appearance {
    pub fn font_size(self) -> u8 {
        self.font_size.clamp(11, 18)
    }
}

#[derive(Clone, Copy, Serialize, Deserialize)]
pub struct PanelWidths {
    pub sidebar: f32,
    pub inspector: f32,
}
impl Default for PanelWidths {
    fn default() -> Self {
        Self {
            sidebar: 244.,
            inspector: 344.,
        }
    }
}
impl PanelWidths {
    pub const SIDEBAR_MIN: f32 = 180.;
    pub const INSPECTOR_MIN: f32 = 260.;
    pub const CENTER_MIN: f32 = 320.;

    /// Constrain the displayed sizes without losing preferences when a window shrinks.
    pub fn fit(self, viewport: f32, sidebar_visible: bool) -> Self {
        let defaults = Self::default();
        let valid = |value: f32, fallback: f32| if value.is_finite() { value } else { fallback };
        let sidebar_min = if sidebar_visible {
            Self::SIDEBAR_MIN
        } else {
            0.
        };
        let sidebar = if sidebar_visible {
            valid(self.sidebar, defaults.sidebar).max(sidebar_min)
        } else {
            0.
        };
        let inspector = valid(self.inspector, defaults.inspector).max(Self::INSPECTOR_MIN);
        let extra = (sidebar - sidebar_min) + (inspector - Self::INSPECTOR_MIN);
        let available = (viewport - Self::CENTER_MIN - sidebar_min - Self::INSPECTOR_MIN).max(0.);
        let scale = if extra > 0. {
            (available / extra).min(1.)
        } else {
            1.
        };
        Self {
            sidebar: sidebar_min + (sidebar - sidebar_min) * scale,
            inspector: Self::INSPECTOR_MIN + (inspector - Self::INSPECTOR_MIN) * scale,
        }
    }
}
impl Session {
    pub fn path() -> Option<PathBuf> {
        Some(dirs::data_local_dir()?.join("Nekora/session.json"))
    }
    pub fn load_from(path: &Path) -> Self {
        let mut session = Self::read(path).unwrap_or_default();
        session.baseline = Some(Box::new(session.clone()));
        session
    }

    fn read(path: &Path) -> anyhow::Result<Self> {
        let data = match std::fs::read(path) {
            Ok(data) => data,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Self::default()),
            Err(e) => return Err(e.into()),
        };
        if let Ok(session) = serde_json::from_slice(&data) {
            return Ok(session);
        }
        // Recover valid fields independently. Do not replace syntactically invalid JSON on save.
        let data: serde_json::Value = serde_json::from_slice(&data)?;
        anyhow::ensure!(data.is_object(), "Invalid session data");
        let panels = &data["panels"];
        let defaults = PanelWidths::default();
        Ok(Self {
            recent: data["recent"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|item| Recent::deserialize(item).ok())
                .collect(),
            tabs: data["tabs"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|item| item.as_str().map(PathBuf::from))
                .collect(),
            commit_drafts: data["commit_drafts"]
                .as_object()
                .into_iter()
                .flatten()
                .filter_map(|(key, draft)| Some((PathBuf::from(key), draft.as_str()?.to_owned())))
                .collect(),
            panels: PanelWidths {
                sidebar: f32::deserialize(&panels["sidebar"]).unwrap_or(defaults.sidebar),
                inspector: f32::deserialize(&panels["inspector"]).unwrap_or(defaults.inspector),
            },
            appearance: Appearance::deserialize(&data["appearance"]).unwrap_or_default(),
            file_view: crate::file_tree::View::deserialize(&data["file_view"]).unwrap_or_default(),
            language: LanguagePreference::deserialize(&data["language"]).unwrap_or_default(),
            baseline: None,
        })
    }
    pub fn remember(&mut self, path: &Path, branch: &str, subject: &str) {
        self.recent.retain(|r| r.path != path);
        self.recent.insert(
            0,
            Recent {
                path: path.into(),
                branch: branch.into(),
                subject: subject.into(),
                opened: chrono::Utc::now().timestamp(),
            },
        );
        self.recent.truncate(20);
    }
    fn merge_into(&self, base: &Self, disk: &mut Self) -> anyhow::Result<()> {
        for path in base.commit_drafts.keys().chain(self.commit_drafts.keys()) {
            let old = base.commit_drafts.get(path);
            let new = self.commit_drafts.get(path);
            if old == new || disk.commit_drafts.get(path) == new {
                continue;
            }
            anyhow::ensure!(
                disk.commit_drafts.get(path) == old,
                "{}",
                tr!(
                    "Another window changed the same draft. Copy your draft before reopening.",
                    "別のウィンドウで同じ下書きが変更されました。下書きをコピーしてから開き直してください。"
                )
            );
            if let Some(draft) = new {
                disk.commit_drafts.insert(path.clone(), draft.clone());
            } else {
                disk.commit_drafts.remove(path);
            }
        }
        if self.tabs != base.tabs {
            disk.tabs
                .retain(|p| !base.tabs.contains(p) || self.tabs.contains(p));
            for path in &self.tabs {
                if !base.tabs.contains(path) && !disk.tabs.contains(path) {
                    disk.tabs.push(path.clone());
                }
            }
        }
        for recent in self
            .recent
            .iter()
            .rev()
            .filter(|r| !base.recent.contains(r))
        {
            disk.recent.retain(|r| r.path != recent.path);
            disk.recent.insert(0, recent.clone());
        }
        disk.recent.truncate(20);
        if self.panels.sidebar != base.panels.sidebar {
            disk.panels.sidebar = self.panels.sidebar;
        }
        if self.panels.inspector != base.panels.inspector {
            disk.panels.inspector = self.panels.inspector;
        }
        if self.appearance.font_size != base.appearance.font_size {
            disk.appearance = self.appearance;
        }
        if self.language != base.language {
            disk.language = self.language;
        }
        if self.file_view != base.file_view {
            disk.file_view = self.file_view;
        }
        Ok(())
    }

    pub fn save_to(&mut self, path: &Path) -> anyhow::Result<()> {
        let directory = path.parent().expect("session path has a directory");
        std::fs::create_dir_all(directory)?;
        // Lock the stable directory inode: persist replaces the session file itself.
        let lock = std::fs::File::open(directory)?;
        lock.lock()?;
        let mut disk;
        let contents = if let Some(base) = &self.baseline {
            disk = Self::read(path)?;
            self.merge_into(base, &mut disk)?;
            &disk
        } else {
            &*self
        };
        let mut snapshot = tempfile::NamedTempFile::new_in(directory)?;
        std::io::Write::write_all(&mut snapshot, &serde_json::to_vec_pretty(contents)?)?;
        snapshot.persist(path)?;
        self.baseline = None;
        self.baseline = Some(Box::new(self.clone()));
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn followup_bad_preference_keeps_valid_session_data() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("session.json");
        std::fs::write(
            &path,
            r#"{
            "recent":[], "tabs":["/repo"], "appearance":{"font_size":"bad"},
            "panels":{"sidebar":300, "inspector":null}, "language":"japanese",
            "commit_drafts":{"/repo":"draft", "/bad":42}
        }"#,
        )
        .unwrap();
        let session = Session::load_from(&path);
        assert_eq!(session.tabs, [PathBuf::from("/repo")]);
        assert_eq!(session.appearance.font_size(), 13);
        assert_eq!(session.panels.sidebar, 300.);
        assert_eq!(session.panels.inspector, PanelWidths::default().inspector);
        assert_eq!(session.language, LanguagePreference::Japanese);
        assert_eq!(session.commit_drafts[Path::new("/repo")], "draft");
    }

    #[test]
    fn followup_independent_sessions_keep_each_others_changes() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("session.json");
        let mut first = Session::load_from(&path);
        let mut second = Session::load_from(&path);
        first.commit_drafts.insert("/a".into(), "A".into());
        first.language = LanguagePreference::Japanese;
        first.save_to(&path).unwrap();
        second.commit_drafts.insert("/b".into(), "B".into());
        second.appearance.font_size = 16;
        second.save_to(&path).unwrap();
        first.panels.sidebar = 320.;
        first.save_to(&path).unwrap();
        let saved = Session::load_from(&path);
        assert_eq!(saved.commit_drafts[Path::new("/a")], "A");
        assert_eq!(saved.commit_drafts[Path::new("/b")], "B");
        assert_eq!(saved.appearance.font_size, 16);
        assert_eq!(saved.language, LanguagePreference::Japanese);
        assert_eq!(saved.panels.sidebar, 320.);
    }

    #[test]
    fn same_draft_conflicts_and_corrupt_json_never_overwrite_the_file() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("session.json");
        let mut first = Session::load_from(&path);
        let mut second = Session::load_from(&path);
        first.commit_drafts.insert("/repo".into(), "one".into());
        second.commit_drafts.insert("/repo".into(), "two".into());
        first.save_to(&path).unwrap();
        assert!(second.save_to(&path).is_err());
        assert_eq!(
            Session::load_from(&path).commit_drafts[Path::new("/repo")],
            "one"
        );
        assert_eq!(second.commit_drafts[Path::new("/repo")], "two");
        std::fs::write(&path, b"{").unwrap();
        assert!(Session::load_from(&path).save_to(&path).is_err());
        assert_eq!(std::fs::read(&path).unwrap(), b"{");
    }

    #[test]
    fn concurrent_instances_keep_independent_drafts() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("session.json");
        let start = std::sync::Barrier::new(4);
        std::thread::scope(|scope| {
            for i in 0..4 {
                let (path, start) = (&path, &start);
                scope.spawn(move || {
                    let mut session = Session::load_from(path);
                    let repo = PathBuf::from(format!("/repo-{i}"));
                    session.tabs.push(repo.clone());
                    session.commit_drafts.insert(repo, format!("draft {i}"));
                    start.wait();
                    session.save_to(path).unwrap();
                });
            }
        });
        let saved = Session::load_from(&path);
        assert_eq!(saved.commit_drafts.len(), 4);
        assert_eq!(saved.tabs.len(), 4);
    }

    #[test]
    fn old_sessions_load_and_panel_preferences_round_trip() {
        let mut session: Session = serde_json::from_str(r#"{"recent":[],"tabs":[]}"#).unwrap();
        assert_eq!(session.panels.sidebar, 244.);
        assert_eq!(session.appearance.font_size(), 13);
        assert!(session.file_view == crate::file_tree::View::List);
        assert_eq!(session.language, LanguagePreference::System);
        assert!(session.commit_drafts.is_empty());
        let repo = PathBuf::from("/tmp/日本語の作業ツリー");
        session
            .commit_drafts
            .insert(repo.clone(), "件名\n本文".into());
        session.file_view = crate::file_tree::View::Tree;
        session.language = LanguagePreference::Japanese;
        session.appearance.font_size = 17;
        session.panels = PanelWidths {
            sidebar: 310.,
            inspector: 470.,
        };
        let loaded: Session =
            serde_json::from_slice(&serde_json::to_vec(&session).unwrap()).unwrap();
        assert_eq!(loaded.commit_drafts.get(&repo).unwrap(), "件名\n本文");
        assert_eq!(loaded.panels.sidebar, 310.);
        assert_eq!(loaded.panels.inspector, 470.);
        assert_eq!(loaded.appearance.font_size(), 17);
        assert!(loaded.file_view == crate::file_tree::View::Tree);
        assert_eq!(loaded.language, LanguagePreference::Japanese);
    }

    #[test]
    fn concurrent_session_writes_publish_complete_snapshots() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("session.json");
        let start = std::sync::Barrier::new(4);
        std::thread::scope(|scope| {
            for index in 0..4 {
                let (path, start) = (&path, &start);
                scope.spawn(move || {
                    let mut session = Session {
                        tabs: vec![PathBuf::from(format!("repo-{index}"))],
                        ..Default::default()
                    };
                    start.wait();
                    for _ in 0..8 {
                        session.save_to(path).unwrap();
                        let stored: Session =
                            serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap();
                        assert_eq!(stored.tabs.len(), 1);
                    }
                });
            }
        });
        assert_eq!(std::fs::read_dir(temp.path()).unwrap().count(), 1);
    }

    #[test]
    fn font_preferences_are_bounded_and_missing_fields_use_defaults() {
        let appearance: Appearance = serde_json::from_str("{}").unwrap();
        assert_eq!(appearance.font_size(), 13);
        assert_eq!(Appearance { font_size: 0 }.font_size(), 11);
        assert_eq!(Appearance { font_size: 255 }.font_size(), 18);
    }

    #[test]
    fn shrinking_window_preserves_center_and_hidden_sidebar_releases_space() {
        let preferred = PanelWidths {
            sidebar: 400.,
            inspector: 600.,
        };
        let fitted = preferred.fit(1100., true);
        assert!((1100. - fitted.sidebar - fitted.inspector - PanelWidths::CENTER_MIN).abs() < 0.01);
        assert!(fitted.sidebar >= PanelWidths::SIDEBAR_MIN);
        assert!(fitted.inspector >= PanelWidths::INSPECTOR_MIN);
        let diff = preferred.fit(1100., false);
        assert_eq!(diff.sidebar, 0.);
        assert_eq!(diff.inspector, 600.);
        assert_eq!(preferred.fit(1500., true).sidebar, 400.);
    }
}
