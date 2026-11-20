use crate::git::FileChange;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashSet};

#[derive(Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum View {
    #[default]
    List,
    Tree,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Group {
    Commit,
    Unstaged,
    Staged,
}
impl Group {
    pub fn staged(self) -> Option<bool> {
        match self {
            Self::Commit => None,
            Self::Unstaged => Some(false),
            Self::Staged => Some(true),
        }
    }
    pub fn key(self) -> &'static str {
        match self {
            Self::Commit => "commit",
            Self::Unstaged => "unstaged",
            Self::Staged => "staged",
        }
    }
    fn includes(self, file: &FileChange) -> bool {
        match self {
            Self::Commit => true,
            Self::Unstaged => file.unstaged,
            Self::Staged => file.staged,
        }
    }
}

pub struct Entry {
    pub name: String,
    pub path: String,
    pub depth: usize,
    pub file: Option<usize>,
    pub count: usize,
}

#[derive(Default)]
struct Node {
    folders: BTreeMap<String, Node>,
    files: Vec<(String, usize)>,
    count: usize,
}

/// Display paths without changing the source indices used for diff and Git operations.
pub fn entries(
    files: &[FileChange],
    group: Group,
    view: View,
    collapsed: &HashSet<(Group, String)>,
) -> Vec<Entry> {
    let mut root = Node::default();
    let mut result = Vec::new();
    for (index, file) in files.iter().enumerate().filter(|(_, f)| group.includes(f)) {
        if view == View::List {
            result.push(Entry {
                name: file.path.clone(),
                path: file.path.clone(),
                depth: 0,
                file: Some(index),
                count: 1,
            });
            continue;
        }
        let parts: Vec<_> = file.path.split('/').collect();
        let mut node = &mut root;
        for part in &parts[..parts.len() - 1] {
            node = node.folders.entry((*part).into()).or_default();
            node.count += 1;
        }
        node.files.push((parts.last().unwrap().to_string(), index));
    }
    if view == View::Tree {
        flatten(&root, "", 0, group, collapsed, &mut result);
    }
    result
}

fn flatten(
    node: &Node,
    prefix: &str,
    depth: usize,
    group: Group,
    collapsed: &HashSet<(Group, String)>,
    result: &mut Vec<Entry>,
) {
    let path = |name: &str| {
        if prefix.is_empty() {
            name.to_owned()
        } else {
            format!("{prefix}/{name}")
        }
    };
    for (name, child) in &node.folders {
        let path = path(name);
        result.push(Entry {
            name: name.clone(),
            path: path.clone(),
            depth,
            file: None,
            count: child.count,
        });
        if !collapsed.contains(&(group, path.clone())) {
            flatten(child, &path, depth + 1, group, collapsed, result);
        }
    }
    let mut files: Vec<_> = node.files.iter().collect();
    files.sort_by(|a, b| a.0.cmp(&b.0));
    for (name, index) in files {
        result.push(Entry {
            name: name.clone(),
            path: path(name),
            depth,
            file: Some(*index),
            count: 1,
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn file(path: &str, staged: bool, unstaged: bool) -> FileChange {
        FileChange {
            path: path.into(),
            staged,
            unstaged,
            ..Default::default()
        }
    }

    #[test]
    fn nested_paths_and_duplicate_names_keep_original_file_targets() {
        let files = vec![
            file("src/ui/main.rs", false, true),
            file("README.md", false, true),
            file("tests/main.rs", false, true),
            file("src/lib.rs", false, true),
        ];
        let rows = entries(&files, Group::Commit, View::Tree, &HashSet::new());
        assert_eq!(
            rows.iter().map(|e| e.path.as_str()).collect::<Vec<_>>(),
            [
                "src",
                "src/ui",
                "src/ui/main.rs",
                "src/lib.rs",
                "tests",
                "tests/main.rs",
                "README.md"
            ]
        );
        assert_eq!(rows[0].count, 2);
        assert_eq!((rows[2].depth, rows[2].file), (2, Some(0)));
        assert_eq!(rows[5].file, Some(2));
        let list = entries(&files, Group::Commit, View::List, &HashSet::new());
        assert_eq!(
            list.iter().map(|e| e.file.unwrap()).collect::<Vec<_>>(),
            [0, 1, 2, 3]
        );
        assert_eq!(list[0].name, "src/ui/main.rs");
    }

    #[test]
    fn staged_and_unstaged_trees_filter_files_and_collapse_independently() {
        let files = vec![
            file("src/both.rs", true, true),
            file("src/staged.rs", true, false),
            file("src/working.rs", false, true),
        ];
        let collapsed = HashSet::from([(Group::Unstaged, "src".into())]);
        assert_eq!(
            entries(&files, Group::Unstaged, View::Tree, &collapsed).len(),
            1
        );
        let staged = entries(&files, Group::Staged, View::Tree, &collapsed);
        assert_eq!(
            staged.iter().filter_map(|e| e.file).collect::<Vec<_>>(),
            [0, 1]
        );
        assert_eq!(staged[0].count, 2);
        let working = entries(&files, Group::Unstaged, View::List, &collapsed);
        assert_eq!(
            working.iter().filter_map(|e| e.file).collect::<Vec<_>>(),
            [0, 2]
        );
        assert_eq!(
            entries(&files, Group::Commit, View::Tree, &collapsed).len(),
            4
        );
    }

    #[test]
    fn type_changes_and_unusual_paths_keep_distinct_files_and_folders() {
        let files = vec![
            file("entry", true, false),
            file("entry/日本語 file\n.txt", true, false),
            file("old.txt", true, false),
        ];
        let rows = entries(&files, Group::Commit, View::Tree, &HashSet::new());
        assert_eq!(rows[0].file, None);
        assert_eq!(rows[1].path, files[1].path);
        assert_eq!(rows[1].file, Some(1));
        assert_eq!(rows[2].path, "entry");
        assert_eq!(rows[2].file, Some(0));
    }
}
