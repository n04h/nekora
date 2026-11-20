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
    pub stash: Option<String>,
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
    pub head: String,
    pub branch: String,
    pub locked: bool,
    pub main: bool,
    pub prunable: bool,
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
impl FileChange {
    pub fn conflicted(&self) -> bool {
        self.status.contains('U') || matches!(self.status.as_str(), "AA" | "DD")
    }
}
#[derive(Clone, Debug)]
pub struct Hunk {
    start: usize,
    end: usize,
}
#[derive(Clone, Debug, Default)]
pub struct HunkPatch {
    pub patch: String,
    pub hunks: Vec<Hunk>,
}
impl HunkPatch {
    fn parse(patch: String) -> Self {
        let mut hunks: Vec<Hunk> = Vec::new();
        let mut offset = 0;
        for line in patch.split_inclusive('\n') {
            if line.starts_with("diff --git ") && !hunks.is_empty() {
                // Each request is restricted to one literal file, without rename detection.
                return Self {
                    patch,
                    hunks: Vec::new(),
                };
            }
            if line.starts_with("@@ ") {
                if let Some(hunk) = hunks.last_mut() {
                    hunk.end = offset;
                }
                hunks.push(Hunk {
                    start: offset,
                    end: 0,
                });
            }
            offset += line.len();
        }
        if let Some(hunk) = hunks.last_mut() {
            hunk.end = patch.len();
        }
        Self { patch, hunks }
    }
    fn selected(&self, index: usize) -> Result<String> {
        let hunk = self.hunks.get(index).context("Hunkが見つかりません")?;
        Ok(format!(
            "{}{}",
            &self.patch[..self.hunks[0].start],
            &self.patch[hunk.start..hunk.end]
        ))
    }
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
    pub cherry_pick_in_progress: bool,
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
    pub signature: Option<CommitSignature>,
    pub message: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SignatureStatus {
    Unsigned,
    Verified,
    Untrusted,
    Bad,
    ExpiredSignature,
    ExpiredKey,
    RevokedKey,
    Unverifiable,
    Unknown,
}
impl SignatureStatus {
    pub fn label(self) -> &'static str {
        match self {
            Self::Unsigned => "未署名",
            Self::Verified => "署名検証済み",
            Self::Untrusted => "署名あり・信頼未確認",
            Self::Bad => "署名不正",
            Self::ExpiredSignature => "署名期限切れ",
            Self::ExpiredKey => "署名鍵期限切れ",
            Self::RevokedKey => "署名鍵失効",
            Self::Unverifiable => "署名あり・検証不可",
            Self::Unknown => "署名状態不明",
        }
    }
}

#[derive(Clone, Debug)]
pub struct CommitSignature {
    pub status: SignatureStatus,
    pub format: String,
    pub signer: String,
    pub key: String,
    pub fingerprint: String,
    pub primary_fingerprint: String,
    pub trust: String,
    pub details: String,
}
impl Default for CommitSignature {
    fn default() -> Self {
        Self {
            status: SignatureStatus::Unsigned,
            format: String::new(),
            signer: String::new(),
            key: String::new(),
            fingerprint: String::new(),
            primary_fingerprint: String::new(),
            trust: String::new(),
            details: String::new(),
        }
    }
}

fn signature(path: &Path, oid: &str) -> Result<CommitSignature> {
    let raw = text(path, &["cat-file", "commit", oid])?;
    let headers = raw
        .split_once("\n\n")
        .map_or(raw.as_str(), |(headers, _)| headers);
    // Inspect the object itself: missing verification tools or trust configuration
    // must never cause a signed commit to be reported as unsigned.
    if !headers
        .lines()
        .any(|line| line.starts_with("gpgsig ") || line.starts_with("gpgsig-sha256 "))
    {
        return Ok(CommitSignature::default());
    }
    let format = if headers.contains("-----BEGIN SSH SIGNATURE-----") {
        "SSH"
    } else if headers.contains("-----BEGIN PGP SIGNATURE-----") {
        "OpenPGP"
    } else if headers.contains("-----BEGIN SIGNED MESSAGE-----") {
        "X.509"
    } else {
        "不明"
    };
    let mut result = CommitSignature {
        status: SignatureStatus::Unverifiable,
        format: format.into(),
        ..Default::default()
    };
    let output = command(
        path,
        &[
            "log",
            "-1",
            "--no-show-signature",
            "--format=%G?%x00%GS%x00%GK%x00%GF%x00%GP%x00%GT%x00%GG",
            oid,
        ],
    )
    .env("LC_ALL", "C")
    .output()?;
    if output.status.success() {
        let decoded = String::from_utf8_lossy(&output.stdout);
        let fields: Vec<_> = decoded.splitn(7, '\0').collect();
        if fields.len() == 7 {
            result.status = match fields[0].trim() {
                "G" => SignatureStatus::Verified,
                "U" => SignatureStatus::Untrusted,
                "B" => SignatureStatus::Bad,
                "X" => SignatureStatus::ExpiredSignature,
                "Y" => SignatureStatus::ExpiredKey,
                "R" => SignatureStatus::RevokedKey,
                _ => SignatureStatus::Unverifiable,
            };
            result.signer = fields[1].trim().into();
            result.key = fields[2].trim().into();
            result.fingerprint = fields[3].trim().into();
            result.primary_fingerprint = fields[4].trim().into();
            result.trust = fields[5].trim().into();
            result.details = fields[6].trim().into();
        }
    }
    let error = String::from_utf8_lossy(&output.stderr);
    // SSH verification can return %G?=B even when Git cannot start the
    // configured verifier. That is a tool failure, not a bad signature.
    if error.lines().any(|line| {
        line.starts_with("fatal: cannot exec ")
            || line.starts_with("error: cannot run ")
            || line.starts_with("error: cannot spawn ")
    }) {
        result.status = SignatureStatus::Unverifiable;
    }
    if !error.trim().is_empty() && !result.details.contains(error.trim()) {
        if !result.details.is_empty() {
            result.details.push('\n');
        }
        result.details.push_str(error.trim());
    }
    Ok(result)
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
            stash: None,
        });
    }
    Ok(result)
}
const FORMAT: &str = "--format=%H%x00%P%x00%an%x00%ae%x00%at%x00%s%x00%b%x00%D%x00";

fn stashes(path: &Path) -> Result<Vec<Stash>> {
    Ok(text(path, &["stash", "list", "--format=%gd%x09%H%x09%gs"])?
        .lines()
        .filter_map(|line| {
            let fields: Vec<_> = line.splitn(3, '\t').collect();
            (fields.len() == 3).then(|| Stash {
                name: fields[0].into(),
                oid: fields[1].into(),
                subject: fields[2].into(),
            })
        })
        .collect())
}

// Stashes are leaves connected only to their saved HEAD. Their index/untracked
// snapshots remain available to the diff viewer, but do not become graph rows.
fn with_stashes(path: &Path, mut history: Vec<Commit>, stashes: &[Stash]) -> Result<Vec<Commit>> {
    if stashes.is_empty() {
        return Ok(history);
    }
    let mut args = vec!["log", "--no-walk=unsorted", FORMAT];
    args.extend(stashes.iter().map(|stash| stash.oid.as_str()));
    args.push("--");
    let snapshots = commits(path, &args)?;
    // Insert oldest first so equal timestamps retain stash reflog order.
    for mut snapshot in snapshots.into_iter().rev() {
        let Some(stash) = stashes.iter().find(|stash| stash.oid == snapshot.oid) else {
            continue;
        };
        snapshot.stash = Some(stash.name.clone());
        if let Some(existing) = history.iter_mut().find(|commit| commit.oid == snapshot.oid) {
            existing.stash = snapshot.stash;
            continue;
        }
        let Some(base) = snapshot.parents.first() else {
            continue;
        };
        let Some(base_index) = history.iter().position(|commit| commit.oid == *base) else {
            continue;
        };
        let position = history
            .iter()
            .take(base_index)
            .position(|commit| commit.timestamp <= snapshot.timestamp)
            .unwrap_or(base_index);
        history.insert(position, snapshot);
    }
    Ok(history)
}

fn history_anchors(stashes: &[Stash], worktrees: &[Worktree]) -> Vec<String> {
    let mut anchors: Vec<_> = stashes
        .iter()
        .map(|stash| format!("{}^1", stash.oid))
        .collect();
    // Include detached HEADs explicitly: they may have no branch/tag reference.
    anchors.extend(
        worktrees
            .iter()
            .filter(|tree| {
                !tree.prunable && !tree.head.is_empty() && tree.head.chars().any(|c| c != '0')
            })
            .map(|tree| tree.head.clone()),
    );
    anchors.sort();
    anchors.dedup();
    anchors
}

fn history_window(
    path: &Path,
    stashes: &[Stash],
    worktrees: &[Worktree],
    skip: usize,
) -> Result<Vec<Commit>> {
    let bases = history_anchors(stashes, worktrees);
    let skip = format!("--skip={skip}");
    let mut args = vec![
        "log",
        "--exclude=refs/stash",
        "--all",
        "--topo-order",
        &skip,
        "-n",
        "500",
        FORMAT,
        "HEAD",
    ];
    args.extend(bases.iter().map(String::as_str));
    args.push("--");
    with_stashes(path, commits(path, &args)?, stashes)
}

