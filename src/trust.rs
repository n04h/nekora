//! Identify a checkout without starting Git or reading repository configuration.
use serde::{Deserialize, Serialize};
use std::{
    fs,
    io::ErrorKind,
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
    time::SystemTime,
};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct DirectoryId {
    device: u64,
    inode: u64,
    created: SystemTime,
}

impl DirectoryId {
    fn read(path: &Path) -> Option<Self> {
        let metadata = fs::metadata(path).ok()?;
        if !metadata.is_dir() {
            return None;
        }
        Some(Self {
            device: metadata.dev(),
            inode: metadata.ino(),
            // An inode can be reused after a checkout is deleted.
            created: metadata.created().ok()?,
        })
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RepositoryIdentity {
    worktree: DirectoryId,
    git_dir: DirectoryId,
    common_dir: Option<DirectoryId>,
}

// A linked worktree uses a .git file pointing to its private Git directory.
// Its commondir file points back to the shared repository. Both may be relative.
fn pointer(path: &Path, prefix: &str) -> Option<PathBuf> {
    let metadata = path.symlink_metadata().ok()?;
    if !metadata.is_file() || metadata.len() > 8192 {
        return None;
    }
    let content = fs::read_to_string(path).ok()?;
    let value = content.strip_prefix(prefix)?.trim_end_matches(['\r', '\n']);
    if value.is_empty() || value.contains(['\0', '\n', '\r']) {
        return None;
    }
    Some(path.parent()?.join(value))
}

impl RepositoryIdentity {
    pub fn discover(path: &Path) -> Option<(&Path, Self)> {
        for root in path.ancestors() {
            match root.join(".git").symlink_metadata() {
                Ok(_) => return Some((root, Self::read(root)?)),
                Err(error) if error.kind() == ErrorKind::NotFound => {}
                Err(_) => return None,
            }
            // Do not inherit trust from an enclosing worktree across a bare repo.
            if root.join("HEAD").is_file() && root.join("objects").is_dir() {
                return None;
            }
        }
        None
    }

    pub fn read(root: &Path) -> Option<Self> {
        if ["GIT_DIR", "GIT_WORK_TREE", "GIT_COMMON_DIR"]
            .iter()
            .any(|key| std::env::var_os(key).is_some())
        {
            return None;
        }
        let dot_git = root.join(".git");
        let git = if dot_git.is_dir() {
            dot_git
        } else {
            pointer(&dot_git, "gitdir: ")?
        };
        let marker = git.join("commondir");
        let common = match marker.symlink_metadata() {
            Ok(_) => Some(pointer(&marker, "")?),
            Err(error) if error.kind() == ErrorKind::NotFound => None,
            Err(_) => return None,
        };
        let shared = common.as_ref().unwrap_or(&git);
        if !git.join("HEAD").is_file()
            || !shared.join("objects").is_dir()
            || !shared.join("refs").is_dir()
        {
            return None;
        }
        Some(Self {
            worktree: DirectoryId::read(root)?,
            git_dir: DirectoryId::read(&git)?,
            common_dir: match common {
                Some(path) => Some(DirectoryId::read(&path)?),
                None => None,
            },
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn linked_worktree_checks_both_private_and_common_directories() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        for dir in [
            "work",
            "private",
            "other",
            "shared/objects",
            "shared/refs",
            "new/objects",
            "new/refs",
        ] {
            fs::create_dir_all(root.join(dir)).unwrap();
        }
        for dir in ["private", "other"] {
            fs::write(root.join(dir).join("HEAD"), "ref: refs/heads/main\n").unwrap();
            fs::write(root.join(dir).join("commondir"), "../shared\n").unwrap();
        }
        let work = root.join("work");
        let marker = work.join(".git");
        fs::write(&marker, "gitdir: ../private\n").unwrap();
        let original = RepositoryIdentity::read(&work).unwrap();
        fs::write(&marker, "gitdir: ../other\n").unwrap();
        assert_ne!(RepositoryIdentity::read(&work).unwrap(), original);
        fs::write(&marker, "gitdir: ../private\n").unwrap();
        fs::write(root.join("private/commondir"), "../new\n").unwrap();
        assert_ne!(RepositoryIdentity::read(&work).unwrap(), original);
        fs::write(root.join("private/commondir"), "../missing\n").unwrap();
        assert!(RepositoryIdentity::read(&work).is_none());
    }

    #[test]
    fn malformed_nested_git_file_does_not_inherit_parent_trust() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        crate::git::run(root, &["init", "-b", "main"]).unwrap();
        let child = root.join("subdir");
        fs::create_dir(&child).unwrap();
        assert_eq!(RepositoryIdentity::discover(&child).unwrap().0, root);
        fs::write(child.join(".git"), "not a Git directory").unwrap();
        assert!(RepositoryIdentity::discover(&child).is_none());
    }
}
