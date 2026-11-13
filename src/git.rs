//! Git is invoked with separate arguments, literal pathspecs and no shell.
use anyhow::{Context, Result, bail};
use std::{
    io::{BufRead, BufReader},
    path::{Path, PathBuf},
    process::{Command, Stdio},
};

#[derive(Clone, Debug, Default)]
pub struct Commit {
    pub oid: String,
    pub parents: Vec<String>,
    pub author: String,
    pub email: String,
    pub timestamp: i64,
    pub subject: String,
    pub body: String,
    pub refs: Vec<String>,
}
#[derive(Clone, Debug)]
pub struct Branch {
    pub name: String,
    pub oid: String,
    pub remote: bool,
}
#[derive(Clone, Debug)]
pub struct Stash {
    pub name: String,
    pub oid: String,
    pub subject: String,
}
#[derive(Clone, Debug, Default)]
pub struct Worktree {
    pub path: PathBuf,
    pub branch: String,
    pub locked: bool,
}
#[derive(Clone, Debug, Default)]
pub struct FileChange {
    pub path: String,
    pub old_path: Option<String>,
    pub status: String,
    pub added: String,
    pub deleted: String,
    pub staged: bool,
    pub unstaged: bool,
    pub stash_untracked: bool,
}
#[derive(Clone, Debug)]
pub struct Repository {
    pub path: PathBuf,
    pub name: String,
    pub branch: String,
    pub head: String,
    pub commits: Vec<Commit>,
    pub branches: Vec<Branch>,
    pub tags: Vec<(String, String)>,
    pub stashes: Vec<Stash>,
    pub worktrees: Vec<Worktree>,
    pub changes: Vec<FileChange>,
    pub remotes: Vec<String>,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Selection {
    Commit(String),
    Working,
    Stash(String),
}
#[derive(Clone, Debug)]
pub struct Detail {
    pub commit: Commit,
    pub files: Vec<FileChange>,
}

fn command(path: &Path, args: &[&str]) -> Command {
    let mut c = Command::new("git");
    c.arg("--no-pager")
        .arg("-c")
        .arg("color.ui=false")
        .arg("-C")
        .arg(path)
        .args(args)
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_OPTIONAL_LOCKS", "0")
        .stdin(Stdio::null());
    // Stash internally uses magic pathspecs for cleanup; do not change its semantics.
    if matches!(
        args.first(),
        Some(&"diff" | &"add" | &"restore" | &"rm" | &"mv" | &"status")
    ) {
        c.env("GIT_LITERAL_PATHSPECS", "1");
    }
    c
}
pub fn run(path: &Path, args: &[&str]) -> Result<Vec<u8>> {
    let output = command(path, args)
        .output()
        .context("Gitを起動できませんでした")?;
    if !output.status.success() {
        bail!("{}", String::from_utf8_lossy(&output.stderr).trim());
    }
    Ok(output.stdout)
}
fn text(path: &Path, args: &[&str]) -> Result<String> {
    Ok(String::from_utf8_lossy(&run(path, args)?)
        .trim_end()
        .to_string())
}
fn has_head(path: &Path) -> bool {
    run(path, &["rev-parse", "--verify", "HEAD"]).is_ok()
}
fn commits(path: &Path, args: &[&str]) -> Result<Vec<Commit>> {
    let raw = run(path, args)?;
    let fields: Vec<_> = raw.split(|c| *c == 0).collect();
    let mut result = Vec::new();
    for f in fields.as_chunks::<8>().0 {
        let s = |i: usize| String::from_utf8_lossy(f[i]).to_string();
        result.push(Commit {
            oid: s(0).trim().into(),
            parents: s(1).split_whitespace().map(str::to_owned).collect(),
            author: s(2),
            email: s(3),
            timestamp: s(4).parse().unwrap_or(0),
            subject: s(5),
            body: s(6).trim().into(),
            refs: s(7)
                .split(", ")
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
                .collect(),
        });
    }
    Ok(result)
}
const FORMAT: &str = "--format=%H%x00%P%x00%an%x00%ae%x00%at%x00%s%x00%b%x00%D%x00";

/// Keep a bounded window of the same all-refs graph when a ref is older than
/// the initial 500 commits. Stream IDs to avoid retaining the entire history.
pub fn history_at(path: &Path, oid: &str) -> Result<Vec<Commit>> {
    let oid = text(
        path,
        &["rev-parse", "--verify", &format!("{oid}^{{commit}}")],
    )?;
    let mut child = command(
        path,
        &[
            "rev-list",
            "--exclude=refs/stash",
            "--all",
            "--topo-order",
            "HEAD",
        ],
    )
    .stdout(Stdio::piped())
    .stderr(Stdio::null())
    .spawn()
    .context("履歴を読み込めませんでした")?;
    let found = (|| -> Result<Option<usize>> {
        for (index, line) in BufReader::new(child.stdout.take().unwrap())
            .lines()
            .enumerate()
        {
            if line? == oid {
                return Ok(Some(index));
            }
        }
        Ok(None)
    })();
    // Reap the process even on a read error or an early match.
    let _ = child.kill();
    let _ = child.wait();
    let index =
        found?.context("選択したコミットが履歴に見つかりません。⌘Rで再読み込みしてください。")?;
    let history = commits(
        path,
        &[
            "log",
            "--exclude=refs/stash",
            "--all",
            "--topo-order",
            &format!("--skip={}", index.saturating_sub(100)),
            "-n",
            "500",
            FORMAT,
            "HEAD",
        ],
    )?;
    if !history.iter().any(|c| c.oid == oid) {
        bail!("履歴が変更されました。⌘Rで再読み込みしてください。");
    }
    Ok(history)
}

pub fn load(path: &Path) -> Result<Repository> {
    let root = text(path, &["rev-parse", "--show-toplevel"])?;
    let path = PathBuf::from(root);
    let branch = text(&path, &["symbolic-ref", "--short", "HEAD"])
        .unwrap_or_else(|_| "detached HEAD".into());
    let head = text(&path, &["rev-parse", "--verify", "HEAD"]).unwrap_or_default();
    let log = if has_head(&path) {
        commits(
            &path,
            &[
                "log",
                "--exclude=refs/stash",
                "--all",
                "--topo-order",
                "-n",
                "500",
                FORMAT,
                "HEAD",
            ],
        )?
    } else {
        vec![]
    };
    let refs = text(
        &path,
        &[
            "for-each-ref",
            "--format=%(refname)%09%(objectname)",
            "refs/heads",
            "refs/remotes",
            "refs/tags",
        ],
    )?;
    let mut branches = Vec::new();
    let mut tags = Vec::new();
    for line in refs.lines() {
        if let Some((r, oid)) = line.split_once('\t') {
            if let Some(name) = r.strip_prefix("refs/tags/") {
                tags.push((name.into(), oid.into()));
            } else if !r.ends_with("/HEAD") {
                branches.push(Branch {
                    name: r
                        .trim_start_matches("refs/heads/")
                        .trim_start_matches("refs/remotes/")
                        .into(),
                    oid: oid.into(),
                    remote: r.starts_with("refs/remotes/"),
                });
            }
        }
    }
    let stashes = text(&path, &["stash", "list", "--format=%gd%x09%H%x09%gs"])?
        .lines()
        .filter_map(|l| {
            let f: Vec<_> = l.splitn(3, '\t').collect();
            (f.len() == 3).then(|| Stash {
                name: f[0].into(),
                oid: f[1].into(),
                subject: f[2].into(),
            })
        })
        .collect();
    let wt = run(&path, &["worktree", "list", "--porcelain", "-z"])?;
    let mut worktrees = Vec::new();
    let mut current = Worktree::default();
    for part in wt.split(|b| *b == 0) {
        let s = String::from_utf8_lossy(part);
        if s.is_empty() {
            if !current.path.as_os_str().is_empty() {
                worktrees.push(std::mem::take(&mut current));
            }
        } else if let Some(p) = s.strip_prefix("worktree ") {
            current.path = p.into();
        } else if let Some(b) = s.strip_prefix("branch ") {
            current.branch = b.trim_start_matches("refs/heads/").into();
        } else if s.starts_with("locked") {
            current.locked = true;
        } else if s == "detached" {
            current.branch = "detached HEAD".into();
        }
    }
    let changes = status(&path)?;
    let remotes = text(&path, &["remote"])?
        .lines()
        .map(str::to_owned)
        .collect();
    Ok(Repository {
        name: path
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .into(),
        path,
        branch,
        head,
        commits: log,
        branches,
        tags,
        stashes,
        worktrees,
        changes,
        remotes,
    })
}
pub fn status(path: &Path) -> Result<Vec<FileChange>> {
    let raw = run(
        path,
        &["status", "--porcelain=v1", "-z", "--untracked-files=all"],
    )?;
    let mut parts = raw.split(|b| *b == 0);
    let mut files = Vec::new();
    while let Some(p) = parts.next() {
        if p.len() < 4 {
            continue;
        }
        let x = p[0] as char;
        let y = p[1] as char;
        let old_path = if x == 'R' || x == 'C' || y == 'R' || y == 'C' {
            parts.next().map(|b| String::from_utf8_lossy(b).into())
        } else {
            None
        };
        files.push(FileChange {
            path: String::from_utf8_lossy(&p[3..]).into(),
            old_path,
            status: format!("{x}{y}"),
            staged: x != ' ' && x != '?',
            unstaged: y != ' ',
            ..Default::default()
        });
    }
    Ok(files)
}
pub fn detail(path: &Path, selection: &Selection) -> Result<Detail> {
    if *selection == Selection::Working {
        return Ok(Detail {
            commit: Commit::default(),
            files: status(path)?,
        });
    }
    let oid = match selection {
        Selection::Commit(s) | Selection::Stash(s) => s,
        _ => unreachable!(),
    };
    let commit = commits(path, &["log", "-1", FORMAT, oid])?
        .into_iter()
        .next()
        .context("コミットが見つかりません")?;
    let base = if matches!(selection, Selection::Stash(_)) {
        format!("{oid}^1")
    } else if let Some(p) = commit.parents.first() {
        p.clone()
    } else {
        // The empty tree ID depends on the repository's object format (SHA-1/SHA-256).
        text(path, &["hash-object", "-t", "tree", "--stdin"])?
    };
    let raw = run(
        path,
        &["diff", "--numstat", "-z", "--no-renames", &base, oid, "--"],
    )?;
    let mut files = Vec::new();
    for p in raw.split(|b| *b == 0).filter(|p| !p.is_empty()) {
        let mut f = p.splitn(3, |b| *b == b'\t');
        let added = String::from_utf8_lossy(f.next().unwrap_or_default()).into();
        let deleted = String::from_utf8_lossy(f.next().unwrap_or_default()).into();
        if let Some(name) = f.next() {
            files.push(FileChange {
                path: String::from_utf8_lossy(name).into(),
                added,
                deleted,
                status: "M".into(),
                ..Default::default()
            });
        }
    }
    if matches!(selection, Selection::Stash(_)) && commit.parents.len() > 2 {
        let empty = text(path, &["hash-object", "-t", "tree", "--stdin"])?;
        let raw = run(
            path,
            &[
                "diff",
                "--numstat",
                "-z",
                "--no-renames",
                &empty,
                &commit.parents[2],
                "--",
            ],
        )?;
        for p in raw.split(|b| *b == 0).filter(|p| !p.is_empty()) {
            let mut f = p.splitn(3, |b| *b == b'\t');
            let added = String::from_utf8_lossy(f.next().unwrap_or_default()).into();
            let deleted = String::from_utf8_lossy(f.next().unwrap_or_default()).into();
            if let Some(name) = f.next() {
                files.push(FileChange {
                    path: String::from_utf8_lossy(name).into(),
                    added,
                    deleted,
                    status: "A".into(),
                    stash_untracked: true,
                    ..Default::default()
                });
            }
        }
    }
    Ok(Detail { commit, files })
}
pub fn patch(
    path: &Path,
    selection: &Selection,
    file: &FileChange,
    staged: bool,
) -> Result<String> {
    patch_with_context(path, selection, file, staged, 5)
}
pub fn patch_with_context(
    path: &Path,
    selection: &Selection,
    file: &FileChange,
    staged: bool,
    context: usize,
) -> Result<String> {
    let unified = format!("--unified={context}");
    if *selection == Selection::Working {
        if file.status == "??" {
            let metadata = std::fs::symlink_metadata(path.join(&file.path))?;
            if metadata.file_type().is_symlink() {
                return Ok("シンボリックリンク（未追跡）".into());
            }
            if metadata.len() > 2_000_000 {
                return Ok("大きなファイルのためプレビューを省略しました（2 MB以上）。".into());
            }
            let data = std::fs::read(path.join(&file.path))?;
            if data.contains(&0) {
                return Ok("バイナリファイル（未追跡）".into());
            }
            let content = String::from_utf8_lossy(&data);
            return Ok(format!(
                "@@ -0,0 +1,{} @@\n{}",
                content.lines().count(),
                content
                    .lines()
                    .map(|l| format!("+{l}"))
                    .collect::<Vec<_>>()
                    .join("\n")
            ));
        }
        let mut args = vec!["diff", "--no-ext-diff", "--no-textconv", &unified];
        if staged {
            args.push("--cached");
        }
        args.extend(["--", &file.path]);
        if let Some(p) = &file.old_path {
            args.push(p);
        }
        return limited_patch(path, &args);
    }
    let oid = match selection {
        Selection::Commit(s) | Selection::Stash(s) => s,
        _ => unreachable!(),
    };
    if file.stash_untracked {
        let empty = text(path, &["hash-object", "-t", "tree", "--stdin"])?;
        return limited_patch(
            path,
            &[
                "diff",
                "--no-ext-diff",
                "--no-textconv",
                &unified,
                &empty,
                &format!("{oid}^3"),
                "--",
                &file.path,
            ],
        );
    }
    let parent = text(path, &["rev-parse", &format!("{oid}^1")])
        .unwrap_or(text(path, &["hash-object", "-t", "tree", "--stdin"])?);
    limited_patch(
        path,
        &[
            "diff",
            "--no-ext-diff",
            "--no-textconv",
            "--no-renames",
            &unified,
            &parent,
            oid,
            "--",
            &file.path,
        ],
    )
}
fn limited_patch(path: &Path, args: &[&str]) -> Result<String> {
    let bytes = run(path, args)?;
    if bytes.len() > 2_000_000 {
        return Ok("大きな差分のためプレビューを省略しました（2 MB以上）。".into());
    }
    Ok(String::from_utf8_lossy(&bytes).into())
}

/// A single app-created commit. Both directions preserve the index and worktree.
#[derive(Clone, Debug)]
pub struct CommitEdit {
    before: String,
    after: String,
    branch: String,
    tree: String,
}

pub fn operate_recorded(path: &Path, op: &Operation) -> Result<(String, Option<CommitEdit>)> {
    let before = if matches!(op, Operation::Commit(_)) {
        text(path, &["rev-parse", "--verify", "HEAD"]).ok()
    } else {
        None
    };
    let output = operate(path, op)?;
    // Recording failure must never report a successful commit as failed.
    let edit = before.and_then(|before| {
        let after = text(path, &["rev-parse", "HEAD"]).ok()?;
        if text(path, &["show", "-s", "--format=%P", &after]).ok()? != before {
            return None;
        }
        Some(CommitEdit {
            before,
            after: after.clone(),
            branch: text(path, &["symbolic-ref", "-q", "HEAD"]).ok()?,
            tree: text(path, &["rev-parse", &format!("{after}^{{tree}}")]).ok()?,
        })
    });
    Ok((output, edit))
}

fn restore_commit(path: &Path, edit: &CommitEdit, redo: bool) -> Result<String> {
    let (expected, target) = if redo {
        (&edit.before, &edit.after)
    } else {
        (&edit.after, &edit.before)
    };
    if text(path, &["symbolic-ref", "-q", "HEAD"])? != edit.branch
        || text(path, &["rev-parse", "HEAD"])? != *expected
        || text(path, &["write-tree"])? != edit.tree
    {
        bail!("ブランチ、HEAD、またはステージが変更されたためUndo／Redoできません");
    }
    for marker in [
        "MERGE_HEAD",
        "CHERRY_PICK_HEAD",
        "REVERT_HEAD",
        "rebase-merge",
        "rebase-apply",
        "sequencer",
    ] {
        let marker_path = text(path, &["rev-parse", "--git-path", marker])?;
        if path.join(marker_path).exists() {
            bail!("進行中のGit操作を完了してからUndo／Redoしてください");
        }
    }
    // Compare-and-swap also rejects an intervening external HEAD update.
    text(
        path,
        &[
            "update-ref",
            "-m",
            if redo {
                "Nekora: redo commit"
            } else {
                "Nekora: undo commit"
            },
            &edit.branch,
            target,
            expected,
        ],
    )
}

#[derive(Clone, Debug)]
pub enum Operation {
    Fetch,
    Pull,
    Push,
    Checkout(String),
    Stage(String),
    Unstage(String),
    Commit(String),
    Stash,
    PopStash,
    ApplyStash(String),
    Undo(CommitEdit),
    Redo(CommitEdit),
}
pub fn operate(path: &Path, op: &Operation) -> Result<String> {
    match op {
        Operation::Fetch => text(path, &["fetch", "--all"]),
        Operation::Pull => text(path, &["pull", "--ff-only"]),
        Operation::Push => text(path, &["push"]),
        Operation::Checkout(name) => text(path, &["switch", "--", name]),
        Operation::Stage(file) => text(path, &["add", "--", file]),
        Operation::Unstage(file) => {
            if has_head(path) {
                text(path, &["restore", "--staged", "--", file])
            } else {
                text(path, &["rm", "--cached", "--", file])
            }
        }
        Operation::Commit(message) => {
            if message.trim().is_empty() {
                bail!("コミットメッセージを入力してください");
            }
            text(path, &["commit", "-m", message])
        }
        Operation::Stash => text(
            path,
            &[
                "stash",
                "push",
                "--include-untracked",
                "-m",
                "Nekoraで作業を一時保存",
            ],
        ),
        Operation::ApplyStash(oid) => text(path, &["stash", "apply", oid]),
        Operation::PopStash => text(path, &["stash", "pop", "--index", "stash@{0}"]),
        Operation::Undo(edit) => restore_commit(path, edit, false),
        Operation::Redo(edit) => restore_commit(path, edit, true),
    }
}

#[derive(Clone, Debug)]
pub struct DiffLine {
    pub old: Option<usize>,
    pub new: Option<usize>,
    pub kind: char,
    pub text: String,
}
pub fn diff_lines(patch: &str) -> Vec<DiffLine> {
    let (mut old, mut new) = (0, 0);
    let mut in_hunk = false;
    patch
        .lines()
        .filter_map(|line| {
            if !in_hunk
                && (line.starts_with("diff --git ")
                    || line.starts_with("index ")
                    || line.starts_with("--- ")
                    || line.starts_with("+++ "))
            {
                return None;
            }
            if line.starts_with("@@ ") {
                in_hunk = true;
                let v: Vec<_> = line.split_whitespace().collect();
                old = v
                    .get(1)
                    .and_then(|s| s[1..].split(',').next()?.parse().ok())
                    .unwrap_or(0);
                new = v
                    .get(2)
                    .and_then(|s| s[1..].split(',').next()?.parse().ok())
                    .unwrap_or(0);
                return Some(DiffLine {
                    old: None,
                    new: None,
                    kind: '@',
                    text: line.into(),
                });
            }
            let kind = if in_hunk {
                line.chars().next().unwrap_or('!')
            } else {
                '!'
            };
            let (o, n) = match kind {
                '+' => {
                    new += 1;
                    (None, Some(new - 1))
                }
                '-' => {
                    old += 1;
                    (Some(old - 1), None)
                }
                ' ' => {
                    old += 1;
                    new += 1;
                    (Some(old - 1), Some(new - 1))
                }
                _ => (None, None),
            };
            Some(DiffLine {
                old: o,
                new: n,
                kind,
                text: if matches!(kind, '+' | '-' | ' ') {
                    line.get(1..).unwrap_or_default().into()
                } else {
                    line.into()
                },
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    fn fixture() -> tempfile::TempDir {
        let d = tempfile::tempdir().unwrap();
        run(d.path(), &["init", "-b", "main"]).unwrap();
        run(d.path(), &["config", "user.name", "Test User"]).unwrap();
        run(d.path(), &["config", "user.email", "test@example.invalid"]).unwrap();
        run(d.path(), &["config", "commit.gpgsign", "false"]).unwrap();
        d
    }
    fn commit(path: &Path, file: &str, content: &str, message: &str) {
        std::fs::write(path.join(file), content).unwrap();
        operate(path, &Operation::Stage(file.into())).unwrap();
        operate(path, &Operation::Commit(message.into())).unwrap();
    }
    #[test]
    fn undo_redo_preserves_staged_and_unstaged_content() {
        let d = fixture();
        let p = d.path();
        commit(p, "a", "base\n", "base");
        let before = text(p, &["rev-parse", "HEAD"]).unwrap();
        std::fs::write(p.join("a"), "committed\n").unwrap();
        operate(p, &Operation::Stage("a".into())).unwrap();
        let (_, edit) = operate_recorded(p, &Operation::Commit("next".into())).unwrap();
        let edit = edit.unwrap();
        std::fs::write(p.join("a"), "unfinished\n").unwrap();
        std::fs::write(p.join("untracked"), "keep me").unwrap();
        operate(p, &Operation::Undo(edit.clone())).unwrap();
        assert_eq!(text(p, &["rev-parse", "HEAD"]).unwrap(), before);
        assert_eq!(text(p, &["show", ":a"]).unwrap(), "committed");
        assert_eq!(
            std::fs::read_to_string(p.join("a")).unwrap(),
            "unfinished\n"
        );
        operate(p, &Operation::Redo(edit.clone())).unwrap();
        assert_eq!(text(p, &["rev-parse", "HEAD"]).unwrap(), edit.after);
        assert_eq!(text(p, &["show", ":a"]).unwrap(), "committed");
        assert_eq!(
            std::fs::read_to_string(p.join("a")).unwrap(),
            "unfinished\n"
        );
        assert_eq!(
            std::fs::read_to_string(p.join("untracked")).unwrap(),
            "keep me"
        );
        assert!(operate(p, &Operation::Redo(edit)).is_err());
    }

    #[test]
    fn undo_rejects_external_branch_index_and_head_changes() {
        let d = fixture();
        let p = d.path();
        commit(p, "a", "base\n", "base");
        std::fs::write(p.join("a"), "next\n").unwrap();
        operate(p, &Operation::Stage("a".into())).unwrap();
        let (_, edit) = operate_recorded(p, &Operation::Commit("next".into())).unwrap();
        let edit = edit.unwrap();
        run(p, &["switch", "-c", "other"]).unwrap();
        assert!(operate(p, &Operation::Undo(edit.clone())).is_err());
        run(p, &["switch", "main"]).unwrap();
        std::fs::write(p.join("a"), "external staged change\n").unwrap();
        operate(p, &Operation::Stage("a".into())).unwrap();
        assert!(operate(p, &Operation::Undo(edit.clone())).is_err());
        assert_eq!(text(p, &["show", ":a"]).unwrap(), "external staged change");
        operate(p, &Operation::Commit("external".into())).unwrap();
        let head = text(p, &["rev-parse", "HEAD"]).unwrap();
        assert!(operate(p, &Operation::Undo(edit)).is_err());
        assert_eq!(text(p, &["rev-parse", "HEAD"]).unwrap(), head);
    }

    #[test]
    fn pop_restores_index_worktree_and_untracked_files() {
        let d = fixture();
        let p = d.path();
        commit(p, "a", "base\n", "base");
        std::fs::write(p.join("a"), "staged\n").unwrap();
        operate(p, &Operation::Stage("a".into())).unwrap();
        std::fs::write(p.join("a"), "unstaged\n").unwrap();
        std::fs::write(p.join("new"), "untracked\n").unwrap();
        operate(p, &Operation::Stash).unwrap();
        assert!(load(p).unwrap().changes.is_empty());
        operate(p, &Operation::PopStash).unwrap();
        assert!(load(p).unwrap().stashes.is_empty());
        assert_eq!(text(p, &["show", ":a"]).unwrap(), "staged");
        assert_eq!(std::fs::read_to_string(p.join("a")).unwrap(), "unstaged\n");
        assert_eq!(
            std::fs::read_to_string(p.join("new")).unwrap(),
            "untracked\n"
        );
        assert!(operate(p, &Operation::PopStash).is_err());
    }

    #[test]
    fn conflicting_pop_keeps_stash() {
        let d = fixture();
        let p = d.path();
        commit(p, "a", "base\n", "base");
        std::fs::write(p.join("a"), "stashed\n").unwrap();
        operate(p, &Operation::Stash).unwrap();
        let oid = load(p).unwrap().stashes[0].oid.clone();
        commit(p, "a", "conflicting\n", "conflict");
        assert!(operate(p, &Operation::PopStash).is_err());
        assert_eq!(load(p).unwrap().stashes[0].oid, oid);
    }

    #[test]
    fn reveal_old_branch_remote_and_annotated_tag() {
        use std::io::Write;
        let d = fixture();
        let p = d.path();
        let mut import = command(p, &["fast-import", "--quiet"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let mut input = import.stdin.take().unwrap();
        for i in 0..620 {
            let message = format!("commit {i}");
            writeln!(input, "commit refs/heads/main\ncommitter Test <test@example.invalid> {} +0000\ndata {}\n{}\n",
                1_700_000_000 + i, message.len(), message).unwrap();
        }
        drop(input);
        let output = import.wait_with_output().unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        let target = text(p, &["rev-parse", "HEAD~510"]).unwrap();
        run(p, &["branch", "old", &target]).unwrap();
        run(p, &["update-ref", "refs/remotes/origin/old", &target]).unwrap();
        run(
            p,
            &[
                "-c",
                "tag.gpgsign=false",
                "tag",
                "-a",
                "old-tag",
                "-m",
                "old tag",
                &target,
            ],
        )
        .unwrap();
        let repo = load(p).unwrap();
        assert_eq!(repo.commits.len(), 500);
        assert!(!repo.commits.iter().any(|c| c.oid == target));
        assert!(repo.branches.iter().any(|b| b.remote && b.oid == target));
        let tag_oid = &repo.tags[0].1;
        assert_ne!(tag_oid, &target);
        assert_eq!(
            detail(p, &Selection::Commit(tag_oid.clone()))
                .unwrap()
                .commit
                .oid,
            target
        );
        for reference in ["old", "origin/old", tag_oid.as_str()] {
            let history = history_at(p, reference).unwrap();
            assert!(history.len() <= 500);
            assert_eq!(history[100].oid, target);
            assert_eq!(history[100].parents[0], history[101].oid);
            assert_eq!(history.last().unwrap().subject, "commit 0");
        }
        // Moving back to a newer ref restores the initial portion of the graph.
        assert_eq!(history_at(p, "main").unwrap()[0].oid, repo.head);
        assert!(history_at(p, "missing-ref").is_err());
    }
    #[test]
    fn empty_repository_and_initial_commit() {
        let d = fixture();
        let p = d.path();
        let repo = load(p).unwrap();
        assert_eq!(repo.branch, "main");
        assert!(repo.commits.is_empty());
        std::fs::write(p.join("first.txt"), "こんにちは\n").unwrap();
        operate(p, &Operation::Stage("first.txt".into())).unwrap();
        operate(p, &Operation::Unstage("first.txt".into())).unwrap();
        assert_eq!(status(p).unwrap()[0].status, "??");
        assert!(p.join("first.txt").exists());
        commit(
            p,
            "first.txt",
            "こんにちは\n",
            "feat: 最初のコミット\n\n日本語の本文",
        );
        let repo = load(p).unwrap();
        assert_eq!(repo.commits.len(), 1);
        assert_eq!(repo.commits[0].body, "日本語の本文");
        let sel = Selection::Commit(repo.commits[0].oid.clone());
        let detail = detail(p, &sel).unwrap();
        assert_eq!(detail.files.len(), 1);
        assert_eq!(detail.files[0].added, "1");
        assert!(
            patch(p, &sel, &detail.files[0], false)
                .unwrap()
                .contains("+こんにちは")
        );
    }
    #[test]
    fn literal_paths_staging_and_rename() {
        let d = fixture();
        let p = d.path();
        let name = "$(touch danger) [abc]\n日本語.txt";
        commit(p, name, "one\n", "initial");
        std::fs::write(p.join(name), "two\n").unwrap();
        let f = status(p).unwrap().remove(0);
        assert_eq!(f.path, name);
        assert!(f.unstaged);
        assert!(!f.staged);
        assert!(
            patch(p, &Selection::Working, &f, false)
                .unwrap()
                .contains("+two")
        );
        operate(p, &Operation::Stage(name.into())).unwrap();
        let f = status(p).unwrap().remove(0);
        assert!(f.staged);
        assert!(
            patch(p, &Selection::Working, &f, true)
                .unwrap()
                .contains("+two")
        );
        operate(p, &Operation::Unstage(name.into())).unwrap();
        assert!(status(p).unwrap()[0].unstaged);
        assert!(!p.join("danger").exists());
        operate(p, &Operation::Stage(name.into())).unwrap();
        operate(p, &Operation::Commit("update".into())).unwrap();
        run(p, &["mv", "--", name, "renamed.txt"]).unwrap();
        let f = status(p).unwrap().remove(0);
        assert_eq!(f.path, "renamed.txt");
        assert_eq!(f.old_path.as_deref(), Some(name));
        assert!(
            patch(p, &Selection::Working, &f, true)
                .unwrap()
                .contains("rename")
        );
    }
    #[test]
    fn branches_merge_stash_and_worktree() {
        let d = fixture();
        let p = d.path();
        commit(p, "a", "a\n", "initial");
        run(p, &["switch", "-c", "feature"]).unwrap();
        commit(p, "b", "b\n", "feature");
        operate(p, &Operation::Checkout("main".into())).unwrap();
        commit(p, "c", "c\n", "main");
        run(p, &["merge", "--no-ff", "feature", "-m", "merge feature"]).unwrap();
        std::fs::write(p.join("untracked.txt"), "saved untracked\n").unwrap();
        std::fs::write(p.join("a"), "stashed\n").unwrap();
        operate(p, &Operation::Stash).unwrap();
        let outer = tempfile::tempdir().unwrap();
        let wt = outer.path().join("linked");
        run(p, &["worktree", "add", wt.to_str().unwrap(), "feature"]).unwrap();
        let repo = load(p).unwrap();
        assert_eq!(repo.worktrees.len(), 2);
        assert_eq!(repo.stashes.len(), 1);
        assert!(
            repo.commits
                .iter()
                .any(|c| c.parents.len() == 2 && c.subject == "merge feature")
        );
        let stash = &repo.stashes[0];
        let sel = Selection::Stash(stash.oid.clone());
        let detail = detail(p, &sel).unwrap();
        assert_eq!(detail.files[0].path, "a");
        assert!(
            patch(p, &sel, &detail.files[0], false)
                .unwrap()
                .contains("+stashed")
        );
        let extra = detail
            .files
            .iter()
            .find(|f| f.path == "untracked.txt")
            .unwrap();
        assert!(
            patch(p, &sel, extra, false)
                .unwrap()
                .contains("+saved untracked")
        );
        operate(p, &Operation::ApplyStash(stash.oid.clone())).unwrap();
        assert!(!status(p).unwrap().is_empty());
        assert_eq!(load(p).unwrap().stashes.len(), 1, "apply must retain stash");
        assert_eq!(load(&wt).unwrap().path, wt.canonicalize().unwrap());
    }
    #[test]
    fn full_context_diff_keeps_unchanged_lines_and_header_like_content() {
        let d = fixture();
        let p = d.path();
        let mut before: Vec<String> = (0..100).map(|n| format!("line {n}")).collect();
        before[20] = "-- old text".into();
        commit(p, "file.txt", &before.join("\n"), "initial");
        let mut after = before.clone();
        after[20] = "++ new text".into();
        after[80] = "changed 80".into();
        commit(p, "file.txt", &after.join("\n"), "two separated changes");
        let selection = Selection::Commit("HEAD".into());
        let file = detail(p, &selection).unwrap().files.remove(0);
        let hunks = diff_lines(&patch(p, &selection, &file, false).unwrap());
        assert_eq!(hunks.iter().filter(|l| l.kind == '@').count(), 2);
        assert!(!hunks.iter().any(|l| l.text == "line 0"));
        assert!(
            hunks
                .iter()
                .any(|l| l.kind == '-' && l.text == "-- old text" && l.old == Some(21))
        );
        assert!(
            hunks
                .iter()
                .any(|l| l.kind == '+' && l.text == "++ new text" && l.new == Some(21))
        );
        let full = diff_lines(&patch_with_context(p, &selection, &file, false, 1_000_000).unwrap());
        assert_eq!(full.iter().filter(|l| l.kind == '@').count(), 1);
        assert!(
            full.iter()
                .any(|l| l.text == "line 0" && l.old == Some(1) && l.new == Some(1))
        );
        assert!(
            full.iter()
                .any(|l| l.text == "line 99" && l.new == Some(100))
        );
        assert!(full.iter().any(|l| l.kind == '\\'));
        after[50] = "working change".into();
        std::fs::write(p.join("file.txt"), after.join("\n")).unwrap();
        let file = status(p).unwrap().remove(0);
        let working = patch_with_context(p, &Selection::Working, &file, false, 1_000_000).unwrap();
        assert!(working.contains(" line 0\n"));
        operate(p, &Operation::Stage("file.txt".into())).unwrap();
        let staged = patch_with_context(p, &Selection::Working, &file, true, 1_000_000).unwrap();
        assert_eq!(working, staged);
    }
    #[test]
    fn binary_untracked_and_diff_line_numbers() {
        let d = fixture();
        std::fs::write(d.path().join("binary"), [0, 1, 2]).unwrap();
        let f = status(d.path()).unwrap().remove(0);
        assert!(
            patch(d.path(), &Selection::Working, &f, false)
                .unwrap()
                .contains("バイナリ")
        );
        let lines = diff_lines("@@ -4,2 +4,2 @@\n context\n-old\n+new\n");
        assert_eq!((lines[1].old, lines[1].new), (Some(4), Some(4)));
        assert_eq!((lines[2].old, lines[2].new), (Some(5), None));
        assert_eq!((lines[3].old, lines[3].new), (None, Some(5)));
    }
    #[test]
    fn local_remote_fetch_pull_push() {
        let d = fixture();
        let p = d.path();
        commit(p, "a", "one\n", "initial");
        let remote = tempfile::tempdir().unwrap();
        run(remote.path(), &["init", "--bare", "-b", "main"]).unwrap();
        run(
            p,
            &["remote", "add", "origin", remote.path().to_str().unwrap()],
        )
        .unwrap();
        run(p, &["push", "-u", "origin", "main"]).unwrap();
        commit(p, "a", "two\n", "second");
        operate(p, &Operation::Push).unwrap();
        operate(p, &Operation::Fetch).unwrap();
        operate(p, &Operation::Pull).unwrap();
        let repo = load(p).unwrap();
        assert!(
            repo.branches
                .iter()
                .any(|b| b.remote && b.name == "origin/main")
        );
    }
}