/// Keep a bounded window of the same all-refs graph when a ref is older than
/// the initial 500 commits. Stream IDs to avoid retaining the entire history.
pub fn history_at(path: &Path, oid: &str) -> Result<Vec<Commit>> {
    let stashes = stashes(path)?;
    let worktrees = worktrees(path)?;
    let oid = text(
        path,
        &["rev-parse", "--verify", &format!("{oid}^{{commit}}")],
    )?;
    let target = if stashes.iter().any(|stash| stash.oid == oid) {
        resolve_commit(path, &format!("{oid}^1"))?
    } else {
        oid.clone()
    };
    let bases = history_anchors(&stashes, &worktrees);
    let mut args = vec![
        "rev-list",
        "--exclude=refs/stash",
        "--all",
        "--topo-order",
        "HEAD",
    ];
    args.extend(bases.iter().map(String::as_str));
    args.push("--");
    let mut child = command(path, &args)
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .context("履歴を読み込めませんでした")?;
    let found = (|| -> Result<Option<usize>> {
        for (index, line) in BufReader::new(child.stdout.take().unwrap())
            .lines()
            .enumerate()
        {
            if line? == target {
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
    let history = history_window(path, &stashes, &worktrees, index.saturating_sub(100))?;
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
    let stashes = stashes(&path)?;
    let worktrees = worktrees(&path)?;
    let log = if has_head(&path) {
        history_window(&path, &stashes, &worktrees, 0)?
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
    let changes = status(&path)?;
    // A dirty checkout may be older than the latest 500 commits on other refs.
    // Keep its actual HEAD available so the WIP node can connect to it.
    let log = if !changes.is_empty() && !head.is_empty() && !log.iter().any(|c| c.oid == head) {
        history_at(&path, &head)?
    } else {
        log
    };
    let remotes = text(&path, &["remote"])?
        .lines()
        .map(str::to_owned)
        .collect();
    let cherry_pick_in_progress = cherry_pick_in_progress(&path);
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
        cherry_pick_in_progress,
    })
}

fn worktrees(path: &Path) -> Result<Vec<Worktree>> {
    let wt = run(path, &["worktree", "list", "--porcelain", "-z"])?;
    let mut worktrees = Vec::new();
    let mut current = Worktree::default();
    for part in wt.split(|b| *b == 0) {
        let s = String::from_utf8_lossy(part);
        if s.is_empty() {
            if !current.path.as_os_str().is_empty() {
                current.main = worktrees.is_empty();
                worktrees.push(std::mem::take(&mut current));
            }
        } else if let Some(p) = s.strip_prefix("worktree ") {
            current.path = p.into();
        } else if let Some(b) = s.strip_prefix("branch ") {
            current.branch = b.trim_start_matches("refs/heads/").into();
        } else if let Some(head) = s.strip_prefix("HEAD ") {
            current.head = head.into();
        } else if s.starts_with("locked") {
            current.locked = true;
        } else if s == "detached" {
            current.branch = "detached HEAD".into();
        } else if s.starts_with("prunable") {
            current.prunable = true;
        }
    }
    Ok(worktrees)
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
            signature: None,
            message: String::new(),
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
    let signature = Some(
        signature(path, &commit.oid).unwrap_or_else(|e| CommitSignature {
            status: SignatureStatus::Unknown,
            details: e.to_string(),
            ..Default::default()
        }),
    );
    let message = text(path, &["show", "-s", "--format=%B", &commit.oid])?;
    Ok(Detail {
        commit,
        files,
        signature,
        message,
    })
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
        if file.status == "??" && !staged {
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

/// Canonical, independently selectable hunks, unaffected by the preview mode.
pub fn hunk_patch(path: &Path, file: &FileChange, staged: bool) -> Result<HunkPatch> {
    let current = status(path)?
        .into_iter()
        .find(|f| f.path == file.path)
        .context("変更ファイルが見つかりません。更新してください")?;
    if current.conflicted() {
        return Ok(HunkPatch::default());
    }
    let mut args = vec![
        "diff",
        "--no-ext-diff",
        "--no-textconv",
        "--no-renames",
        "--no-color",
        "--src-prefix=a/",
        "--dst-prefix=b/",
        "--unified=5",
    ];
    if current.status == "??" {
        if staged {
            return Ok(HunkPatch::default());
        }
        args.extend(["--no-index", "--", "/dev/null", &file.path]);
    } else {
        if staged {
            args.push("--cached");
        }
        args.extend(["--", &file.path]);
    }
    let output = command(path, &args).output()?;
    if !output.status.success() && !(current.status == "??" && output.status.code() == Some(1)) {
        bail!("{}", String::from_utf8_lossy(&output.stderr).trim());
    }
    if output.stdout.len() > 2_000_000 {
        return Ok(HunkPatch::default());
    }
    // Invalid UTF-8 cannot be round-tripped safely as an apply patch.
    let Ok(patch) = String::from_utf8(output.stdout) else {
        return Ok(HunkPatch::default());
    };
    Ok(HunkPatch::parse(patch))
}

fn apply_hunk(
    path: &Path,
    file: &FileChange,
    staged: bool,
    expected: &str,
    index: usize,
) -> Result<String> {
    let current = hunk_patch(path, file, staged)?;
    if current.patch != expected {
        bail!("差分が変更されました。更新してHunkを選び直してください");
    }
    let patch = current.selected(index)?;
    let mut args = vec!["apply", "--cached", "--whitespace=nowarn"];
    if staged {
        args.push("--reverse");
    }
    args.push("-");
    let mut child = command(path, &args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    use std::io::Write;
    let write_result = child
        .stdin
        .take()
        .context("Gitへ差分を送信できません")?
        .write_all(patch.as_bytes());
    let output = child.wait_with_output()?;
    if !output.status.success() {
        bail!("{}", String::from_utf8_lossy(&output.stderr).trim());
    }
    write_result?;
    Ok(if staged {
        "Hunkのステージを解除しました"
    } else {
        "Hunkをステージしました"
    }
    .into())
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
pub enum WorktreeAction {
    Detach,
    Lock,
    Unlock,
    Remove,
}

#[derive(Clone, Debug)]
pub enum Operation {
    Fetch,
    Pull,
    Push,
    Checkout(String),
    CheckoutRemote(String),
    UpdateLocalFromRemote(String),
    DeleteBranch {
        name: String,
        remote: bool,
        expected_oid: String,
    },
    Worktree {
        target: Worktree,
        action: WorktreeAction,
    },
    CheckoutCommit(String),
    CherryPick(String),
    ContinueCherryPick,
    AbortCherryPick,
    Stage(String),
    Unstage(String),
    StageAll,
    UnstageAll,
    ApplyHunk {
        file: FileChange,
        staged: bool,
        expected: String,
        index: usize,
    },
    Commit(String),
    AmendMessage {
        expected_head: String,
        expected_branch: String,
        message: String,
    },
    Stash,
    PopStash,
    ApplyStash(String),
    Undo(CommitEdit),
    Redo(CommitEdit),
}
impl Operation {
    pub fn is_staging(&self) -> bool {
        matches!(
            self,
            Self::Stage(_)
                | Self::Unstage(_)
                | Self::StageAll
                | Self::UnstageAll
                | Self::ApplyHunk { .. }
        )
    }
}
pub fn operate(path: &Path, op: &Operation) -> Result<String> {
    match op {
        Operation::Fetch => text(path, &["fetch", "--all"]),
        Operation::Pull => text(path, &["pull", "--ff-only"]),
        Operation::Push => text(path, &["push"]),
        Operation::Checkout(name) => text(path, &["switch", "--", name]),
        Operation::CheckoutRemote(name) => text(
            path,
            &["switch", "--track", "--", &format!("refs/remotes/{name}")],
        ),
        Operation::UpdateLocalFromRemote(name) => update_local_from_remote(path, name),
        Operation::DeleteBranch {
            name,
            remote,
            expected_oid,
        } => delete_branch(path, name, *remote, expected_oid),
        Operation::Worktree { target, action } => operate_worktree(path, target, action),
        Operation::CheckoutCommit(oid) => {
            let oid = resolve_commit(path, oid)?;
            text(path, &["switch", "--detach", "--", &oid])
        }
        Operation::CherryPick(oid) => {
            let oid = resolve_commit(path, oid)?;
            let parents = text(path, &["show", "-s", "--format=%P", &oid])?;
            if parents.split_whitespace().count() > 1 {
                bail!(
                    "マージコミットのCherry-pickには親の指定が必要です。通常のコミットを選んでください"
                );
            }
            cherry_pick(path, &["cherry-pick", "--no-edit", &oid])
        }
        Operation::ContinueCherryPick => {
            if !cherry_pick_in_progress(path) {
                bail!("進行中のCherry-pickがありません");
            }
            cherry_pick(path, &["cherry-pick", "--continue"])
        }
        Operation::AbortCherryPick => {
            if !cherry_pick_in_progress(path) {
                bail!("進行中のCherry-pickがありません");
            }
            text(path, &["cherry-pick", "--abort"])
        }
        Operation::Stage(file) => stage_file(path, file, false),
        Operation::Unstage(file) => stage_file(path, file, true),
        Operation::StageAll => text(path, &["add", "--all"]),
        Operation::UnstageAll => {
            let root = PathBuf::from(text(path, &["rev-parse", "--show-toplevel"])?);
            if has_head(&root) {
                text(&root, &["restore", "--staged", "--", "."])
            } else {
                // Before the first commit, clear only the index, including files
                // that have been edited or deleted since they were staged.
                text(
                    &root,
                    &[
                        "rm",
                        "--cached",
                        "--force",
                        "-r",
                        "--ignore-unmatch",
                        "--",
                        ".",
                    ],
                )
            }
        }
        Operation::ApplyHunk {
            file,
            staged,
            expected,
            index,
        } => apply_hunk(path, file, *staged, expected, *index),
        Operation::Commit(message) => {
            if message.trim().is_empty() {
                bail!("コミットメッセージを入力してください");
            }
            text(path, &["commit", "-m", message])
        }
        Operation::AmendMessage {
            expected_head,
            expected_branch,
            message,
        } => amend_message(path, expected_head, expected_branch, message),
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

fn stage_file(path: &Path, file: &str, unstage: bool) -> Result<String> {
    let current = status(path)?
        .into_iter()
        .find(|f| f.path == file)
        .context("変更ファイルが見つかりません。更新してください")?;
    let mut args = if !unstage {
        vec!["add", "--"]
    } else if has_head(path) {
        vec!["restore", "--staged", "--"]
    } else {
        vec!["rm", "--cached", "-f", "--"]
    };
    args.push(file);
    if let Some(old) = &current.old_path {
        args.push(old);
    }
    text(path, &args)
}

fn resolve_commit(path: &Path, revision: &str) -> Result<String> {
    text(
        path,
        &[
            "rev-parse",
            "--verify",
            "--end-of-options",
            &format!("{revision}^{{commit}}"),
        ],
    )
}

fn update_local_from_remote(path: &Path, name: &str) -> Result<String> {
    for marker in [
        "MERGE_HEAD",
        "CHERRY_PICK_HEAD",
        "REVERT_HEAD",
        "rebase-merge",
        "rebase-apply",
        "sequencer",
    ] {
        let marker = text(path, &["rev-parse", "--git-path", marker])?;
        if path.join(marker).exists() {
            bail!("進行中のGit操作を完了してからブランチを更新してください");
        }
    }
    let remotes = text(path, &["remote"])?;
    let remote = remotes
        .lines()
        .filter(|remote| name.starts_with(&format!("{remote}/")))
        .max_by_key(|remote| remote.len())
        .context("対応するリモートが見つかりません")?;
    let branch = &name[remote.len() + 1..];
    let remote_ref = format!("refs/remotes/{name}");
    text(path, &["check-ref-format", &format!("refs/heads/{branch}")])?;
    if command(path, &["symbolic-ref", "-q", &remote_ref])
        .output()?
        .status
        .success()
    {
        bail!("リモートのHEADではなく、ブランチを選択してください");
    }
    let branches = String::from_utf8(run(
        path,
        &[
            "for-each-ref",
            "--format=%(refname)%09%(upstream)",
            "refs/heads",
        ],
    )?)?;
    let branches: Vec<_> = branches
        .lines()
        .filter_map(|line| line.split_once('\t'))
        .collect();
    let tracked: Vec<_> = branches
        .iter()
        .filter(|(_, upstream)| *upstream == remote_ref)
        .collect();
    if tracked.len() > 1 {
        bail!("このリモートを追跡するローカルブランチが複数あります。追跡設定を確認してください");
    }
    let default_ref = format!("refs/heads/{branch}");
    let local_ref = tracked
        .first()
        .map(|(name, _)| *name)
        .unwrap_or(&default_ref);
    let existing = branches.iter().find(|(name, _)| *name == local_ref);
    if let Some((_, upstream)) = existing
        && !upstream.is_empty()
        && *upstream != remote_ref
    {
        bail!("同名のローカルブランチは別のリモートを追跡しています。追跡先を確認してください");
    }
    // Fetch only the selected branch; a forced remote update never forces the local branch.
    text(
        path,
        &[
            "fetch",
            "--no-tags",
            "--",
            remote,
            &format!("+refs/heads/{branch}:{remote_ref}"),
        ],
    )?;
    let target = resolve_commit(path, &remote_ref)?;
    let local_name = local_ref
        .strip_prefix("refs/heads/")
        .context("不正なローカルブランチです")?;
    if existing.is_none() {
        text(
            path,
            &["switch", "-c", local_name, "--track", "--", &remote_ref],
        )?;
    } else {
        let local = resolve_commit(path, local_ref)?;
        let ancestor = |a: &str, b: &str| -> Result<bool> {
            let output = command(path, &["merge-base", "--is-ancestor", a, b]).output()?;
            match output.status.code() {
                Some(0) => Ok(true),
                Some(1) => Ok(false),
                _ => bail!("{}", String::from_utf8_lossy(&output.stderr).trim()),
            }
        };
        if !ancestor(&local, &target)? && !ancestor(&target, &local)? {
            bail!(
                "ローカルとリモートの履歴が分岐しています。上書きせず更新を中止しました。マージまたはrebaseで統合してください"
            );
        }
        text(path, &["switch", "--", local_name])?;
        // Git protects staged/working changes and branches checked out in other worktrees.
        text(path, &["merge", "--ff-only", "--no-edit", &target])?;
        if existing.is_some_and(|(_, upstream)| upstream.is_empty()) {
            text(
                path,
                &[
                    "branch",
                    &format!("--set-upstream-to={remote_ref}"),
                    "--",
                    local_name,
                ],
            )?;
        }
    }
    Ok(format!("{local_name} を {name} から更新しました"))
}

fn delete_branch(path: &Path, name: &str, remote: bool, expected_oid: &str) -> Result<String> {
    let reference = format!("refs/{}/{name}", if remote { "remotes" } else { "heads" });
    text(path, &["check-ref-format", &reference])?;
    if resolve_commit(path, &reference)? != expected_oid {
        bail!("ブランチの位置が変わりました。更新してから削除し直してください");
    }
    if remote {
        if command(path, &["symbolic-ref", "-q", &reference])
            .output()?
            .status
            .success()
        {
            bail!("リモートのHEADは削除できません");
        }
        let remotes = text(path, &["remote"])?;
        let remote_name = remotes
            .lines()
            .filter(|remote| name.starts_with(&format!("{remote}/")))
            .max_by_key(|remote| remote.len())
            .context("対応するリモートが見つかりません")?;
        let branch = &name[remote_name.len() + 1..];
        let remote_ref = format!("refs/heads/{branch}");
        text(path, &["check-ref-format", &remote_ref])?;
        // The server must still point at the commit shown in the confirmation.
        text(
            path,
            &[
                "push",
                "--porcelain",
                &format!("--force-with-lease={remote_ref}:{expected_oid}"),
                "--",
                remote_name,
                &format!(":{remote_ref}"),
            ],
        )?;
        // Keep an intervening tracking-ref update from another Git process intact.
        let _ = text(path, &["update-ref", "-d", &reference, expected_oid]);
        Ok(format!("リモートブランチ {name} を削除しました"))
    } else {
        let worktrees = text(path, &["worktree", "list", "--porcelain"])?;
        if worktrees
            .lines()
            .any(|line| line == format!("branch {reference}"))
        {
            bail!(
                "使用中のブランチは削除できません。別のブランチへ切り替えてください（他のWorktreeも含みます）"
            );
        }
        text(path, &["branch", "-d", "--", name]).context(
            "ブランチを削除できませんでした。未マージのコミットがある場合は、先に統合してください",
        )?;
        Ok(format!("ローカルブランチ {name} を削除しました"))
    }
}

pub fn same_path(a: &Path, b: &Path) -> bool {
    a.canonicalize().unwrap_or_else(|_| a.to_path_buf())
        == b.canonicalize().unwrap_or_else(|_| b.to_path_buf())
}

fn operate_worktree(path: &Path, target: &Worktree, action: &WorktreeAction) -> Result<String> {
    let actual = worktrees(path)?
        .into_iter()
        .find(|tree| same_path(&tree.path, &target.path))
        .context("Worktreeが見つかりません。更新してください")?;
    if actual.head != target.head
        || actual.branch != target.branch
        || actual.locked != target.locked
    {
        bail!("Worktreeの状態が変わりました。更新してから操作し直してください");
    }
    let name = actual
        .path
        .to_str()
        .context("Worktreeのパスを読み取れません")?;
    match action {
        WorktreeAction::Detach => {
            if actual.prunable || !actual.path.is_dir() {
                bail!("Worktreeのフォルダがありません");
            }
            if actual.branch == "detached HEAD" || actual.branch.is_empty() {
                bail!("ブランチはすでに解放されています");
            }
            for marker in [
                "MERGE_HEAD",
                "CHERRY_PICK_HEAD",
                "REVERT_HEAD",
                "rebase-merge",
                "rebase-apply",
                "sequencer",
            ] {
                let marker = text(&actual.path, &["rev-parse", "--git-path", marker])?;
                if actual.path.join(marker).exists() {
                    bail!("進行中のGit操作を完了してからブランチを解放してください");
                }
            }
            // With no revision, Git detaches the current HEAD without changing files.
            text(&actual.path, &["switch", "--detach"])?;
            Ok(format!(
                "{} を解放しました。Worktreeは同じコミットのままです",
                actual.branch
            ))
        }
        WorktreeAction::Lock => {
            if actual.main {
                bail!("メインのWorktreeはロックできません");
            }
            if actual.locked {
                bail!("Worktreeはすでにロックされています");
            }
            if actual.prunable || !actual.path.is_dir() {
                bail!("Worktreeのフォルダがありません");
            }
            text(
                path,
                &["worktree", "lock", "--reason", "Nekoraでロック", "--", name],
            )?;
            Ok("Worktreeをロックしました".into())
        }
        WorktreeAction::Unlock => {
            if !actual.locked {
                bail!("Worktreeはロックされていません");
            }
            text(path, &["worktree", "unlock", "--", name])?;
            Ok("Worktreeのロックを解除しました".into())
        }
        WorktreeAction::Remove => {
            if actual.main {
                bail!("メインのWorktreeは削除できません");
            }
            if same_path(path, &actual.path) {
                bail!("現在開いているWorktreeは削除できません。別のWorktreeから操作してください");
            }
            if actual.locked {
                bail!("ロックを解除してから削除してください");
            }
            // Git refuses modified/untracked files and submodules; never force removal.
            text(path, &["worktree", "remove", "--", name])
                .map_err(|error| anyhow::anyhow!("Worktreeを削除できませんでした。変更・未追跡ファイルなどを確認してください。\n{error}"))?;
            Ok(format!(
                "Worktreeを削除しました（ブランチは残ります）: {name}"
            ))
        }
    }
}

fn amend_message(
    path: &Path,
    expected_head: &str,
    expected_branch: &str,
    message: &str,
) -> Result<String> {
    use std::io::Write;
    if message.trim().is_empty()
        || message
            .lines()
            .next()
            .is_none_or(|line| line.trim().is_empty())
    {
        bail!("コミットメッセージの件名を入力してください");
    }
    let branch =
        text(path, &["symbolic-ref", "--short", "HEAD"]).unwrap_or_else(|_| "detached HEAD".into());
    if text(path, &["rev-parse", "HEAD"])? != expected_head || branch != expected_branch {
        bail!("HEADまたはブランチが変わりました。更新してから編集し直してください");
    }
    for marker in [
        "MERGE_HEAD",
        "CHERRY_PICK_HEAD",
        "REVERT_HEAD",
        "rebase-merge",
        "rebase-apply",
        "sequencer",
    ] {
        let marker = text(path, &["rev-parse", "--git-path", marker])?;
        if path.join(marker).exists() {
            bail!("進行中のGit操作を完了してからメッセージを編集してください");
        }
    }
    // --only with --amend and no paths reuses HEAD's tree and leaves staged
    // changes out of the commit. Git retains author/parents and applies its
    // existing signing and hook configuration to the replacement commit.
    let mut child = command(
        path,
        &[
            "commit",
            "--amend",
            "--only",
            "--allow-empty",
            "--cleanup=verbatim",
            "-F",
            "-",
        ],
    )
    .stdin(Stdio::piped())
    .stdout(Stdio::piped())
    .stderr(Stdio::piped())
    .spawn()?;
    child
        .stdin
        .take()
        .context("コミットメッセージを渡せませんでした")?
        .write_all(message.as_bytes())?;
    let output = child.wait_with_output()?;
    if !output.status.success() {
        bail!("{}", String::from_utf8_lossy(&output.stderr).trim());
    }
    Ok(String::from_utf8_lossy(&output.stdout).trim_end().into())
}

fn cherry_pick_in_progress(path: &Path) -> bool {
    text(path, &["rev-parse", "--git-path", "CHERRY_PICK_HEAD"])
        .is_ok_and(|marker| path.join(marker).exists())
}

fn cherry_pick(path: &Path, args: &[&str]) -> Result<String> {
    let output = command(path, args).env("GIT_EDITOR", "true").output()?;
    if !output.status.success() {
        let hint = if cherry_pick_in_progress(path) {
            "\n競合ファイルを修正してステージ後、操作メニューから「Cherry-pickを続行」を選んでください。「Cherry-pickを中断」で開始前に戻せます。"
        } else {
            ""
        };
        bail!(
            "{}{}{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr),
            hint
        );
    }
    Ok(String::from_utf8_lossy(&output.stdout).trim_end().into())
}

#[derive(Clone, Debug, PartialEq, Eq)]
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

    fn apply_test_hunk(path: &Path, name: &str, staged: bool, index: usize) {
        let file = status(path)
            .unwrap()
            .into_iter()
            .find(|f| f.path == name)
            .unwrap();
        let patch = hunk_patch(path, &file, staged).unwrap();
        operate(
            path,
            &Operation::ApplyHunk {
                file,
                staged,
                expected: patch.patch,
                index,
            },
        )
        .unwrap();
    }

    #[test]
    fn diff_view_hunk_buttons_stage_and_unstage_the_displayed_change_in_every_mode() {
        for mode in [
            crate::diff::Mode::Hunk,
            crate::diff::Mode::Inline,
            crate::diff::Mode::Split,
        ] {
            let d = fixture();
            let p = d.path();
            let base = (1..=50).map(|i| format!("line {i}\n")).collect::<String>();
            commit(p, "a", &base, "base");
            let changed = base
                .replace("line 3\n", "first\n")
                .replace("line 40\n", "last\n");
            std::fs::write(p.join("a"), &changed).unwrap();
            let file = status(p).unwrap().remove(0);
            let canonical = hunk_patch(p, &file, false).unwrap();
            let preview =
                patch_with_context(p, &Selection::Working, &file, false, mode.context()).unwrap();
            let (lines, actions) = crate::diff::staging_lines(&preview, &canonical.patch);
            assert_eq!(
                actions.iter().flatten().copied().collect::<Vec<_>>(),
                vec![0, 1]
            );
            let header = actions.iter().position(|h| *h == Some(1)).unwrap();
            assert!(
                lines[header..]
                    .iter()
                    .any(|line| line.kind == '+' && line.text == "last")
            );
            operate(
                p,
                &Operation::ApplyHunk {
                    file: file.clone(),
                    staged: false,
                    expected: canonical.patch,
                    index: actions[header].unwrap(),
                },
            )
            .unwrap();
            let staged_preview =
                patch_with_context(p, &Selection::Working, &file, true, mode.context()).unwrap();
            assert!(staged_preview.contains("+last"));
            assert!(!staged_preview.contains("+first"));
            let staged = hunk_patch(p, &file, true).unwrap();
            let (_, actions) = crate::diff::staging_lines(&staged_preview, &staged.patch);
            operate(
                p,
                &Operation::ApplyHunk {
                    file,
                    staged: true,
                    expected: staged.patch,
                    index: actions.into_iter().flatten().next().unwrap(),
                },
            )
            .unwrap();
            assert!(text(p, &["diff", "--cached"]).unwrap().is_empty());
            assert_eq!(std::fs::read_to_string(p.join("a")).unwrap(), changed);
        }
    }

    #[test]
    fn large_file_hunks_remain_independently_stageable_in_every_diff_mode() {
        for mode in [
            crate::diff::Mode::Hunk,
            crate::diff::Mode::Inline,
            crate::diff::Mode::Split,
        ] {
            let d = fixture();
            let p = d.path();
            let base = (1..=20_000)
                .map(|i| format!("let value_{i:05} = {i}; // original\n"))
                .collect::<String>();
            commit(p, "large.rs", &base, "base");
            let change = |hunk: usize| {
                let line = 400 + hunk * 800;
                (
                    format!("let value_{line:05} = {line}; // original\n"),
                    format!("let value_{line:05} = 0; // updated hunk {hunk}\n// extra line\n"),
                )
            };
            let mut changed = base.clone();
            for hunk in 0..24 {
                let (old, new) = change(hunk);
                changed = changed.replace(&old, &new);
            }
            std::fs::write(p.join("large.rs"), &changed).unwrap();
            let file = status(p).unwrap().remove(0);
            let apply = |staged, index, count| {
                let canonical = hunk_patch(p, &file, staged).unwrap();
                let preview =
                    patch_with_context(p, &Selection::Working, &file, staged, mode.context())
                        .unwrap();
                let (lines, actions) = crate::diff::staging_lines(&preview, &canonical.patch);
                assert_eq!(canonical.hunks.len(), count);
                assert_eq!(
                    actions.iter().flatten().copied().collect::<Vec<_>>(),
                    (0..count).collect::<Vec<_>>()
                );
                let header = actions
                    .iter()
                    .position(|action| *action == Some(index))
                    .unwrap();
                assert_eq!(lines[header].kind, '@');
                if mode == crate::diff::Mode::Split {
                    assert!(
                        crate::diff::split_rows(&lines)
                            .contains(&crate::diff::SplitRow::Meta(header))
                    );
                }
                operate(
                    p,
                    &Operation::ApplyHunk {
                        file: file.clone(),
                        staged,
                        expected: canonical.patch,
                        index: actions[header].unwrap(),
                    },
                )
                .unwrap();
            };
            // Stage the middle hunk, then a distant one after the indices shift.
            apply(false, 12, 24);
            let (old, new) = change(12);
            let middle_only = base.replace(&old, &new);
            assert_eq!(
                run(p, &["show", ":large.rs"]).unwrap(),
                middle_only.as_bytes()
            );
            apply(false, 18, 23);
            let (old, new) = change(19);
            assert_eq!(
                run(p, &["show", ":large.rs"]).unwrap(),
                middle_only.replace(&old, &new).as_bytes()
            );
            // Unstage only the first staged hunk; keep all 24 working changes.
            apply(true, 0, 2);
            assert_eq!(
                run(p, &["show", ":large.rs"]).unwrap(),
                base.replace(&old, &new).as_bytes()
            );
            assert_eq!(
                std::fs::read_to_string(p.join("large.rs")).unwrap(),
                changed
            );
        }
    }

    #[test]
    fn staging_and_unstaging_individual_hunks_preserves_other_changes_and_worktree() {
        let d = fixture();
        let p = d.path();
        let base = (1..=70).map(|i| format!("line {i}\n")).collect::<String>();
        commit(p, "a", &base, "base");
        let changed = base
            .replace("line 3\n", "first\nextra\n")
            .replace("line 35\n", "middle\n")
            .replace("line 65\n", "last\n");
        std::fs::write(p.join("a"), &changed).unwrap();
        let file = status(p).unwrap().remove(0);
        assert_eq!(hunk_patch(p, &file, false).unwrap().hunks.len(), 3);
        apply_test_hunk(p, "a", false, 1);
        let middle = base.replace("line 35\n", "middle\n");
        assert_eq!(run(p, &["show", ":a"]).unwrap(), middle.as_bytes());
        apply_test_hunk(p, "a", false, 0);
        assert_eq!(
            run(p, &["show", ":a"]).unwrap(),
            middle.replace("line 3\n", "first\nextra\n").as_bytes()
        );
        apply_test_hunk(p, "a", true, 1);
        assert_eq!(
            run(p, &["show", ":a"]).unwrap(),
            base.replace("line 3\n", "first\nextra\n").as_bytes()
        );
        assert_eq!(std::fs::read_to_string(p.join("a")).unwrap(), changed);
        let f = status(p).unwrap().remove(0);
        assert!(f.staged && f.unstaged);
    }

    #[test]
    fn hunk_staging_handles_quoted_untracked_paths_and_missing_final_newline() {
        let d = fixture();
        let p = d.path();
        commit(p, "base", "base\n", "base");
        let name = "日本語 [file] \"quote\"\t.txt";
        std::fs::write(p.join(name), "追加\nno final newline").unwrap();
        apply_test_hunk(p, name, false, 0);
        assert_eq!(
            run(p, &["show", &format!(":{name}")]).unwrap(),
            "追加\nno final newline".as_bytes()
        );
        apply_test_hunk(p, name, true, 0);
        assert_eq!(status(p).unwrap()[0].status, "??");
        assert_eq!(
            std::fs::read(p.join(name)).unwrap(),
            "追加\nno final newline".as_bytes()
        );
    }

    #[test]
    fn hunk_staging_rejects_stale_diff_and_invalid_selection_without_changing_index() {
        let d = fixture();
        let p = d.path();
        commit(p, "a", "base\n", "base");
        std::fs::write(p.join("a"), "first\n").unwrap();
        let file = status(p).unwrap().remove(0);
        let snapshot = hunk_patch(p, &file, false).unwrap();
        let tree = text(p, &["write-tree"]).unwrap();
        assert!(
            operate(
                p,
                &Operation::ApplyHunk {
                    file: file.clone(),
                    staged: false,
                    expected: snapshot.patch.clone(),
                    index: 99
                }
            )
            .is_err()
        );
        std::fs::write(p.join("a"), "second\n").unwrap();
        assert!(
            operate(
                p,
                &Operation::ApplyHunk {
                    file,
                    staged: false,
                    expected: snapshot.patch,
                    index: 0
                }
            )
            .unwrap_err()
            .to_string()
            .contains("差分が変更")
        );
        assert_eq!(text(p, &["write-tree"]).unwrap(), tree);
        assert_eq!(std::fs::read_to_string(p.join("a")).unwrap(), "second\n");
    }

    #[test]
    fn bulk_staging_handles_many_files_renames_deletions_and_literal_names() {
        let d = fixture();
        let p = d.path();
        commit(p, ".gitignore", "ignored/\n", "ignore rules");
        commit(p, "tracked.txt", "base\n", "tracked");
        commit(p, "deleted.txt", "delete me\n", "deleted");
        commit(p, "old name.txt", "rename me\n", "rename");
        let head = text(p, &["rev-parse", "HEAD"]).unwrap();
        std::fs::write(p.join("tracked.txt"), "staged\n").unwrap();
        operate(p, &Operation::Stage("tracked.txt".into())).unwrap();
        std::fs::write(p.join("tracked.txt"), "latest working version\n").unwrap();
        std::fs::remove_file(p.join("deleted.txt")).unwrap();
        run(p, &["mv", "old name.txt", "renamed file.txt"]).unwrap();
        let mut snapshots = vec![
            (
                "tracked.txt".to_owned(),
                b"latest working version\n".to_vec(),
            ),
            ("renamed file.txt".to_owned(), b"rename me\n".to_vec()),
        ];
        for name in [
            "--option.txt",
            ":(glob)*[1]\n.txt",
            "日本語 file.txt",
            "binary.dat",
        ] {
            let content = vec![0, 1, 255, 10];
            std::fs::write(p.join(name), &content).unwrap();
            snapshots.push((name.into(), content));
        }
        for i in 0..512 {
            let name = format!("nested/group{}/file {i}.rs", i % 8);
            let content = format!("let value = {i};\n").into_bytes();
            std::fs::create_dir_all(p.join(&name).parent().unwrap()).unwrap();
            std::fs::write(p.join(&name), &content).unwrap();
            snapshots.push((name, content));
        }
        std::fs::create_dir(p.join("ignored")).unwrap();
        std::fs::write(p.join("ignored/keep.txt"), "ignored\n").unwrap();
        // Both bulk operations cover the whole repository even from a subdirectory.
        operate(&p.join("nested"), &Operation::StageAll).unwrap();
        assert!(status(p).unwrap().iter().all(|f| f.staged && !f.unstaged));
        let exported = tempfile::tempdir().unwrap();
        run(
            p,
            &[
                "checkout-index",
                "--all",
                &format!("--prefix={}/", exported.path().display()),
            ],
        )
        .unwrap();
        for (name, bytes) in &snapshots {
            assert_eq!(std::fs::read(exported.path().join(name)).unwrap(), *bytes);
        }
        assert!(run(p, &["show", ":deleted.txt"]).is_err());
        assert!(run(p, &["show", ":old name.txt"]).is_err());
        assert!(run(p, &["show", ":ignored/keep.txt"]).is_err());
        operate(&p.join("nested"), &Operation::UnstageAll).unwrap();
        assert!(status(p).unwrap().iter().all(|f| !f.staged));
        assert_eq!(
            text(p, &["write-tree"]).unwrap(),
            text(p, &["rev-parse", "HEAD^{tree}"]).unwrap()
        );
        assert_eq!(text(p, &["rev-parse", "HEAD"]).unwrap(), head);
        for (name, bytes) in &snapshots {
            assert_eq!(std::fs::read(p.join(name)).unwrap(), *bytes);
        }
        assert!(!p.join("deleted.txt").exists());
        assert!(!p.join("old name.txt").exists());
        assert_eq!(
            std::fs::read_to_string(p.join("ignored/keep.txt")).unwrap(),
            "ignored\n"
        );
        operate(p, &Operation::UnstageAll).unwrap();
    }

    #[test]
    fn bulk_unstage_before_first_commit_preserves_edits_and_deleted_files() {
        let d = fixture();
        let p = d.path();
        std::fs::create_dir(p.join("nested")).unwrap();
        std::fs::write(p.join("nested/new.txt"), "initial\n").unwrap();
        std::fs::write(p.join("deleted.txt"), "initial\n").unwrap();
        operate(p, &Operation::StageAll).unwrap();
        std::fs::write(p.join("nested/new.txt"), "later edit\n").unwrap();
        std::fs::remove_file(p.join("deleted.txt")).unwrap();
        operate(&p.join("nested"), &Operation::UnstageAll).unwrap();
        assert!(run(p, &["ls-files", "-z"]).unwrap().is_empty());
        assert!(!has_head(p));
        assert!(!p.join("deleted.txt").exists());
        assert_eq!(
            std::fs::read_to_string(p.join("nested/new.txt")).unwrap(),
            "later edit\n"
        );
        operate(p, &Operation::UnstageAll).unwrap();
        operate(p, &Operation::StageAll).unwrap();
        assert_eq!(
            run(p, &["show", ":nested/new.txt"]).unwrap(),
            b"later edit\n"
        );
    }

    #[test]
    fn bulk_staging_lock_failures_preserve_index_and_working_files() {
        let d = fixture();
        let p = d.path();
        commit(p, "a", "base\n", "base");
        std::fs::write(p.join("a"), "staged\n").unwrap();
        operate(p, &Operation::StageAll).unwrap();
        std::fs::write(p.join("a"), "working\n").unwrap();
        let tree = text(p, &["write-tree"]).unwrap();
        std::fs::write(p.join(".git/index.lock"), "test lock").unwrap();
        for op in [Operation::StageAll, Operation::UnstageAll] {
            assert!(operate(p, &op).is_err());
            assert_eq!(run(p, &["show", ":a"]).unwrap(), b"staged\n");
            assert_eq!(std::fs::read_to_string(p.join("a")).unwrap(), "working\n");
        }
        std::fs::remove_file(p.join(".git/index.lock")).unwrap();
        assert_eq!(text(p, &["write-tree"]).unwrap(), tree);
    }

    #[test]
    fn initial_commit_and_deletion_support_staging_without_touching_worktree() {
        let d = fixture();
        let p = d.path();
        std::fs::write(p.join("a"), "first\n").unwrap();
        apply_test_hunk(p, "a", false, 0);
        std::fs::write(p.join("a"), "later\n").unwrap();
        operate(p, &Operation::Unstage("a".into())).unwrap();
        assert_eq!(status(p).unwrap()[0].status, "??");
        apply_test_hunk(p, "a", false, 0);
        operate(p, &Operation::Commit("最初のコミット\n\n本文".into())).unwrap();
        assert_eq!(
            text(p, &["show", "-s", "--format=%B", "HEAD"]).unwrap(),
            "最初のコミット\n\n本文"
        );
        std::fs::remove_file(p.join("a")).unwrap();
        apply_test_hunk(p, "a", false, 0);
        assert!(status(p).unwrap()[0].staged);
        apply_test_hunk(p, "a", true, 0);
        assert!(!p.join("a").exists());
        assert_eq!(run(p, &["show", ":a"]).unwrap(), b"later\n");
    }

    #[test]
    fn commit_uses_only_staged_content_and_binary_files_use_whole_file_actions() {
        let d = fixture();
        let p = d.path();
        commit(p, "a", "base\n", "base");
        std::fs::write(p.join("a"), "staged\n").unwrap();
        operate(p, &Operation::Stage("a".into())).unwrap();
        std::fs::write(p.join("a"), "working\n").unwrap();
        std::fs::write(p.join("binary"), [0, 1, 255]).unwrap();
        let file = status(p)
            .unwrap()
            .into_iter()
            .find(|f| f.path == "binary")
            .unwrap();
        assert!(hunk_patch(p, &file, false).unwrap().hunks.is_empty());
        operate(p, &Operation::Stage("binary".into())).unwrap();
        operate(p, &Operation::Commit("staged only".into())).unwrap();
        assert_eq!(run(p, &["show", "HEAD:a"]).unwrap(), b"staged\n");
        assert_eq!(std::fs::read(p.join("a")).unwrap(), b"working\n");
        assert_eq!(run(p, &["show", "HEAD:binary"]).unwrap(), [0, 1, 255]);
        assert_eq!(status(p).unwrap()[0].status, " M");
    }

    #[test]
    fn unstage_rename_restores_both_index_paths_and_keeps_renamed_worktree_file() {
        let d = fixture();
        let p = d.path();
        commit(p, "old", "content\n", "base");
        run(p, &["mv", "old", "new"]).unwrap();
        operate(p, &Operation::Unstage("new".into())).unwrap();
        assert_eq!(run(p, &["show", ":old"]).unwrap(), b"content\n");
        assert!(run(p, &["show", ":new"]).is_err());
        assert!(!p.join("old").exists());
        assert_eq!(std::fs::read(p.join("new")).unwrap(), b"content\n");
    }

    #[test]
    fn amend_message_preserves_committed_tree_index_worktree_and_author() {
        let d = fixture();
        let p = d.path();
        commit(p, "a", "base\n", "base");
        commit(p, "b", "original\n", "old subject\n\nold body");
        let head = load(p).unwrap().head;
        let tree = text(p, &["rev-parse", "HEAD^{tree}"]).unwrap();
        let author_and_parents =
            text(p, &["show", "-s", "--format=%an%n%ae%n%aI%n%P", "HEAD"]).unwrap();
        std::fs::write(p.join("a"), "staged\n").unwrap();
        operate(p, &Operation::Stage("a".into())).unwrap();
        let index = text(p, &["write-tree"]).unwrap();
        std::fs::write(p.join("a"), "unstaged\n").unwrap();
        std::fs::write(p.join("untracked"), "keep\n").unwrap();
        let message = "fix: 日本語の件名\n\n本文の1行目\n本文の2行目";
        operate(
            p,
            &Operation::AmendMessage {
                expected_head: head.clone(),
                expected_branch: "main".into(),
                message: message.into(),
            },
        )
        .unwrap();
        let repo = load(p).unwrap();
        assert_ne!(repo.head, head);
        assert_eq!(text(p, &["rev-parse", "HEAD^{tree}"]).unwrap(), tree);
        assert_eq!(text(p, &["write-tree"]).unwrap(), index);
        assert_eq!(
            text(p, &["show", "-s", "--format=%an%n%ae%n%aI%n%P", "HEAD"]).unwrap(),
            author_and_parents
        );
        assert_eq!(std::fs::read_to_string(p.join("a")).unwrap(), "unstaged\n");
        assert_eq!(
            std::fs::read_to_string(p.join("untracked")).unwrap(),
            "keep\n"
        );
        assert_eq!(
            detail(p, &Selection::Commit(repo.head)).unwrap().message,
            message
        );
    }

    #[test]
    fn amend_message_rejects_stale_head_branch_empty_subject_and_in_progress_operations() {
        let d = fixture();
        let p = d.path();
        commit(p, "a", "base\n", "base");
        let old = load(p).unwrap().head;
        let amend = |head: &str, message: &str| Operation::AmendMessage {
            expected_head: head.into(),
            expected_branch: "main".into(),
            message: message.into(),
        };
        run(p, &["switch", "-c", "other"]).unwrap();
        assert!(operate(p, &amend(&old, "changed")).is_err());
        operate(p, &Operation::Checkout("main".into())).unwrap();
        commit(p, "a", "new\n", "external");
        let current = load(p).unwrap().head;
        assert!(operate(p, &amend(&old, "changed")).is_err());
        assert!(operate(p, &amend(&current, "\nbody only")).is_err());
        let marker = text(p, &["rev-parse", "--git-path", "MERGE_HEAD"]).unwrap();
        std::fs::write(p.join(&marker), &old).unwrap();
        assert!(operate(p, &amend(&current, "changed")).is_err());
        std::fs::remove_file(p.join(marker)).unwrap();
        assert_eq!(load(p).unwrap().head, current);
    }

    #[test]
    fn amend_message_supports_root_and_merge_commits_without_changing_parents() {
        let d = fixture();
        let p = d.path();
        commit(p, "a", "base\n", "root");
        for message in ["root renamed", "merge renamed"] {
            let before = load(p).unwrap().head;
            let parents = text(p, &["show", "-s", "--format=%P", "HEAD"]).unwrap();
            operate(
                p,
                &Operation::AmendMessage {
                    expected_head: before,
                    expected_branch: "main".into(),
                    message: message.into(),
                },
            )
            .unwrap();
            assert_eq!(
                text(p, &["show", "-s", "--format=%P", "HEAD"]).unwrap(),
                parents
            );
            if parents.is_empty() {
                run(p, &["switch", "-c", "feature"]).unwrap();
                commit(p, "feature", "feature\n", "feature");
                operate(p, &Operation::Checkout("main".into())).unwrap();
                run(p, &["merge", "--no-ff", "feature", "-m", "merge"]).unwrap();
            }
        }
    }

    #[test]
    fn unsigned_commit_and_working_tree_have_distinct_signature_states() {
        let d = fixture();
        let p = d.path();
        commit(
            p,
            "a",
            "base\n",
            "unsigned\n\ngpgsig -----BEGIN SSH SIGNATURE-----",
        );
        let selection = Selection::Commit(load(p).unwrap().head);
        let signature = detail(p, &selection).unwrap().signature.unwrap();
        assert_eq!(signature.status, SignatureStatus::Unsigned);
        assert!(signature.signer.is_empty());
        assert!(detail(p, &Selection::Working).unwrap().signature.is_none());
    }

    #[test]
    fn ssh_signatures_report_verification_trust_failures_and_tampering() {
        let d = fixture();
        let p = d.path();
        let keys = tempfile::tempdir().unwrap();
        let key = keys.path().join("signing-key");
        let allowed = keys.path().join("allowed-signers");
        let generated = Command::new("ssh-keygen")
            .args(["-q", "-t", "ed25519", "-N", "", "-f"])
            .arg(&key)
            .output()
            .unwrap();
        assert!(generated.status.success());
        let public = std::fs::read_to_string(key.with_extension("pub")).unwrap();
        let trusted = format!("test@example.invalid namespaces=\"git\" {public}");
        std::fs::write(&allowed, &trusted).unwrap();
        for (name, value) in [
            ("gpg.format", "ssh"),
            ("gpg.ssh.program", "ssh-keygen"),
            ("commit.gpgsign", "true"),
            ("user.signingkey", key.to_str().unwrap()),
            ("gpg.ssh.allowedSignersFile", allowed.to_str().unwrap()),
        ] {
            run(p, &["config", name, value]).unwrap();
        }
        commit(p, "a", "signed\n", "signed subject");
        let oid = load(p).unwrap().head;
        let signed = detail(p, &Selection::Commit(oid.clone()))
            .unwrap()
            .signature
            .unwrap();
        assert_eq!(signed.status, SignatureStatus::Verified);
        assert_eq!(signed.format, "SSH");
        assert_eq!(signed.signer, "test@example.invalid");
        assert!(signed.fingerprint.starts_with("SHA256:"));
        assert!(!signed.details.is_empty());

        std::fs::write(&allowed, "").unwrap();
        let untrusted = signature(p, &oid).unwrap();
        assert_ne!(untrusted.status, SignatureStatus::Unsigned);
        assert_ne!(untrusted.status, SignatureStatus::Verified);
        std::fs::write(&allowed, trusted).unwrap();

        let raw = text(p, &["cat-file", "commit", &oid]).unwrap();
        let tampered = keys.path().join("tampered-commit");
        std::fs::write(
            &tampered,
            raw.replace("signed subject", "tampered subject") + "\n",
        )
        .unwrap();
        let tampered_oid = text(
            p,
            &[
                "hash-object",
                "-t",
                "commit",
                "-w",
                tampered.to_str().unwrap(),
            ],
        )
        .unwrap();
        assert_eq!(
            signature(p, &tampered_oid).unwrap().status,
            SignatureStatus::Bad
        );

        run(
            p,
            &[
                "config",
                "gpg.ssh.program",
                keys.path().join("missing-verifier").to_str().unwrap(),
            ],
        )
        .unwrap();
        let unavailable = detail(p, &Selection::Commit(oid))
            .unwrap()
            .signature
            .unwrap();
        assert_eq!(
            unavailable.status,
            SignatureStatus::Unverifiable,
            "{unavailable:?}"
        );
        assert_eq!(unavailable.format, "SSH");
        assert!(!unavailable.details.is_empty());
        run(p, &["config", "gpg.ssh.program", "ssh-keygen"]).unwrap();
        let old = load(p).unwrap().head;
        operate(
            p,
            &Operation::AmendMessage {
                expected_head: old.clone(),
                expected_branch: "main".into(),
                message: "signed amended subject\n\n本文".into(),
            },
        )
        .unwrap();
        let amended = load(p).unwrap().head;
        assert_ne!(amended, old);
        assert_eq!(
            signature(p, &amended).unwrap().status,
            SignatureStatus::Verified
        );
    }
    #[test]
    fn cherry_pick_applies_a_selected_commit_without_switching_branch() {
        let d = fixture();
        let p = d.path();
        commit(p, "base", "base\n", "base");
        run(p, &["switch", "-c", "feature/pick"]).unwrap();
        commit(p, "feature", "picked\n", "feature change");
        let picked = load(p).unwrap().head;
        operate(p, &Operation::Checkout("main".into())).unwrap();
        commit(p, "main", "main\n", "main change");
        operate(p, &Operation::CherryPick(picked)).unwrap();
        let repo = load(p).unwrap();
        assert_eq!(repo.branch, "main");
        assert_eq!(
            repo.commits
                .iter()
                .find(|c| c.oid == repo.head)
                .unwrap()
                .subject,
            "feature change"
        );
        assert_eq!(
            std::fs::read_to_string(p.join("feature")).unwrap(),
            "picked\n"
        );
        assert!(!repo.cherry_pick_in_progress);
    }

    #[test]
    fn cherry_pick_conflict_can_be_aborted_or_resolved_and_continued() {
        let d = fixture();
        let p = d.path();
        commit(p, "shared", "base\n", "base");
        run(p, &["switch", "-c", "feature"]).unwrap();
        commit(p, "shared", "feature\n", "feature change");
        let picked = load(p).unwrap().head;
        operate(p, &Operation::Checkout("main".into())).unwrap();
        commit(p, "shared", "main\n", "main change");
        let before = load(p).unwrap().head;
        assert!(operate(p, &Operation::CherryPick(picked.clone())).is_err());
        assert!(load(p).unwrap().cherry_pick_in_progress);
        operate(p, &Operation::AbortCherryPick).unwrap();
        assert_eq!(load(p).unwrap().head, before);
        assert_eq!(std::fs::read_to_string(p.join("shared")).unwrap(), "main\n");
        assert!(!load(p).unwrap().cherry_pick_in_progress);
        assert!(operate(p, &Operation::CherryPick(picked)).is_err());
        std::fs::write(p.join("shared"), "resolved\n").unwrap();
        operate(p, &Operation::Stage("shared".into())).unwrap();
        operate(p, &Operation::ContinueCherryPick).unwrap();
        assert!(!load(p).unwrap().cherry_pick_in_progress);
        assert_eq!(text(p, &["show", "HEAD:shared"]).unwrap(), "resolved");
    }

    #[test]
    fn checkout_remote_tracks_branch_and_commit_checkout_is_detached() {
        let d = fixture();
        let p = d.path();
        commit(p, "a", "base\n", "base");
        let oid = load(p).unwrap().head;
        run(
            p,
            &[
                "remote",
                "add",
                "origin",
                "https://example.invalid/repo.git",
            ],
        )
        .unwrap();
        run(p, &["update-ref", "refs/remotes/origin/feature/ui", &oid]).unwrap();
        operate(p, &Operation::CheckoutRemote("origin/feature/ui".into())).unwrap();
        assert_eq!(load(p).unwrap().branch, "feature/ui");
        assert_eq!(
            text(p, &["rev-parse", "--abbrev-ref", "@{upstream}"]).unwrap(),
            "origin/feature/ui"
        );
        operate(p, &Operation::CheckoutCommit(oid.clone())).unwrap();
        assert_eq!(load(p).unwrap().branch, "detached HEAD");
        assert_eq!(load(p).unwrap().head, oid);
        assert!(operate(p, &Operation::CheckoutCommit("--help".into())).is_err());
        assert!(operate(p, &Operation::CherryPick("--help".into())).is_err());
    }

    fn remote_update_fixture() -> (tempfile::TempDir, tempfile::TempDir, tempfile::TempDir) {
        let server = tempfile::tempdir().unwrap();
        run(server.path(), &["init", "--bare"]).unwrap();
        let seed = fixture();
        commit(seed.path(), "shared", "base\n", "base");
        run(
            seed.path(),
            &["remote", "add", "origin", server.path().to_str().unwrap()],
        )
        .unwrap();
        run(seed.path(), &["push", "origin", "main"]).unwrap();
        run(seed.path(), &["switch", "-c", "feature/ui"]).unwrap();
        run(seed.path(), &["push", "origin", "feature/ui"]).unwrap();
        let client = tempfile::tempdir().unwrap();
        run(
            client.path(),
            &["clone", "-b", "main", server.path().to_str().unwrap(), "."],
        )
        .unwrap();
        for (key, value) in [
            ("user.name", "Test User"),
            ("user.email", "test@example.invalid"),
            ("commit.gpgsign", "false"),
        ] {
            run(client.path(), &["config", key, value]).unwrap();
        }
        (server, seed, client)
    }

    #[test]
    fn remote_double_click_creates_fetches_and_fast_forwards_tracking_branch() {
        let (_server, seed, client) = remote_update_fixture();
        let p = client.path();
        let op = Operation::UpdateLocalFromRemote("origin/feature/ui".into());
        let main = resolve_commit(p, "main").unwrap();
        operate(p, &op).unwrap();
        assert_eq!(load(p).unwrap().branch, "feature/ui");
        assert_eq!(
            text(p, &["rev-parse", "--abbrev-ref", "@{upstream}"]).unwrap(),
            "origin/feature/ui"
        );
        commit(seed.path(), "shared", "remote update\n", "remote update");
        run(seed.path(), &["push", "origin", "feature/ui"]).unwrap();
        std::fs::write(p.join("untracked"), "preserve").unwrap();
        operate(p, &op).unwrap();
        assert_eq!(load(p).unwrap().head, load(seed.path()).unwrap().head);
        assert_eq!(
            std::fs::read_to_string(p.join("shared")).unwrap(),
            "remote update\n"
        );
        assert_eq!(
            std::fs::read_to_string(p.join("untracked")).unwrap(),
            "preserve"
        );
        assert_eq!(resolve_commit(p, "main").unwrap(), main);
        operate(p, &Operation::Checkout("main".into())).unwrap();
        commit(seed.path(), "next", "next\n", "next remote update");
        run(seed.path(), &["push", "origin", "feature/ui"]).unwrap();
        operate(p, &op).unwrap();
        assert_eq!(load(p).unwrap().branch, "feature/ui");
        assert_eq!(load(p).unwrap().head, load(seed.path()).unwrap().head);
        // A differently named tracking branch is preferred; local-only commits are retained.
        run(p, &["branch", "-m", "custom-local"]).unwrap();
        commit(p, "local", "keep\n", "local only");
        let ahead = load(p).unwrap().head;
        operate(p, &Operation::Checkout("main".into())).unwrap();
        operate(p, &op).unwrap();
        assert_eq!(load(p).unwrap().branch, "custom-local");
        assert_eq!(load(p).unwrap().head, ahead);
    }

    #[test]
    fn remote_update_rejects_divergence_and_unrelated_upstream_without_switching() {
        let (_server, seed, client) = remote_update_fixture();
        let p = client.path();
        let op = Operation::UpdateLocalFromRemote("origin/feature/ui".into());
        operate(p, &op).unwrap();
        commit(p, "local", "keep\n", "local only");
        let local = load(p).unwrap().head;
        operate(p, &Operation::Checkout("main".into())).unwrap();
        let head = load(p).unwrap().head;
        commit(seed.path(), "remote", "new\n", "remote only");
        run(seed.path(), &["push", "origin", "feature/ui"]).unwrap();
        assert!(operate(p, &op).unwrap_err().to_string().contains("分岐"));
        assert_eq!(load(p).unwrap().branch, "main");
        assert_eq!(load(p).unwrap().head, head);
        assert_eq!(resolve_commit(p, "feature/ui").unwrap(), local);
        run(
            p,
            &["branch", "--set-upstream-to=origin/main", "feature/ui"],
        )
        .unwrap();
        assert!(
            operate(p, &op)
                .unwrap_err()
                .to_string()
                .contains("別のリモート")
        );
        assert_eq!(resolve_commit(p, "feature/ui").unwrap(), local);
    }

    #[test]
    fn remote_update_preserves_dirty_files_and_blocks_in_progress_operations() {
        let (_server, seed, client) = remote_update_fixture();
        let p = client.path();
        let op = Operation::UpdateLocalFromRemote("origin/feature/ui".into());
        // Existing same-name branch without an upstream is adopted after a successful update.
        run(p, &["branch", "feature/ui"]).unwrap();
        operate(p, &op).unwrap();
        assert_eq!(
            text(p, &["rev-parse", "--abbrev-ref", "@{upstream}"]).unwrap(),
            "origin/feature/ui"
        );
        let before = load(p).unwrap().head;
        std::fs::write(p.join("shared"), "staged\n").unwrap();
        operate(p, &Operation::Stage("shared".into())).unwrap();
        std::fs::write(p.join("shared"), "working\n").unwrap();
        let index = text(p, &["write-tree"]).unwrap();
        commit(seed.path(), "shared", "remote\n", "remote change");
        run(seed.path(), &["push", "origin", "feature/ui"]).unwrap();
        assert!(operate(p, &op).is_err());
        assert_eq!(load(p).unwrap().head, before);
        assert_eq!(text(p, &["write-tree"]).unwrap(), index);
        assert_eq!(
            std::fs::read_to_string(p.join("shared")).unwrap(),
            "working\n"
        );
        std::fs::write(p.join(".git/CHERRY_PICK_HEAD"), &before).unwrap();
        assert!(operate(p, &op).unwrap_err().to_string().contains("進行中"));
        assert!(operate(p, &Operation::UpdateLocalFromRemote("--help".into())).is_err());
    }

    #[test]
    fn remote_update_does_not_change_branch_checked_out_in_another_worktree() {
        let (_server, seed, client) = remote_update_fixture();
        let p = client.path();
        let op = Operation::UpdateLocalFromRemote("origin/feature/ui".into());
        operate(p, &op).unwrap();
        let before = load(p).unwrap().head;
        operate(p, &Operation::Checkout("main".into())).unwrap();
        let tree = tempfile::tempdir().unwrap();
        run(
            p,
            &[
                "worktree",
                "add",
                tree.path().to_str().unwrap(),
                "feature/ui",
            ],
        )
        .unwrap();
        commit(seed.path(), "next", "next\n", "next remote update");
        run(seed.path(), &["push", "origin", "feature/ui"]).unwrap();
        assert!(operate(p, &op).is_err());
        assert_eq!(load(p).unwrap().branch, "main");
        assert_eq!(resolve_commit(p, "feature/ui").unwrap(), before);
        assert_eq!(load(tree.path()).unwrap().head, before);
    }

    #[test]
    fn delete_local_branch_preserves_files_and_rejects_current_unmerged_and_stale_refs() {
        let d = fixture();
        let p = d.path();
        commit(p, "base", "base\n", "base");
        let base = load(p).unwrap().head;
        let deletion = |name: &str, oid: &str| Operation::DeleteBranch {
            name: name.into(),
            remote: false,
            expected_oid: oid.into(),
        };
        assert!(
            operate(p, &deletion("main", &base))
                .unwrap_err()
                .to_string()
                .contains("使用中")
        );
        run(p, &["branch", "merged"]).unwrap();
        std::fs::write(p.join("base"), "staged\n").unwrap();
        operate(p, &Operation::Stage("base".into())).unwrap();
        std::fs::write(p.join("base"), "working\n").unwrap();
        let index = text(p, &["write-tree"]).unwrap();
        operate(p, &deletion("merged", &base)).unwrap();
        assert!(resolve_commit(p, "refs/heads/merged").is_err());
        assert_eq!(text(p, &["write-tree"]).unwrap(), index);
        assert_eq!(
            std::fs::read_to_string(p.join("base")).unwrap(),
            "working\n"
        );
        run(
            p,
            &[
                "restore",
                "--source=HEAD",
                "--staged",
                "--worktree",
                "--",
                "base",
            ],
        )
        .unwrap();
        run(p, &["switch", "-c", "unmerged"]).unwrap();
        commit(p, "feature", "feature\n", "unmerged feature");
        let feature = load(p).unwrap().head;
        operate(p, &Operation::Checkout("main".into())).unwrap();
        assert!(
            operate(p, &deletion("unmerged", &base))
                .unwrap_err()
                .to_string()
                .contains("位置が変わり")
        );
        assert!(
            operate(p, &deletion("unmerged", &feature))
                .unwrap_err()
                .to_string()
                .contains("未マージ")
        );
        assert_eq!(resolve_commit(p, "refs/heads/unmerged").unwrap(), feature);
        assert!(operate(p, &deletion("--help", &base)).is_err());
    }

    #[test]
    fn delete_local_branch_rejects_other_worktree() {
        let d = fixture();
        let p = d.path();
        commit(p, "base", "base\n", "base");
        let oid = load(p).unwrap().head;
        let tree = tempfile::tempdir().unwrap();
        run(
            p,
            &[
                "worktree",
                "add",
                "-b",
                "other",
                tree.path().to_str().unwrap(),
            ],
        )
        .unwrap();
        let op = Operation::DeleteBranch {
            name: "other".into(),
            remote: false,
            expected_oid: oid.clone(),
        };
        assert!(operate(p, &op).unwrap_err().to_string().contains("使用中"));
        assert_eq!(load(tree.path()).unwrap().head, oid);
        assert_eq!(resolve_commit(p, "refs/heads/other").unwrap(), oid);
    }

    #[test]
    fn delete_remote_branch_deletes_server_ref_and_retains_local_branch() {
        let (server, _seed, client) = remote_update_fixture();
        let p = client.path();
        operate(p, &Operation::CheckoutRemote("origin/feature/ui".into())).unwrap();
        let oid = load(p).unwrap().head;
        operate(
            p,
            &Operation::DeleteBranch {
                name: "origin/feature/ui".into(),
                remote: true,
                expected_oid: oid.clone(),
            },
        )
        .unwrap();
        assert!(resolve_commit(server.path(), "refs/heads/feature/ui").is_err());
        assert!(resolve_commit(p, "refs/remotes/origin/feature/ui").is_err());
        assert_eq!(resolve_commit(p, "refs/heads/feature/ui").unwrap(), oid);
        assert_eq!(load(p).unwrap().branch, "feature/ui");
        assert_eq!(load(p).unwrap().head, oid);
    }

    #[test]
    fn delete_remote_branch_lease_rejects_new_server_commit() {
        let (server, seed, client) = remote_update_fixture();
        let p = client.path();
        let old = resolve_commit(p, "refs/remotes/origin/feature/ui").unwrap();
        commit(seed.path(), "next", "next\n", "another user pushed");
        run(seed.path(), &["push", "origin", "feature/ui"]).unwrap();
        let latest = load(seed.path()).unwrap().head;
        let op = Operation::DeleteBranch {
            name: "origin/feature/ui".into(),
            remote: true,
            expected_oid: old.clone(),
        };
        assert!(operate(p, &op).is_err());
        assert_eq!(
            resolve_commit(server.path(), "refs/heads/feature/ui").unwrap(),
            latest
        );
        assert_eq!(
            resolve_commit(p, "refs/remotes/origin/feature/ui").unwrap(),
            old
        );
        run(p, &["fetch", "origin"]).unwrap();
        assert!(
            operate(p, &op)
                .unwrap_err()
                .to_string()
                .contains("位置が変わり")
        );
        assert_eq!(
            resolve_commit(server.path(), "refs/heads/feature/ui").unwrap(),
            latest
        );
    }
    #[test]
    fn graph_history_includes_detached_worktree_heads_without_duplicate_commits() {
        let d = fixture();
        let p = d.path();
        commit(p, "base", "base\n", "base");
        let base = load(p).unwrap().head;
        let outer = tempfile::tempdir().unwrap();
        let first = outer.path().join("first");
        let second = outer.path().join("second");
        for tree in [&first, &second] {
            run(
                p,
                &[
                    "worktree",
                    "add",
                    "--detach",
                    tree.to_str().unwrap(),
                    "HEAD",
                ],
            )
            .unwrap();
        }
        let repo = load(p).unwrap();
        assert_eq!(repo.worktrees.len(), 3);
        assert_eq!(repo.commits.len(), 1);
        assert!(repo.worktrees.iter().all(|tree| tree.head == base));
        commit(
            &first,
            "detached",
            "worktree only\n",
            "detached worktree commit",
        );
        let head = load(&first).unwrap().head;
        let repo = load(p).unwrap();
        assert_eq!(repo.head, base);
        assert_eq!(repo.commits.len(), 2);
        assert_eq!(
            repo.commits
                .iter()
                .filter(|commit| commit.oid == head)
                .count(),
            1
        );
        assert!(!repo.branches.iter().any(|branch| branch.oid == head));
        assert!(
            repo.worktrees
                .iter()
                .any(|tree| tree.head == head && tree.branch == "detached HEAD")
        );
        assert!(
            history_at(p, &head)
                .unwrap()
                .iter()
                .any(|commit| commit.oid == head)
        );
    }

    #[test]
    fn worktree_detach_releases_branch_and_preserves_index_and_working_files() {
        let d = fixture();
        let p = d.path();
        commit(p, "file", "base\n", "base");
        let outer = tempfile::tempdir().unwrap();
        let linked = outer.path().join("linked worktree");
        run(
            p,
            &["worktree", "add", "-b", "feature", linked.to_str().unwrap()],
        )
        .unwrap();
        let target = worktrees(p)
            .unwrap()
            .into_iter()
            .find(|tree| !tree.main)
            .unwrap();
        let before = load(p).unwrap().head;
        std::fs::write(linked.join("file"), "staged\n").unwrap();
        operate(&linked, &Operation::Stage("file".into())).unwrap();
        std::fs::write(linked.join("file"), "working\n").unwrap();
        std::fs::write(linked.join("untracked"), "keep\n").unwrap();
        let index = text(&linked, &["write-tree"]).unwrap();
        operate(
            p,
            &Operation::Worktree {
                target: target.clone(),
                action: WorktreeAction::Detach,
            },
        )
        .unwrap();
        let updated = load(&linked).unwrap();
        assert_eq!(updated.branch, "detached HEAD");
        assert_eq!(updated.head, target.head);
        assert_eq!(text(&linked, &["write-tree"]).unwrap(), index);
        assert_eq!(
            std::fs::read_to_string(linked.join("file")).unwrap(),
            "working\n"
        );
        assert_eq!(
            std::fs::read_to_string(linked.join("untracked")).unwrap(),
            "keep\n"
        );
        assert_eq!(load(p).unwrap().head, before);
        operate(
            p,
            &Operation::DeleteBranch {
                name: "feature".into(),
                remote: false,
                expected_oid: target.head,
            },
        )
        .unwrap();
        assert!(resolve_commit(p, "refs/heads/feature").is_err());
        assert_eq!(load(&linked).unwrap().branch, "detached HEAD");
    }

    #[test]
    fn worktree_lock_unlock_and_remove_keep_the_branch() {
        let d = fixture();
        let p = d.path();
        commit(p, "file", "base\n", "base");
        let outer = tempfile::tempdir().unwrap();
        let linked = outer.path().join("linked");
        run(
            p,
            &["worktree", "add", "-b", "feature", linked.to_str().unwrap()],
        )
        .unwrap();
        let list = worktrees(p).unwrap();
        let main = list[0].clone();
        let original = list[1].clone();
        assert!(main.main && !original.main);
        assert!(
            operate(
                p,
                &Operation::Worktree {
                    target: main.clone(),
                    action: WorktreeAction::Remove
                }
            )
            .is_err()
        );
        assert!(
            operate(
                p,
                &Operation::Worktree {
                    target: main,
                    action: WorktreeAction::Lock
                }
            )
            .is_err()
        );
        assert!(
            operate(
                &linked,
                &Operation::Worktree {
                    target: original.clone(),
                    action: WorktreeAction::Remove
                }
            )
            .is_err()
        );
        operate(
            p,
            &Operation::Worktree {
                target: original.clone(),
                action: WorktreeAction::Lock,
            },
        )
        .unwrap();
        let locked = worktrees(p).unwrap().remove(1);
        assert!(locked.locked);
        assert!(
            operate(
                p,
                &Operation::Worktree {
                    target: locked.clone(),
                    action: WorktreeAction::Remove
                }
            )
            .is_err()
        );
        // A stale snapshot must not silently unlock a lock created by someone else.
        assert!(
            operate(
                p,
                &Operation::Worktree {
                    target: original,
                    action: WorktreeAction::Unlock
                }
            )
            .unwrap_err()
            .to_string()
            .contains("状態が変わり")
        );
        operate(
            p,
            &Operation::Worktree {
                target: locked,
                action: WorktreeAction::Unlock,
            },
        )
        .unwrap();
        let unlocked = worktrees(p).unwrap().remove(1);
        assert!(!unlocked.locked);
        let head = unlocked.head.clone();
        operate(
            p,
            &Operation::Worktree {
                target: unlocked,
                action: WorktreeAction::Remove,
            },
        )
        .unwrap();
        assert!(!linked.exists());
        assert_eq!(worktrees(p).unwrap().len(), 1);
        assert_eq!(resolve_commit(p, "refs/heads/feature").unwrap(), head);
    }

    #[test]
    fn worktree_operations_reject_dirty_removal_stale_head_and_in_progress_detach() {
        let d = fixture();
        let p = d.path();
        commit(p, "file", "base\n", "base");
        let outer = tempfile::tempdir().unwrap();
        let linked = outer.path().join("linked");
        run(
            p,
            &["worktree", "add", "-b", "feature", linked.to_str().unwrap()],
        )
        .unwrap();
        let target = worktrees(p).unwrap().remove(1);
        std::fs::write(linked.join("file"), "dirty\n").unwrap();
        std::fs::write(linked.join("untracked"), "keep\n").unwrap();
        assert!(
            operate(
                p,
                &Operation::Worktree {
                    target: target.clone(),
                    action: WorktreeAction::Remove
                }
            )
            .is_err()
        );
        assert_eq!(
            std::fs::read_to_string(linked.join("file")).unwrap(),
            "dirty\n"
        );
        assert_eq!(
            std::fs::read_to_string(linked.join("untracked")).unwrap(),
            "keep\n"
        );
        let marker = text(&linked, &["rev-parse", "--git-path", "MERGE_HEAD"]).unwrap();
        std::fs::write(linked.join(&marker), &target.head).unwrap();
        assert!(
            operate(
                p,
                &Operation::Worktree {
                    target: target.clone(),
                    action: WorktreeAction::Detach
                }
            )
            .unwrap_err()
            .to_string()
            .contains("進行中")
        );
        std::fs::remove_file(linked.join(marker)).unwrap();
        run(&linked, &["config", "user.name", "Test User"]).unwrap();
        run(&linked, &["config", "user.email", "test@example.invalid"]).unwrap();
        run(&linked, &["config", "commit.gpgsign", "false"]).unwrap();
        commit(&linked, "next", "next\n", "new head");
        let head = load(&linked).unwrap().head;
        for action in [WorktreeAction::Detach, WorktreeAction::Remove] {
            assert!(
                operate(
                    p,
                    &Operation::Worktree {
                        target: target.clone(),
                        action
                    }
                )
                .unwrap_err()
                .to_string()
                .contains("状態が変わり")
            );
            assert_eq!(load(&linked).unwrap().head, head);
            assert_eq!(load(&linked).unwrap().branch, "feature");
        }
    }

    #[test]
    fn missing_worktree_registration_can_be_removed_individually() {
        let d = fixture();
        let p = d.path();
        commit(p, "file", "base\n", "base");
        let outer = tempfile::tempdir().unwrap();
        let linked = outer.path().join("gone");
        run(
            p,
            &["worktree", "add", "-b", "feature", linked.to_str().unwrap()],
        )
        .unwrap();
        let other = outer.path().join("keep");
        run(
            p,
            &["worktree", "add", "-b", "other", other.to_str().unwrap()],
        )
        .unwrap();
        let linked = linked.canonicalize().unwrap();
        std::fs::remove_dir_all(&linked).unwrap();
        let target = worktrees(p)
            .unwrap()
            .into_iter()
            .find(|tree| tree.path == linked)
            .unwrap();
        assert!(target.prunable);
        operate(
            p,
            &Operation::Worktree {
                target,
                action: WorktreeAction::Remove,
            },
        )
        .unwrap();
        assert_eq!(worktrees(p).unwrap().len(), 2);
        assert!(other.exists());
        assert!(resolve_commit(p, "refs/heads/feature").is_ok());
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
        operate(p, &Operation::Checkout("old".into())).unwrap();
        std::fs::write(p.join("saved.txt"), "old stash\n").unwrap();
        let dirty_old = load(p).unwrap();
        assert_eq!(dirty_old.head, target);
        assert!(dirty_old.commits.iter().any(|c| c.oid == target));
        operate(p, &Operation::Stash).unwrap();
        operate(p, &Operation::Checkout("main".into())).unwrap();
        let repo = load(p).unwrap();
        let stash = &repo.stashes[0];
        assert!(!repo.commits.iter().any(|commit| commit.oid == stash.oid));
        let history = history_at(p, &stash.oid).unwrap();
        let snapshot = history
            .iter()
            .position(|commit| commit.oid == stash.oid)
            .unwrap();
        let base = history
            .iter()
            .position(|commit| commit.oid == target)
            .unwrap();
        assert!(snapshot < base);
        assert_eq!(history[snapshot].stash.as_deref(), Some("stash@{0}"));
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
    fn graph_contains_all_stashes_once_and_omits_internal_snapshots() {
        let d = fixture();
        let p = d.path();
        commit(p, "tracked", "base\n", "base");
        let base = load(p).unwrap().head;
        for n in 0..2 {
            std::fs::write(p.join("tracked"), format!("stash {n}\n")).unwrap();
            operate(p, &Operation::Stage("tracked".into())).unwrap();
            std::fs::write(p.join("untracked"), format!("new {n}\n")).unwrap();
            operate(p, &Operation::Stash).unwrap();
        }
        let repo = load(p).unwrap();
        assert_eq!(repo.commits.len(), 3);
        assert_eq!(repo.commits[0].stash.as_deref(), Some("stash@{0}"));
        assert_eq!(repo.commits[1].stash.as_deref(), Some("stash@{1}"));
        assert_eq!(repo.commits[2].oid, base);
        for stash in &repo.stashes {
            let snapshot = repo
                .commits
                .iter()
                .find(|commit| commit.oid == stash.oid)
                .unwrap();
            assert_eq!(snapshot.stash.as_deref(), Some(stash.name.as_str()));
            assert_eq!(snapshot.parents[0], base);
            assert_eq!(snapshot.parents.len(), 3);
            for internal in snapshot.parents.iter().skip(1) {
                assert!(!repo.commits.iter().any(|commit| commit.oid == *internal));
            }
            let history = history_at(p, &stash.oid).unwrap();
            assert!(history.iter().any(|commit| commit.oid == stash.oid));
            let detail = detail(p, &Selection::Stash(stash.oid.clone())).unwrap();
            assert!(detail.files.iter().any(|file| file.path == "untracked"));
        }
        let dropped = repo.stashes[0].oid.clone();
        run(p, &["stash", "drop", "stash@{0}"]).unwrap();
        let repo = load(p).unwrap();
        assert_eq!(repo.commits.len(), 2);
        assert!(!repo.commits.iter().any(|commit| commit.oid == dropped));
        assert_eq!(repo.commits[0].stash.as_deref(), Some("stash@{0}"));
    }

    #[test]
    fn stash_graph_keeps_base_after_source_branch_is_deleted() {
        let d = fixture();
        let p = d.path();
        commit(p, "base", "base\n", "main base");
        run(p, &["switch", "-c", "temporary"]).unwrap();
        commit(p, "feature", "feature\n", "feature base");
        let base = load(p).unwrap().head;
        std::fs::write(p.join("feature"), "saved\n").unwrap();
        operate(p, &Operation::Stash).unwrap();
        operate(p, &Operation::Checkout("main".into())).unwrap();
        run(p, &["branch", "-D", "temporary"]).unwrap();
        let repo = load(p).unwrap();
        assert_eq!(repo.commits.len(), 3);
        let snapshot = repo
            .commits
            .iter()
            .position(|commit| commit.stash.is_some())
            .unwrap();
        let base = repo
            .commits
            .iter()
            .position(|commit| commit.oid == base)
            .unwrap();
        assert!(snapshot < base);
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
