use crate::git::Branch;
use std::collections::{BTreeMap, HashSet};

#[derive(Default)]
struct Node {
    children: BTreeMap<String, Node>,
    branch: Option<usize>,
    count: usize,
}

pub struct Entry {
    pub name: String,
    pub path: String,
    pub depth: usize,
    pub branch: Option<usize>,
    pub count: usize,
}

#[derive(Default)]
pub struct Section {
    pub count: usize,
    pub rows: Vec<Entry>,
}

/// Keep the original branch index so display abbreviations never change the Git target.
pub fn section(branches: &[Branch], remote: bool, expanded: &HashSet<(bool, String)>) -> Section {
    let mut root = Node::default();
    let mut count = 0;
    for (index, branch) in branches
        .iter()
        .enumerate()
        .filter(|(_, b)| b.remote == remote)
    {
        count += 1;
        let mut node = &mut root;
        for part in branch.name.split('/') {
            node = node.children.entry(part.to_owned()).or_default();
            node.count += 1;
        }
        node.branch = Some(index);
    }
    let mut result = Vec::new();
    flatten(&root, "", 0, remote, expanded, &mut result);
    Section {
        count,
        rows: result,
    }
}

fn flatten(
    node: &Node,
    prefix: &str,
    depth: usize,
    remote: bool,
    expanded: &HashSet<(bool, String)>,
    result: &mut Vec<Entry>,
) {
    // Folders first, then leaves, alphabetically within each group.
    for folder in [true, false] {
        for (name, child) in &node.children {
            if !child.children.is_empty() != folder {
                continue;
            }
            let path = if prefix.is_empty() {
                name.clone()
            } else {
                format!("{prefix}/{name}")
            };
            result.push(Entry {
                name: name.clone(),
                path: path.clone(),
                depth,
                branch: child.branch,
                count: child.count,
            });
            if folder && expanded.contains(&(remote, path.clone())) {
                flatten(child, &path, depth + 1, remote, expanded, result);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn branch(name: &str, remote: bool) -> Branch {
        Branch {
            name: name.into(),
            oid: format!("oid-{name}"),
            remote,
        }
    }

    #[test]
    fn nested_folders_preserve_targets_and_collapse_descendants() {
        let branches = vec![
            branch("feature/auth/login", false),
            branch("main", false),
            branch("feature/auth/logout", false),
            branch("feature/ui", false),
        ];
        let mut expanded = HashSet::new();
        let local = section(&branches, false, &expanded);
        assert_eq!(local.count, 4);
        let rows = local.rows;
        assert_eq!(
            rows.iter().map(|r| r.name.as_str()).collect::<Vec<_>>(),
            ["feature", "main"]
        );
        assert_eq!(rows[0].count, 3);
        expanded.insert((false, "feature".into()));
        expanded.insert((false, "feature/auth".into()));
        let rows = section(&branches, false, &expanded).rows;
        let login = rows.iter().find(|r| r.name == "login").unwrap();
        assert_eq!(login.depth, 2);
        assert_eq!(login.path, "feature/auth/login");
        assert_eq!(login.branch, Some(0));
        assert_eq!(
            rows.iter().find(|r| r.name == "logout").unwrap().branch,
            Some(2)
        );
        expanded.remove(&(false, "feature".into()));
        assert_eq!(section(&branches, false, &expanded).rows.len(), 2);
    }

    #[test]
    fn remote_and_local_expansion_are_independent() {
        let branches = vec![
            branch("origin/main", true),
            branch("origin/fix/api", true),
            branch("upstream/main", true),
            branch("origin/local", false),
        ];
        let expanded = HashSet::from([(false, "origin".into()), (true, "origin".into())]);
        let rows = section(&branches, true, &expanded).rows;
        assert_eq!(
            rows.iter().map(|r| r.path.as_str()).collect::<Vec<_>>(),
            ["origin", "origin/fix", "origin/main", "upstream"]
        );
        assert_eq!(rows[0].count, 2);
        assert_eq!(section(&branches, false, &HashSet::new()).rows.len(), 1);
        assert_eq!(section(&branches, false, &expanded).rows[1].branch, Some(3));
    }
}
