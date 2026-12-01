use crate::i18n::LanguagePreference;
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
};

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Recent {
    pub path: PathBuf,
    pub branch: String,
    pub subject: String,
    pub opened: i64,
}
#[derive(Default, Serialize, Deserialize)]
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
        std::fs::read(path)
            .ok()
            .and_then(|d| serde_json::from_slice(&d).ok())
            .unwrap_or_default()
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
    pub fn save_to(&self, path: &Path) -> anyhow::Result<()> {
        let directory = path.parent().expect("session path has a directory");
        std::fs::create_dir_all(directory)?;
        // Each instance writes a complete snapshot before replacing the shared session.
        let mut snapshot = tempfile::NamedTempFile::new_in(directory)?;
        std::io::Write::write_all(&mut snapshot, &serde_json::to_vec_pretty(self)?)?;
        snapshot.persist(path)?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
                    let session = Session {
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
