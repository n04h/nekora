//! Git is invoked with separate arguments, literal pathspecs and no shell.
mod partial;
use crate::i18n::{tr, tr_format};
use anyhow::{Context, Result, bail};
pub use partial::HunkLines;
use std::{
    collections::{HashMap, HashSet},
    io::{BufRead, BufReader, Read, Seek, Write},
    ops::Range,
    path::{Path, PathBuf},
    process::{Child, Command, Output, Stdio},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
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

impl Commit {
    pub fn matches_search(&self, query: &str) -> bool {
        matches_commit_search(&self.oid, &self.subject, &self.author, query)
            || self
                .stash
                .as_ref()
                .is_some_and(|name| name.to_lowercase().contains(query))
    }
}

fn matches_commit_search(oid: &str, subject: &str, author: &str, query: &str) -> bool {
    oid.starts_with(query)
        || subject.to_lowercase().contains(query)
        || author.to_lowercase().contains(query)
}
#[derive(Clone, Debug)]
pub struct Branch {
    pub name: String,
    pub oid: String,
    pub remote: bool,
}
#[derive(Clone, Debug)]
pub struct Tag {
    pub name: String,
    pub oid: String,
    pub target: String,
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
    pub commit_stats: Option<DiffStats>,
    pub staged_stats: Option<DiffStats>,
    pub unstaged_stats: Option<DiffStats>,
    pub staged: bool,
    pub unstaged: bool,
    pub stash_untracked: bool,
}
impl FileChange {
    pub fn conflicted(&self) -> bool {
        self.status.contains('U') || matches!(self.status.as_str(), "AA" | "DD")
    }

    pub fn diff_stats(&self, staged: Option<bool>) -> Option<DiffStats> {
        match staged {
            None => self.commit_stats,
            Some(true) => self.staged_stats,
            Some(false) => self.unstaged_stats,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DiffStats {
    pub added: usize,
    pub deleted: usize,
}
#[derive(Clone, Debug)]
pub struct Hunk {
    start: usize,
    end: usize,
    pub line_count: usize,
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
        let mut seen_file = false;
        for line in patch.split_inclusive('\n') {
            if line.starts_with("diff --git ") {
                if seen_file {
                    // A type change can produce two records for the same path.
                    return Self {
                        patch,
                        hunks: Vec::new(),
                    };
                }
                seen_file = true;
            }
            if line.starts_with("@@ ") {
                if let Some(hunk) = hunks.last_mut() {
                    hunk.end = offset;
                }
                hunks.push(Hunk {
                    start: offset,
                    end: 0,
                    line_count: 1,
                });
            } else if let Some(hunk) = hunks.last_mut() {
                hunk.line_count += 1;
            }
            offset += line.len();
        }
        if let Some(hunk) = hunks.last_mut() {
            hunk.end = patch.len();
        }
        Self { patch, hunks }
    }

    pub fn can_discard(&self) -> bool {
        self.hunks.first().is_some_and(|first| {
            !self.patch[..first.start].lines().any(|line| {
                line.ends_with(" 160000")
                    && (line.starts_with("index ")
                        || line.starts_with("new file mode ")
                        || line.starts_with("deleted file mode "))
            })
        })
    }

    fn selected(&self, index: usize, keep_mode_changes: bool) -> Result<String> {
        let hunk = self
            .hunks
            .get(index)
            .context(tr!("Hunk not found", "ハンクが見つかりません"))?;
        let header = &self.patch[..self.hunks[0].start];
        let mut patch = String::with_capacity(header.len() + hunk.end - hunk.start);
        // A content-only discard must preserve executable-bit changes. Keep new/deleted
        // file headers so reversing an addition or deletion retains its Git semantics.
        for line in header.split_inclusive('\n') {
            if keep_mode_changes
                || !(line.starts_with("old mode ") || line.starts_with("new mode "))
            {
                patch.push_str(line);
            }
        }
        patch.push_str(&self.patch[hunk.start..hunk.end]);
        Ok(patch)
    }
}
#[derive(Clone, Debug)]
pub struct Repository {
    pub path: PathBuf,
    pub name: String,
    pub branch: String,
    pub head: String,
    pub commits: Vec<Commit>,
    pub history_cursor: Option<HistoryCursor>,
    pub branches: Vec<Branch>,
    pub tags: Vec<Tag>,
    pub stashes: Vec<Stash>,
    pub worktrees: Vec<Worktree>,
    pub changes: Arc<[FileChange]>,
    pub staged_snapshot: Arc<[u8]>,
    pub remotes: Vec<String>,
    pub cherry_pick_in_progress: bool,
    pub rebase_in_progress: bool,
}

#[derive(Clone, Debug)]
pub struct HistoryCursor {
    roots: Arc<str>,
    pub range: Range<usize>,
    pub has_older: bool,
}

pub struct HistoryPage {
    pub commits: Vec<Commit>,
    pub cursor: HistoryCursor,
}

impl Repository {
    pub fn replace_history(&mut self, page: HistoryPage) {
        self.commits = page.commits;
        self.history_cursor = Some(page.cursor);
    }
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
    pub files: Arc<[FileChange]>,
    pub staged_snapshot: Arc<[u8]>,
    pub signature: Option<CommitSignature>,
    pub message: String,
}

impl Detail {
    pub fn working(files: Arc<[FileChange]>, staged_snapshot: Arc<[u8]>) -> Self {
        Self {
            commit: Commit::default(),
            files,
            staged_snapshot,
            signature: None,
            message: String::new(),
        }
    }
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
            Self::Unsigned => tr!("Unsigned", "未署名"),
            Self::Verified => tr!("Verified signature", "署名検証済み"),
            Self::Untrusted => tr!("Signed, trust unverified", "署名あり・信頼未確認"),
            Self::Bad => tr!("Invalid signature", "署名不正"),
            Self::ExpiredSignature => tr!("Expired signature", "署名期限切れ"),
            Self::ExpiredKey => tr!("Expired signing key", "署名鍵期限切れ"),
            Self::RevokedKey => tr!("Revoked signing key", "署名鍵失効"),
            Self::Unverifiable => tr!("Signed, could not verify", "署名あり・検証不可"),
            Self::Unknown => tr!("Unknown signature status", "署名状態不明"),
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
    let data = history_bytes(path, &["cat-file", "commit", oid], None, MAX_COMMIT_BYTES)?;
    let raw = String::from_utf8_lossy(&data);
    let headers = raw
        .split_once("\n\n")
        .map_or(raw.as_ref(), |(headers, _)| headers);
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
        tr!("Unknown", "不明")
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
        Some(&"diff" | &"add" | &"restore" | &"rm" | &"mv" | &"status" | &"ls-tree")
    ) {
        c.env("GIT_LITERAL_PATHSPECS", "1");
    }
    c
}
pub fn run(path: &Path, args: &[&str]) -> Result<Vec<u8>> {
    if matches!(args.first(), Some(&"fetch" | &"pull" | &"push")) {
        return remote_output(path, args, Duration::from_secs(300));
    }
    let output = command(path, args)
        .output()
        .context(tr!("Could not start Git", "Gitを起動できませんでした"))?;
    checked_stdout(output)
}

fn remote_output(path: &Path, args: &[&str], timeout: Duration) -> Result<Vec<u8>> {
    use rustix::process::{Pid, Signal, kill_process_group};
    use std::os::unix::process::CommandExt;

    // Helpers (including SSH) can inherit Git's pipes. Keep the output off
    // pipes so neither a full buffer nor a stuck helper can block the deadline.
    let mut stdout = tempfile::tempfile()?;
    let mut stderr = tempfile::tempfile()?;
    let mut child = command(path, args)
        .process_group(0)
        .stdout(stdout.try_clone()?)
        .stderr(stderr.try_clone()?)
        .spawn()
        .context(tr!("Could not start Git", "Gitを起動できませんでした"))?;
    let start = Instant::now();
    loop {
        if let Some(status) = child.try_wait()? {
            let output = if status.success() {
                &mut stdout
            } else {
                &mut stderr
            };
            output.rewind()?;
            let mut data = Vec::new();
            output.read_to_end(&mut data)?;
            if !status.success() {
                bail!("{}", String::from_utf8_lossy(&data).trim());
            }
            return Ok(data);
        }
        if start.elapsed() >= timeout {
            let group = Pid::from_child(&child);
            let _ = kill_process_group(group, Signal::TERM);
            // Keep the group leader unreaped until the final signal to avoid PID reuse.
            std::thread::sleep(Duration::from_millis(250));
            let _ = kill_process_group(group, Signal::KILL);
            let _ = child.kill();
            child.wait()?;
            bail!(tr!(
                "Git timed out. Check the local and remote state before retrying.",
                "Git操作がタイムアウトしました。再試行前にローカルとリモートの状態を確認してください。"
            ));
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

fn checked_stdout(output: Output) -> Result<Vec<u8>> {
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
fn git_path(path: &Path, args: &[&str]) -> Result<PathBuf> {
    use std::{ffi::OsStr, os::unix::ffi::OsStrExt};
    let raw = run(path, args)?;
    Ok(PathBuf::from(OsStr::from_bytes(
        raw.strip_suffix(b"\n").unwrap_or(&raw),
    )))
}

fn file_name(bytes: &[u8]) -> Result<&str> {
    std::str::from_utf8(bytes).context(tr!(
        "A Git file name is not valid UTF-8 and cannot be displayed safely",
        "UTF-8 でないファイル名があるため、安全に表示できません"
    ))
}

fn git_dir(path: &Path) -> Result<PathBuf> {
    git_path(path, &["rev-parse", "--absolute-git-dir"])
}

/// These operation markers belong to the individual worktree's Git directory.
fn ensure_no_git_operation(path: &Path, message: &str) -> Result<()> {
    let directory = git_dir(path)?;
    for marker in [
        "MERGE_HEAD",
        "CHERRY_PICK_HEAD",
        "REVERT_HEAD",
        "rebase-merge",
        "rebase-apply",
        "sequencer",
    ] {
        if directory.join(marker).try_exists()? {
            bail!("{message}");
        }
    }
    Ok(())
}

fn has_head(path: &Path) -> bool {
    run(path, &["rev-parse", "--verify", "HEAD"]).is_ok()
}
const MAX_HISTORY_BYTES: usize = 8 * 1024 * 1024;
const MAX_COMMIT_BYTES: usize = 1024 * 1024;

fn history_size_error() -> anyhow::Error {
    anyhow::anyhow!(tr!(
        "Commit data exceeds the history display limit",
        "コミットデータが履歴の表示上限を超えています"
    ))
}

fn history_bytes(path: &Path, args: &[&str], roots: Option<&str>, limit: usize) -> Result<Vec<u8>> {
    limited_output(
        path,
        args,
        roots.map(str::as_bytes),
        limit,
        false,
        history_size_error,
    )
}

fn parse_commits(raw: &[u8]) -> Vec<Commit> {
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
    result
}
// Keep the body field empty until the user opens commit details.
const HISTORY_FORMAT: &str = "--format=%H%x00%P%x00%an%x00%ae%x00%at%x00%s%x00%x00%D%x00";
const DETAIL_FORMAT: &str = "--format=%H%x00%P%x00%an%x00%ae%x00%at%x00%s%x00%b%x00%D%x00";

fn stashes(path: &Path) -> Result<Vec<Stash>> {
    let bytes = history_bytes(
        path,
        &["stash", "list", "--format=%gd%x09%H%x09%gs"],
        None,
        MAX_HISTORY_BYTES,
    )?;
    Ok(String::from_utf8_lossy(&bytes)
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
fn stash_commits(path: &Path, stashes: &[Stash]) -> Result<Vec<Commit>> {
    if stashes.is_empty() {
        return Ok(Vec::new());
    }
    let mut args = vec![
        "log",
        "--no-walk=unsorted",
        "--no-show-signature",
        "--no-notes",
        HISTORY_FORMAT,
    ];
    args.extend(stashes.iter().map(|stash| stash.oid.as_str()));
    args.push("--");
    let mut snapshots = parse_commits(&history_bytes(path, &args, None, MAX_HISTORY_BYTES)?);
    snapshots.retain_mut(|snapshot| {
        let Some(stash) = stashes.iter().find(|stash| stash.oid == snapshot.oid) else {
            return false;
        };
        snapshot.stash = Some(stash.name.clone());
        true
    });
    Ok(snapshots)
}

fn insert_stashes(history: &mut Vec<Commit>, snapshots: Vec<Commit>) {
    // Insert oldest first so equal timestamps retain stash reflog order.
    for snapshot in snapshots.into_iter().rev() {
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

const HISTORY_PAGE_SIZE: usize = 500;

fn history_roots(path: &Path, stashes: &[Stash], worktrees: &[Worktree]) -> Result<Arc<str>> {
    let bases = history_anchors(stashes, worktrees);
    let mut args = vec![
        "rev-list",
        "--no-walk=unsorted",
        "--exclude=refs/stash",
        "--all",
        "HEAD",
    ];
    args.extend(bases.iter().map(String::as_str));
    args.push("--");
    // Use the same starting commits on every page even if refs move while scrolling.
    Ok(String::from_utf8(run(path, &args)?)?.into())
}

fn history_command(path: &Path, args: &[&str], roots: &str) -> Result<Child> {
    let mut child = command(path, args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .context(tr!("Could not start Git", "Gitを起動できませんでした"))?;
    if let Err(error) = child.stdin.take().unwrap().write_all(roots.as_bytes()) {
        let _ = child.kill();
        let _ = child.wait();
        return Err(error).context(tr!(
            "Could not pass history references to Git",
            "履歴の参照をGitに渡せませんでした"
        ));
    }
    Ok(child)
}

fn history_window(
    path: &Path,
    stashes: &[Stash],
    roots: Arc<str>,
    range: Range<usize>,
) -> Result<HistoryPage> {
    let skip = format!("--skip={}", range.start);
    let limit = format!("--max-count={}", range.len() + 1);
    let args = [
        "log",
        "--stdin",
        "--topo-order",
        &skip,
        &limit,
        "--no-show-signature",
        "--no-notes",
        HISTORY_FORMAT,
        "--",
    ];
    let raw = history_bytes(path, &args, Some(&roots), MAX_HISTORY_BYTES)?;
    let mut commits = parse_commits(&raw);
    let has_older = commits.len() > range.len();
    commits.truncate(range.len());
    let end = range.start + commits.len();
    insert_stashes(&mut commits, stash_commits(path, stashes)?);
    Ok(HistoryPage {
        commits,
        cursor: HistoryCursor {
            roots,
            range: range.start..end,
            has_older,
        },
    })
}

pub fn search_history(
    path: &Path,
    cursor: &HistoryCursor,
    stashes: &[Stash],
    query: &str,
    cancelled: &AtomicBool,
) -> Result<Vec<Commit>> {
    if cancelled.load(Ordering::Relaxed) {
        return Ok(Vec::new());
    }
    let mut snapshots = stash_commits(path, stashes)?;
    snapshots.retain(|stash| stash.matches_search(query));
    // A matching stash needs its saved HEAD to position it even when that HEAD
    // does not itself match. Keep normal hits for stashes that also have a ref.
    let stash_anchors: HashSet<_> = snapshots
        .iter()
        .flat_map(|stash| {
            std::iter::once(stash.oid.as_str()).chain(stash.parents.first().map(String::as_str))
        })
        .collect();
    let args = [
        "log",
        "--stdin",
        "--topo-order",
        "--no-show-signature",
        "--no-notes",
        "--encoding=UTF-8",
        "--format=%H%x00%P%x00%an%x00%at%x00%s%x00%D",
        "--",
    ];
    let mut child = history_command(path, &args, &cursor.roots)?;
    let scanned = (|| -> Result<Vec<Commit>> {
        let mut matches = Vec::new();
        let mut stdout = BufReader::new(child.stdout.take().unwrap());
        let mut line = Vec::new();
        let mut remaining_match_bytes = MAX_HISTORY_BYTES;
        while !cancelled.load(Ordering::Relaxed)
            && (&mut stdout)
                .take(MAX_COMMIT_BYTES as u64 + 1)
                .read_until(b'\n', &mut line)?
                > 0
        {
            if line.len() > MAX_COMMIT_BYTES {
                return Err(history_size_error());
            }
            let record = line.strip_suffix(b"\n").unwrap_or(&line);
            let record = String::from_utf8_lossy(record);
            let mut fields = record.splitn(6, '\0');
            if let (
                Some(oid),
                Some(parents),
                Some(author),
                Some(timestamp),
                Some(subject),
                Some(refs),
            ) = (
                fields.next(),
                fields.next(),
                fields.next(),
                fields.next(),
                fields.next(),
                fields.next(),
            ) && (stash_anchors.contains(oid)
                || matches_commit_search(oid, subject, author, query))
            {
                remaining_match_bytes = remaining_match_bytes
                    .checked_sub(line.len())
                    .ok_or_else(history_size_error)?;
                matches.push(Commit {
                    oid: oid.to_owned(),
                    parents: parents.split_whitespace().map(str::to_owned).collect(),
                    author: author.to_owned(),
                    timestamp: timestamp.parse().unwrap_or(0),
                    subject: subject.to_owned(),
                    refs: refs
                        .split(", ")
                        .filter(|name| !name.is_empty())
                        .map(str::to_owned)
                        .collect(),
                    ..Default::default()
                });
            }
            line.clear();
        }
        Ok(matches)
    })();
    let was_cancelled = cancelled.load(Ordering::Relaxed);
    if was_cancelled || scanned.is_err() {
        let _ = child.kill();
    }
    let output = child.wait_with_output()?;
    if was_cancelled {
        return Ok(Vec::new());
    }
    let mut matches = scanned?;
    checked_stdout(output)?;
    insert_stashes(&mut matches, snapshots);
    matches.retain(|commit| commit.matches_search(query));
    Ok(matches)
}

pub fn older_history(path: &Path, stashes: &[Stash], cursor: HistoryCursor) -> Result<HistoryPage> {
    let start = cursor.range.end;
    let mut page = history_window(
        path,
        stashes,
        cursor.roots,
        start..start + HISTORY_PAGE_SIZE,
    )?;
    page.cursor.range.start = cursor.range.start;
    Ok(page)
}

/// Keep a bounded window of the same all-refs graph when a ref is older than
/// the initial 500 commits. Stream IDs to avoid retaining the entire history.
pub fn history_at(path: &Path, oid: &str) -> Result<HistoryPage> {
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
    let roots = history_roots(path, &stashes, &worktrees)?;
    let args = ["rev-list", "--stdin", "--topo-order", "--"];
    let mut child = history_command(path, &args, &roots)?;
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
    let index = found?.context(tr!(
        "The selected commit was not found in the history. Press ⌘R to reload.",
        "選択したコミットが履歴に見つかりません。⌘Rで再読み込みしてください。"
    ))?;
    let start = index.saturating_sub(100);
    let page = history_window(path, &stashes, roots, start..start + HISTORY_PAGE_SIZE)?;
    if !page.commits.iter().any(|c| c.oid == oid) {
        bail!(tr!(
            "The history changed. Press ⌘R to reload.",
            "履歴が変更されました。⌘Rで再読み込みしてください。"
        ));
    }
    Ok(page)
}

pub fn load(path: &Path) -> Result<Repository> {
    load_with_history(path, 0..HISTORY_PAGE_SIZE)
}

fn current_branch(path: &Path) -> String {
    // --short can return "heads/main" when a tag is also named "main".
    text(path, &["symbolic-ref", "-q", "HEAD"])
        .map(|name| name.strip_prefix("refs/heads/").unwrap_or(&name).to_owned())
        .unwrap_or_else(|_| "detached HEAD".into())
}

pub fn load_with_history(path: &Path, range: Range<usize>) -> Result<Repository> {
    let range = range.start..range.end.max(range.start + HISTORY_PAGE_SIZE);
    let path = git_path(path, &["rev-parse", "--show-toplevel"])?;
    let branch = current_branch(&path);
    let head = text(&path, &["rev-parse", "--verify", "HEAD"]).unwrap_or_default();
    let stashes = stashes(&path)?;
    let worktrees = worktrees(&path)?;
    let history = if !head.is_empty() {
        let roots = history_roots(&path, &stashes, &worktrees)?;
        let mut page = history_window(&path, &stashes, roots.clone(), range.clone())?;
        if range.start > 0 && page.commits.is_empty() {
            page = history_window(&path, &stashes, roots, 0..HISTORY_PAGE_SIZE)?;
        }
        Some(page)
    } else {
        None
    };
    let refs = text(
        &path,
        &[
            "for-each-ref",
            "--format=%(refname)%09%(*objectname)%09%(objectname)",
            "refs/heads",
            "refs/remotes",
            "refs/tags",
        ],
    )?;
    let mut branches = Vec::new();
    let mut tags = Vec::new();
    for line in refs.lines() {
        let mut fields = line.split('\t');
        if let (Some(r), Some(peeled), Some(oid)) = (fields.next(), fields.next(), fields.next()) {
            if let Some(name) = r.strip_prefix("refs/tags/") {
                // Keep the tag object's ID for sidebar actions and group by its target in the graph.
                tags.push(Tag {
                    name: name.into(),
                    oid: oid.into(),
                    target: if peeled.is_empty() { oid } else { peeled }.into(),
                });
            } else if !r.ends_with("/HEAD") {
                branches.push(Branch {
                    name: r
                        .strip_prefix("refs/heads/")
                        .or_else(|| r.strip_prefix("refs/remotes/"))
                        .unwrap_or(r)
                        .into(),
                    oid: oid.into(),
                    remote: r.starts_with("refs/remotes/"),
                });
            }
        }
    }
    let (changes, staged_snapshot) = working_changes(&path)?;
    // A dirty checkout may be older than the latest 500 commits on other refs.
    // Keep its actual HEAD available so the WIP node can connect to it.
    let history = if !changes.is_empty()
        && let Some(page) = &history
        && !page.commits.iter().any(|c| c.oid == head)
    {
        Some(history_at(&path, &head)?)
    } else {
        history
    };
    let remotes = text(&path, &["remote"])?
        .lines()
        .map(str::to_owned)
        .collect();
    let directory = git_dir(&path)?;
    let cherry_pick_in_progress = directory.join("CHERRY_PICK_HEAD").try_exists()?;
    let rebase_in_progress = is_rebasing(&directory)?;
    let mut repo = Repository {
        name: path
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .into(),
        path,
        branch,
        head,
        commits: Vec::new(),
        history_cursor: None,
        branches,
        tags,
        stashes,
        worktrees,
        changes: changes.into(),
        staged_snapshot,
        remotes,
        cherry_pick_in_progress,
        rebase_in_progress,
    };
    if let Some(page) = history {
        repo.replace_history(page);
    }
    Ok(repo)
}

fn worktrees(path: &Path) -> Result<Vec<Worktree>> {
    use std::{ffi::OsStr, os::unix::ffi::OsStrExt};
    let wt = run(path, &["worktree", "list", "--porcelain", "-z"])?;
    let mut worktrees = Vec::new();
    let mut current = Worktree::default();
    for part in wt.split(|b| *b == 0) {
        if part.is_empty() {
            if !current.path.as_os_str().is_empty() {
                current.main = worktrees.is_empty();
                worktrees.push(std::mem::take(&mut current));
            }
        } else if let Some(p) = part.strip_prefix(b"worktree ") {
            current.path = OsStr::from_bytes(p).into();
        } else if let Some(b) = part.strip_prefix(b"branch ") {
            let name = b.strip_prefix(b"refs/heads/").unwrap_or(b);
            current.branch = std::str::from_utf8(name)?.into();
        } else if let Some(head) = part.strip_prefix(b"HEAD ") {
            current.head = std::str::from_utf8(head)?.into();
        } else if part.starts_with(b"locked") {
            current.locked = true;
        } else if part == b"detached" {
            current.branch = "detached HEAD".into();
        } else if part.starts_with(b"prunable") {
            current.prunable = true;
        }
    }
    Ok(worktrees)
}
pub fn status(path: &Path) -> Result<Vec<FileChange>> {
    status_paths(path, &[])
}

// Compare full object IDs, modes and NUL-delimited names, not diff statistics.
fn staged_snapshot(path: &Path) -> Result<Arc<[u8]>> {
    Ok(run(
        path,
        &[
            "diff",
            "--cached",
            "--raw",
            "--no-abbrev",
            "--no-renames",
            "--ignore-submodules=none",
            "--no-ext-diff",
            "-z",
            "--",
        ],
    )?
    .into())
}

fn check_staged_snapshot(path: &Path, expected: &[u8]) -> Result<()> {
    if staged_snapshot(path)?.as_ref() != expected {
        bail!(tr!(
            "The index has changed. Review the staged files again before committing.",
            "ステージ内容が変わりました。再確認してからコミットしてください。"
        ));
    }
    Ok(())
}

fn working_changes(path: &Path) -> Result<(Vec<FileChange>, Arc<[u8]>)> {
    let snapshot = staged_snapshot(path)?;
    let mut files = status(path)?;
    for staged in [true, false] {
        let side = usize::from(!staged);
        let relevant = |file: &FileChange| {
            !file.conflicted() && file.status != "??" && file.status.as_bytes()[side] != b' '
        };
        if !files.iter().any(relevant) {
            continue;
        }
        let has_status = |status| {
            files
                .iter()
                .filter(|file| relevant(file))
                .any(|file| file.status.as_bytes()[side] == status)
        };
        let rename_option = if has_status(b'C') {
            "--find-copies"
        } else if has_status(b'R') {
            "--find-renames"
        } else {
            "--no-renames"
        };
        let mut options = vec![rename_option];
        if staged {
            options.push("--cached");
        }
        // Status remains available if Git cannot compute optional line counts.
        let Ok(stats) = numstat(path, &options) else {
            continue;
        };
        let stats: HashMap<_, _> = stats
            .into_iter()
            .map(|record| (record.path, (record.old_path, record.stats)))
            .collect();
        for file in files.iter_mut().filter(|file| relevant(file)) {
            let old_path = matches!(file.status.as_bytes()[side], b'R' | b'C')
                .then_some(file.old_path.as_deref())
                .flatten();
            let counts = stats
                .get(&file.path)
                .filter(|(old, _)| old.as_deref() == old_path)
                .and_then(|(_, counts)| *counts);
            if staged {
                file.staged_stats = counts;
            } else {
                file.unstaged_stats = counts;
            }
        }
    }
    if files.iter().any(|file| file.status == "??") {
        let overrides = untracked_binary_overrides(path, &files).unwrap_or_default();
        for file in files.iter_mut().filter(|file| file.status == "??") {
            file.unstaged_stats =
                untracked_stats(&path.join(&file.path), overrides.get(&file.path).copied());
        }
    }
    if files.iter().any(|f| f.staged) {
        check_staged_snapshot(path, &snapshot)?;
    }
    Ok((files, snapshot))
}

fn untracked_binary_overrides(path: &Path, files: &[FileChange]) -> Result<HashMap<String, bool>> {
    let mut input = tempfile::tempfile()?;
    for file in files.iter().filter(|file| file.status == "??") {
        input.write_all(file.path.as_bytes())?;
        input.write_all(b"\0")?;
    }
    input.rewind()?;
    let output = command(path, &["check-attr", "-z", "--stdin", "diff"])
        .stdin(input)
        .output()?;
    let raw = checked_stdout(output)?;
    let mut fields = raw.split(|&b| b == 0);
    let mut overrides = HashMap::new();
    let mut drivers = HashMap::new();
    while let (Some(file), Some(_), Some(value)) = (fields.next(), fields.next(), fields.next()) {
        let binary = match value {
            b"unset" => Some(true),
            b"set" => Some(false),
            b"unspecified" => None,
            driver => *drivers.entry(driver).or_insert_with(|| {
                let key = format!("diff.{}.binary", String::from_utf8_lossy(driver));
                text(path, &["config", "--bool", "--get", &key])
                    .ok()?
                    .parse::<bool>()
                    .ok()
            }),
        };
        if let Some(binary) = binary {
            overrides.insert(file_name(file)?.to_owned(), binary);
        }
    }
    Ok(overrides)
}

fn untracked_stats(path: &Path, binary: Option<bool>) -> Option<DiffStats> {
    use std::os::unix::ffi::OsStrExt;

    if binary == Some(true) {
        return None;
    }
    let metadata = path.symlink_metadata().ok()?;
    if metadata.file_type().is_symlink() {
        let target = std::fs::read_link(path).ok()?;
        let added = target
            .as_os_str()
            .as_bytes()
            .split_inclusive(|&b| b == b'\n')
            .count();
        return Some(DiffStats { added, deleted: 0 });
    }
    if !metadata.is_file() || metadata.len() > MAX_DIFF_FILE_BYTES {
        return None;
    }
    let mut reader = std::fs::File::open(path)
        .ok()?
        .take(MAX_DIFF_FILE_BYTES + 1);
    let mut buffer = [0; 16 * 1024];
    let mut size = 0;
    let mut lines = 0;
    let mut last = None;
    loop {
        let count = reader.read(&mut buffer).ok()?;
        if count == 0 {
            break;
        }
        let bytes = &buffer[..count];
        // Git checks the first 8000 bytes for NUL unless attributes override it.
        let sniff = 8000_u64.saturating_sub(size).min(count as u64) as usize;
        if binary.is_none() && bytes[..sniff].contains(&0) {
            return None;
        }
        size += count as u64;
        if size > MAX_DIFF_FILE_BYTES {
            return None;
        }
        lines += bytes.iter().filter(|&&b| b == b'\n').count();
        last = bytes.last().copied();
    }
    Some(DiffStats {
        added: lines + usize::from(last.is_some_and(|byte| byte != b'\n')),
        deleted: 0,
    })
}

fn status_paths(path: &Path, paths: &[&str]) -> Result<Vec<FileChange>> {
    let mut args = vec![
        "status",
        "--porcelain=v1",
        "-z",
        "--untracked-files=all",
        "--",
    ];
    args.extend_from_slice(paths);
    parse_status(&run(path, &args)?)
}

fn parse_status(raw: &[u8]) -> Result<Vec<FileChange>> {
    let mut parts = raw.split(|b| *b == 0);
    let mut files = Vec::new();
    while let Some(p) = parts.next() {
        if p.len() < 4 {
            continue;
        }
        let x = p[0] as char;
        let y = p[1] as char;
        let old_path = if x == 'R' || x == 'C' || y == 'R' || y == 'C' {
            parts.next().map(file_name).transpose()?.map(str::to_owned)
        } else {
            None
        };
        files.push(FileChange {
            path: file_name(&p[3..])?.into(),
            old_path,
            status: format!("{x}{y}"),
            staged: x != ' ' && x != '?',
            unstaged: y != ' ',
            ..Default::default()
        });
    }
    Ok(files)
}
fn empty_tree(path: &Path) -> Result<String> {
    // Ask Git for the empty tree in the repository's object format.
    text(path, &["hash-object", "-t", "tree", "--stdin"])
}

fn changed_files(
    path: &Path,
    base: &str,
    tip: &str,
    stash_untracked: bool,
) -> Result<Vec<FileChange>> {
    Ok(numstat(path, &["--no-renames", base, tip])?
        .into_iter()
        .map(|record| FileChange {
            path: record.path,
            commit_stats: record.stats,
            status: if stash_untracked { "A" } else { "M" }.into(),
            stash_untracked,
            ..Default::default()
        })
        .collect())
}

struct Numstat {
    path: String,
    old_path: Option<String>,
    stats: Option<DiffStats>,
}

fn numstat(path: &Path, options: &[&str]) -> Result<Vec<Numstat>> {
    let threshold = format!("core.bigFileThreshold={MAX_DIFF_FILE_BYTES}");
    let mut args = vec![
        "-c",
        &threshold,
        "diff",
        "--numstat",
        "-z",
        "--no-ext-diff",
        "--no-textconv",
    ];
    args.extend_from_slice(options);
    args.push("--");
    let raw = run(path, &args)?;
    let mut records = raw.split(|&b| b == 0);
    let mut stats = Vec::new();
    let parse_count = |bytes| std::str::from_utf8(bytes).ok()?.parse::<usize>().ok();
    while let Some(record) = records.next() {
        let mut fields = record.splitn(3, |&b| b == b'\t');
        let (Some(added), Some(deleted), Some(name)) =
            (fields.next(), fields.next(), fields.next())
        else {
            continue;
        };
        // Renames and copies put NUL before the old path and between the two paths.
        let (old_path, name) = if name.is_empty() {
            let (Some(old), Some(new)) = (records.next(), records.next()) else {
                break;
            };
            (Some(file_name(old)?.to_owned()), new)
        } else {
            (None, name)
        };
        stats.push(Numstat {
            path: file_name(name)?.into(),
            old_path,
            stats: parse_count(added)
                .zip(parse_count(deleted))
                .map(|(added, deleted)| DiffStats { added, deleted }),
        });
    }
    Ok(stats)
}

pub fn detail(path: &Path, selection: &Selection) -> Result<Detail> {
    if *selection == Selection::Working {
        let (files, snapshot) = working_changes(path)?;
        return Ok(Detail::working(files.into(), snapshot));
    }
    let oid = match selection {
        Selection::Commit(s) | Selection::Stash(s) => s,
        _ => unreachable!(),
    };
    let object_size = text(path, &["cat-file", "-s", oid])?.parse::<u64>()?;
    if object_size > MAX_COMMIT_BYTES as u64 {
        return Err(history_size_error());
    }
    let commit = parse_commits(&history_bytes(
        path,
        &[
            "log",
            "-1",
            "--no-show-signature",
            "--no-notes",
            DETAIL_FORMAT,
            oid,
        ],
        None,
        MAX_COMMIT_BYTES,
    )?)
    .into_iter()
    .next()
    .context(tr!("Commit not found", "コミットが見つかりません"))?;
    let base = if matches!(selection, Selection::Stash(_)) {
        format!("{oid}^1")
    } else if let Some(p) = commit.parents.first() {
        p.clone()
    } else {
        // The empty tree ID depends on the repository's object format (SHA-1/SHA-256).
        empty_tree(path)?
    };
    let mut files = changed_files(path, &base, oid, false)?;
    if matches!(selection, Selection::Stash(_)) && commit.parents.len() > 2 {
        files.extend(changed_files(
            path,
            &empty_tree(path)?,
            &commit.parents[2],
            true,
        )?);
    }
    let signature = Some(
        signature(path, &commit.oid).unwrap_or_else(|e| CommitSignature {
            status: SignatureStatus::Unknown,
            details: e.to_string(),
            ..Default::default()
        }),
    );
    let raw_message = history_bytes(
        path,
        &[
            "show",
            "-s",
            "--no-show-signature",
            "--no-notes",
            "--format=%B",
            &commit.oid,
        ],
        None,
        MAX_COMMIT_BYTES,
    )?;
    let message = String::from_utf8_lossy(&raw_message).trim_end().to_owned();
    Ok(Detail {
        commit,
        files: files.into(),
        staged_snapshot: Arc::default(),
        signature,
        message,
    })
}
pub const HUNK_CONTEXT: usize = 5;
const MAX_PREVIEW_BYTES: usize = 2_000_000;
const MAX_PREVIEW_ROWS: usize = 50_000;
const MAX_DIFF_FILE_BYTES: u64 = 32 * 1024 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PreviewLimit {
    FileSize,
    PatchBytes,
    PatchRows,
}

impl std::fmt::Display for PreviewLimit {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::FileSize => tr!(
                "Diff previews are unavailable for files larger than 32 MiB",
                "32 MiB を超えるファイルの差分はプレビューできません"
            ),
            Self::PatchBytes => tr!(
                "The diff exceeds the 2 MB preview limit",
                "差分が 2 MB を超えたため、プレビューを省略しました"
            ),
            Self::PatchRows => tr!(
                "The diff exceeds the 50,000-line preview limit",
                "差分が 50,000 行を超えたため、プレビューを省略しました"
            ),
        })
    }
}

impl std::error::Error for PreviewLimit {}

/// Read the selected version, or the previous version for a deletion.
pub fn preview_bytes(
    repo: &Path,
    selection: &Selection,
    file: &FileChange,
    staged: bool,
    max_bytes: u64,
) -> Result<Option<(Vec<u8>, bool)>> {
    let name = &file.path;
    let size_error = || {
        tr_format!(
            "Files larger than {} MiB cannot be previewed",
            "{} MiB を超えるファイルはプレビューできません",
            max_bytes / (1024 * 1024)
        )
    };
    let resolve = |spec: &str| text(repo, &["rev-parse", "--verify", "--quiet", spec]);
    let (oid, deleted) = match selection {
        Selection::Working => {
            if !(if staged { file.staged } else { file.unstaged }) {
                return Ok(None);
            }
            let deleted = if staged {
                file.status.starts_with('D')
            } else {
                file.status.ends_with('D')
            };
            if !staged && !deleted {
                let path = repo.join(name);
                anyhow::ensure!(
                    path.symlink_metadata()?.is_file(),
                    tr!(
                        "Only regular files can be previewed",
                        "通常ファイルのみプレビューできます"
                    )
                );
                let mut data = Vec::new();
                let file = std::fs::File::open(&path)?;
                anyhow::ensure!(file.metadata()?.len() <= max_bytes, "{}", size_error());
                file.take(max_bytes + 1).read_to_end(&mut data)?;
                anyhow::ensure!(data.len() as u64 <= max_bytes, "{}", size_error());
                return Ok(Some((data, false)));
            }
            let revision = if staged && deleted { "HEAD" } else { ":0" };
            (resolve(&format!("{revision}:{name}"))?, deleted)
        }
        Selection::Commit(oid) | Selection::Stash(oid) => {
            if file.stash_untracked {
                (resolve(&format!("{oid}^3:{name}"))?, false)
            } else if let Ok(blob) = resolve(&format!("{oid}:{name}")) {
                (blob, false)
            } else {
                (resolve(&format!("{oid}^1:{name}"))?, true)
            }
        }
    };
    let size: u64 = text(repo, &["cat-file", "-s", &oid])?.parse()?;
    anyhow::ensure!(size <= max_bytes, "{}", size_error());
    Ok(Some((run(repo, &["cat-file", "blob", &oid])?, deleted)))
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
            check_working_diff_size(path, file, false)?;
            return limited_patch(
                path,
                &[
                    "diff",
                    "--no-ext-diff",
                    "--no-textconv",
                    &unified,
                    "--no-index",
                    "--",
                    "/dev/null",
                    &file.path,
                ],
                true,
            );
        }
        check_working_diff_size(path, file, staged)?;
        let mut args = vec!["diff", "--no-ext-diff", "--no-textconv", &unified];
        if staged {
            args.push("--cached");
        }
        args.extend(["--", &file.path]);
        if let Some(p) = &file.old_path {
            args.push(p);
        }
        return limited_patch(path, &args, false);
    }
    let oid = match selection {
        Selection::Commit(s) | Selection::Stash(s) => s,
        _ => unreachable!(),
    };
    if file.stash_untracked {
        let empty = empty_tree(path)?;
        let snapshot = format!("{oid}^3");
        check_blob_diff_size(path, &snapshot, &file.path)?;
        return limited_patch(
            path,
            &[
                "diff",
                "--no-ext-diff",
                "--no-textconv",
                &unified,
                &empty,
                &snapshot,
                "--",
                &file.path,
            ],
            false,
        );
    }
    let parent = text(path, &["rev-parse", &format!("{oid}^1")]).or_else(|_| empty_tree(path))?;
    check_blob_diff_size(path, &parent, &file.path)?;
    check_blob_diff_size(path, oid, &file.path)?;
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
        false,
    )
}

pub fn ai_staged_patch(path: &Path) -> Result<String> {
    let patch = limited_patch(
        path,
        &[
            "diff",
            "--cached",
            "--no-ext-diff",
            "--no-textconv",
            "--no-color",
            "--no-relative",
            "--submodule=short",
            "--unified=3",
            "--",
        ],
        false,
    )?;
    if patch
        .lines()
        .any(|line| line.starts_with("* Unmerged path "))
    {
        bail!(
            "{}",
            tr!(
                "Resolve staged conflicts first.",
                "先にステージの競合を解消してください。"
            )
        );
    }
    Ok(patch)
}

fn check_blob_diff_size(path: &Path, revision: &str, name: &str) -> Result<()> {
    // A new or deleted path can be absent on one side of the diff.
    if let Ok(size) = text(path, &["cat-file", "-s", &format!("{revision}:{name}")])
        && size.parse::<u64>()? > MAX_DIFF_FILE_BYTES
    {
        return Err(PreviewLimit::FileSize.into());
    }
    Ok(())
}

fn check_working_diff_size(path: &Path, file: &FileChange, staged: bool) -> Result<()> {
    for name in std::iter::once(file.path.as_str()).chain(file.old_path.as_deref()) {
        if staged {
            check_blob_diff_size(path, "HEAD", name)?;
        } else {
            match std::fs::symlink_metadata(path.join(name)) {
                Ok(metadata) if metadata.is_file() && metadata.len() > MAX_DIFF_FILE_BYTES => {
                    return Err(PreviewLimit::FileSize.into());
                }
                Err(error) if error.kind() != std::io::ErrorKind::NotFound => {
                    return Err(error.into());
                }
                _ => {}
            }
        }
        check_blob_diff_size(path, ":0", name)?;
        if file.conflicted() {
            for stage in [":1", ":2", ":3"] {
                check_blob_diff_size(path, stage, name)?;
            }
        }
    }
    Ok(())
}

fn limited_patch(path: &Path, args: &[&str], no_index: bool) -> Result<String> {
    let bytes = patch_bytes(path, args, no_index)?;
    if no_index
        && bytes
            .split(|&b| b == b'\n')
            .any(|line| line.starts_with(b"Binary files "))
    {
        return Ok(tr!("Untracked binary file", "バイナリファイル（未追跡）").into());
    }
    Ok(String::from_utf8_lossy(&bytes).into())
}

fn patch_bytes(path: &Path, args: &[&str], no_index: bool) -> Result<Vec<u8>> {
    let data = limited_output(path, args, None, MAX_PREVIEW_BYTES, no_index, || {
        PreviewLimit::PatchBytes.into()
    })?;
    if data.split_inclusive(|&b| b == b'\n').count() > MAX_PREVIEW_ROWS {
        return Err(PreviewLimit::PatchRows.into());
    }
    Ok(data)
}

fn limited_output(
    path: &Path,
    args: &[&str],
    input: Option<&[u8]>,
    limit: usize,
    no_index: bool,
    size_error: impl FnOnce() -> anyhow::Error,
) -> Result<Vec<u8>> {
    // Keep stderr off the pipe so Git can finish even if it writes an error during the read.
    let mut stderr = tempfile::tempfile()?;
    let mut cmd = command(path, args);
    if input.is_some() {
        cmd.stdin(Stdio::piped());
    }
    let mut child = cmd
        .stdout(Stdio::piped())
        .stderr(stderr.try_clone()?)
        .spawn()
        .context(tr!("Could not start Git", "Gitを起動できませんでした"))?;
    if let Some(input) = input
        && let Err(error) = child.stdin.take().unwrap().write_all(input)
    {
        let _ = child.kill();
        let _ = child.wait();
        return Err(error.into());
    }
    let mut data = Vec::new();
    let read = child
        .stdout
        .take()
        .unwrap()
        .take(limit as u64 + 1)
        .read_to_end(&mut data);
    let too_large = data.len() > limit;
    if read.is_err() || too_large {
        let _ = child.kill();
    }
    let status = child.wait()?;
    read?;
    if too_large {
        return Err(size_error());
    }
    let no_index_changes =
        no_index && status.code() == Some(1) && (!data.is_empty() || stderr.metadata()?.len() == 0);
    if !(status.success() || no_index_changes) {
        stderr.rewind()?;
        let mut error = Vec::new();
        stderr.take(16 * 1024).read_to_end(&mut error)?;
        bail!("{}", String::from_utf8_lossy(&error).trim());
    }
    Ok(data)
}

/// Canonical, independently selectable hunks, unaffected by the preview mode.
pub fn hunk_patch(path: &Path, file: &FileChange, staged: bool) -> Result<HunkPatch> {
    // Hunk diffs disable rename detection and only need the selected path's status.
    let current = status_paths(path, &[&file.path])?
        .into_iter()
        .find(|f| f.path == file.path)
        .context(tr!(
            "Changed file not found. Please refresh.",
            "変更ファイルが見つかりません。更新してください"
        ))?;
    if current.conflicted() {
        return Ok(HunkPatch::default());
    }
    if staged && current.status == "??" {
        return Ok(HunkPatch::default());
    }
    check_working_diff_size(path, &current, staged)?;
    let unified = format!("--unified={HUNK_CONTEXT}");
    let mut args = vec![
        "diff",
        "--no-ext-diff",
        "--no-textconv",
        "--no-renames",
        "--no-color",
        "--src-prefix=a/",
        "--dst-prefix=b/",
        &unified,
    ];
    if current.status == "??" {
        args.extend(["--no-index", "--", "/dev/null", &file.path]);
    } else {
        if staged {
            args.push("--cached");
        }
        args.extend(["--", &file.path]);
    }
    let bytes = patch_bytes(path, &args, current.status == "??")?;
    // Invalid UTF-8 cannot be round-tripped safely as an apply patch.
    let Ok(patch) = String::from_utf8(bytes) else {
        return Ok(HunkPatch::default());
    };
    Ok(HunkPatch::parse(patch))
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum HunkAction {
    Stage,
    Unstage,
    Discard,
}

#[derive(Clone, Copy)]
enum HunkSelection<'a> {
    Hunk(usize),
    Line { index: usize, offset: usize },
    Lines(&'a [HunkLines]),
}

fn apply_hunk(
    path: &Path,
    file: &FileChange,
    action: HunkAction,
    expected: &str,
    selection: HunkSelection<'_>,
) -> Result<String> {
    let current = hunk_patch(path, file, action == HunkAction::Unstage)?;
    if current.patch != expected {
        bail!(tr!(
            "The diff changed. Refresh and select the hunk again.",
            "差分が変更されました。更新してハンクを選び直してください"
        ));
    }
    if action == HunkAction::Discard && !current.can_discard() {
        bail!(tr!(
            "Individual hunks cannot be discarded in this diff",
            "この差分はハンク単位で取り消せません"
        ));
    }
    let reverse = action == HunkAction::Unstage;
    let patch = match selection {
        HunkSelection::Line { index, offset } => current.selected_line(index, offset, reverse)?,
        HunkSelection::Lines(lines) => current.selected_lines(lines, reverse)?,
        HunkSelection::Hunk(index) => current.selected(index, action != HunkAction::Discard)?,
    };
    let mut args = vec!["apply", "--whitespace=nowarn"];
    if action == HunkAction::Discard {
        args.push("--no-ignore-whitespace");
    } else {
        args.push("--cached");
    }
    let partial = !matches!(selection, HunkSelection::Hunk(_));
    if partial {
        args.extend(["--unidiff-zero", "--no-ignore-whitespace"]);
    } else if action != HunkAction::Stage {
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
        .context(tr!(
            "Could not send the diff to Git",
            "Gitへ差分を送信できません"
        ))?
        .write_all(patch.as_bytes());
    let output = child.wait_with_output()?;
    if !output.status.success() {
        bail!("{}", String::from_utf8_lossy(&output.stderr).trim());
    }
    write_result?;
    Ok(match (action, partial) {
        (HunkAction::Stage, true) => tr!("Staged the selected lines", "行をステージしました"),
        (HunkAction::Unstage, true) => {
            tr!("Unstaged the selected lines", "行のステージを解除しました")
        }
        (HunkAction::Stage, false) => tr!("Staged the hunk", "ハンクをステージしました"),
        (HunkAction::Unstage, false) => tr!("Unstaged the hunk", "ハンクのステージを解除しました"),
        (HunkAction::Discard, _) => tr!(
            "Discarded changes in the hunk",
            "ハンクの変更を取り消しました"
        ),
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
    let before = if matches!(op, Operation::Commit { .. }) {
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
        bail!(tr!(
            "Cannot undo or redo because the branch, HEAD, or index changed",
            "ブランチ、HEAD、またはステージが変更されたためUndo／Redoできません"
        ));
    }
    ensure_no_git_operation(
        path,
        tr!(
            "Finish the Git operation in progress before undoing or redoing",
            "進行中のGit操作を完了してからUndo／Redoしてください"
        ),
    )?;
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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BranchDeletion {
    Local,
    ForceLocal,
    Remote,
}

#[derive(Clone, Debug)]
pub struct LocalBranchDeletion {
    pub name: String,
    pub expected_oid: String,
    pub unmerged: bool,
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
        mode: BranchDeletion,
        expected_oid: String,
    },
    DeleteLocalBranches(Vec<LocalBranchDeletion>),
    Worktree {
        target: Worktree,
        action: WorktreeAction,
    },
    CheckoutCommit(String),
    CherryPick(String),
    ContinueCherryPick,
    AbortCherryPick,
    Rebase {
        expected_branch: String,
        expected_head: String,
        onto: String,
        target_branch: Option<(String, bool)>,
    },
    ContinueRebase,
    AbortRebase,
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
    ApplyHunkLine {
        file: FileChange,
        staged: bool,
        expected: String,
        index: usize,
        offset: usize,
    },
    ApplyHunkLines {
        file: FileChange,
        staged: bool,
        expected: String,
        lines: Vec<HunkLines>,
    },
    DiscardHunk {
        file: FileChange,
        expected: String,
        index: usize,
    },
    Commit {
        message: String,
        expected: Arc<[u8]>,
    },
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
                | Self::ApplyHunkLine { .. }
                | Self::ApplyHunkLines { .. }
        )
    }
}
pub fn operate(path: &Path, op: &Operation) -> Result<String> {
    match op {
        Operation::Fetch => text(path, &["fetch", "--all"]),
        Operation::Pull => text(path, &["pull", "--ff-only"]),
        Operation::Push => text(path, &["push"]),
        Operation::Checkout(name) => text(path, &["switch", "--", name]),
        Operation::CheckoutRemote(name) => checkout_remote(path, name, false),
        Operation::UpdateLocalFromRemote(name) => checkout_remote(path, name, true),
        Operation::DeleteBranch {
            name,
            mode,
            expected_oid,
        } => delete_branch(path, name, *mode, expected_oid),
        Operation::DeleteLocalBranches(branches) => delete_local_branches(path, branches),
        Operation::Worktree { target, action } => operate_worktree(path, target, action),
        Operation::CheckoutCommit(oid) => {
            let oid = resolve_commit(path, oid)?;
            text(path, &["switch", "--detach", "--", &oid])
        }
        Operation::CherryPick(oid) => {
            let oid = resolve_commit(path, oid)?;
            if resolve_commit(path, "HEAD").is_ok_and(|head| head == oid) {
                bail!(tr!(
                    "Cannot cherry-pick HEAD onto itself",
                    "現在のHEAD自身はチェリーピックできません"
                ));
            }
            let parents = text(path, &["show", "-s", "--format=%P", &oid])?;
            if parents.split_whitespace().count() > 1 {
                bail!(tr!(
                    "Cherry-picking a merge commit requires choosing a parent. Select a non-merge commit.",
                    "マージコミットのチェリーピックには親の指定が必要です。通常のコミットを選んでください"
                ));
            }
            cherry_pick(path, &["cherry-pick", "--no-edit", &oid])
        }
        Operation::ContinueCherryPick => {
            if !cherry_pick_in_progress(path) {
                bail!(tr!(
                    "No cherry-pick in progress",
                    "進行中のチェリーピックがありません"
                ));
            }
            cherry_pick(path, &["cherry-pick", "--continue"])
        }
        Operation::AbortCherryPick => {
            if !cherry_pick_in_progress(path) {
                bail!(tr!(
                    "No cherry-pick in progress",
                    "進行中のチェリーピックがありません"
                ));
            }
            text(path, &["cherry-pick", "--abort"])
        }
        Operation::Rebase {
            expected_branch,
            expected_head,
            onto,
            target_branch,
        } => start_rebase(
            path,
            expected_branch,
            expected_head,
            onto,
            target_branch.as_ref(),
        ),
        Operation::ContinueRebase | Operation::AbortRebase => {
            if !is_rebasing(&git_dir(path)?)? {
                bail!(tr!("No rebase in progress", "進行中のリベースがありません"));
            }
            if matches!(op, Operation::AbortRebase) {
                text(path, &["rebase", "--abort"])
            } else {
                rebase(path, &["rebase", "--continue"])
            }
        }
        Operation::Stage(file) => stage_file(path, file, false),
        Operation::Unstage(file) => stage_file(path, file, true),
        Operation::StageAll => text(path, &["add", "--all"]),
        Operation::UnstageAll => {
            let root = git_path(path, &["rev-parse", "--show-toplevel"])?;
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
        } => apply_hunk(
            path,
            file,
            if *staged {
                HunkAction::Unstage
            } else {
                HunkAction::Stage
            },
            expected,
            HunkSelection::Hunk(*index),
        ),
        Operation::ApplyHunkLine {
            file,
            staged,
            expected,
            index,
            offset,
        } => apply_hunk(
            path,
            file,
            if *staged {
                HunkAction::Unstage
            } else {
                HunkAction::Stage
            },
            expected,
            HunkSelection::Line {
                index: *index,
                offset: *offset,
            },
        ),
        Operation::ApplyHunkLines {
            file,
            staged,
            expected,
            lines,
        } => apply_hunk(
            path,
            file,
            if *staged {
                HunkAction::Unstage
            } else {
                HunkAction::Stage
            },
            expected,
            HunkSelection::Lines(lines),
        ),
        Operation::DiscardHunk {
            file,
            expected,
            index,
        } => apply_hunk(
            path,
            file,
            HunkAction::Discard,
            expected,
            HunkSelection::Hunk(*index),
        ),
        Operation::Commit { message, expected } => {
            if message.trim().is_empty() {
                bail!(tr!(
                    "Enter a commit message",
                    "コミットメッセージを入力してください"
                ));
            }
            check_staged_snapshot(path, expected)?;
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
                tr!("Work stashed by Nekora", "Nekoraで作業を一時保存"),
            ],
        ),
        Operation::ApplyStash(oid) => text(path, &["stash", "apply", oid]),
        Operation::PopStash => text(path, &["stash", "pop", "--index", "stash@{0}"]),
        Operation::Undo(edit) => restore_commit(path, edit, false),
        Operation::Redo(edit) => restore_commit(path, edit, true),
    }
}

fn stage_file(path: &Path, file: &str, unstage: bool) -> Result<String> {
    let root = git_path(path, &["rev-parse", "--show-toplevel"])?;
    let current = status(&root)?
        .into_iter()
        .find(|f| f.path == file && if unstage { f.staged } else { f.unstaged })
        .context(tr!(
            "Changed file not found. Please refresh.",
            "変更ファイルが見つかりません。更新してください"
        ))?;
    let change = current.status.as_bytes()[usize::from(!unstage)];
    let mut names = vec![file.trim_end_matches('/')];
    // A copy changes only its destination. Only a rename on the selected side
    // of the index changes both names.
    if change == b'R' {
        names.push(
            current
                .old_path
                .as_deref()
                .context("Missing rename source")?,
        );
    }
    if unstage {
        return restore_index_entries(&root, &names);
    }
    // update-index takes exact entries. Without --replace it also refuses
    // to evict other entries when files and directories change places.
    let mut args = vec!["update-index", "--add", "--remove"];
    if change == b'D' {
        args.push("--force-remove");
    }
    args.push("--");
    args.extend(names);
    text(&root, &args)
}

fn restore_index_entries(root: &Path, names: &[&str]) -> Result<String> {
    // Resolve HEAD once so both halves of a rename use the same tree.
    let head = if has_head(root) {
        Some(resolve_commit(root, "HEAD")?)
    } else {
        None
    };
    let mut remove = Vec::new();
    let mut restore = Vec::new();
    for &name in names {
        if let Some(head) = &head {
            let raw = run(root, &["ls-tree", "-z", "--full-tree", head, "--", name])?;
            if !raw.is_empty() {
                let (header, path) = file_name(&raw)?
                    .split_once('\t')
                    .context("Invalid Git tree entry")?;
                anyhow::ensure!(
                    path.strip_suffix('\0') == Some(name),
                    "Unexpected Git tree entry"
                );
                let fields: Vec<_> = header.split(' ').collect();
                let [mode, kind, oid] = fields.as_slice() else {
                    bail!("Invalid Git tree entry");
                };
                if *kind != "tree" {
                    restore.push(format!("{mode},{oid},{name}"));
                    continue;
                }
            }
        }
        remove.push(format!("./{name}"));
    }
    // Apply the entire selection under one index lock. Removing entries
    // first permits a rename between an ancestor and its descendant.
    let mut args = vec!["update-index", "--add", "--force-remove"];
    args.extend(remove.iter().map(String::as_str));
    for entry in &restore {
        args.extend(["--cacheinfo", entry]);
    }
    text(root, &args)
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

/// A remote name can itself contain slashes. Resolve the longest configured prefix.
fn remote_branch_parts<'a>(path: &Path, name: &'a str) -> Result<(&'a str, &'a str)> {
    let remotes = text(path, &["remote"])?;
    name.match_indices('/')
        .rev()
        .map(|(separator, _)| (&name[..separator], &name[separator + 1..]))
        .find(|(prefix, _)| remotes.lines().any(|remote| remote == *prefix))
        .context(tr!(
            "The matching remote was not found",
            "対応するリモートが見つかりません"
        ))
}

fn checkout_remote(path: &Path, name: &str, update: bool) -> Result<String> {
    if update {
        ensure_no_git_operation(
            path,
            tr!(
                "Finish the Git operation in progress before updating the branch",
                "進行中のGit操作を完了してからブランチを更新してください"
            ),
        )?;
    }
    let (remote, branch) = remote_branch_parts(path, name)?;
    let remote_ref = format!("refs/remotes/{name}");
    text(path, &["check-ref-format", &format!("refs/heads/{branch}")])?;
    if command(path, &["symbolic-ref", "-q", &remote_ref])
        .output()?
        .status
        .success()
    {
        bail!(tr!(
            "Select a branch other than the remote HEAD",
            "リモートのHEADではなく、ブランチを選択してください"
        ));
    }
    let branches = String::from_utf8(run(
        path,
        &[
            "for-each-ref",
            "--format=%(refname)%09%(upstream)",
            "refs/heads",
        ],
    )?)?;
    let branches = branches.lines().filter_map(|line| line.split_once('\t'));
    let default_ref = format!("refs/heads/{branch}");
    let existing = if let Some(same_name) = branches.clone().find(|(name, _)| *name == default_ref)
    {
        Some(same_name)
    } else {
        let mut tracked = branches.filter(|(_, upstream)| *upstream == remote_ref);
        let candidate = tracked.next();
        if tracked.next().is_some() {
            bail!(tr!(
                "Multiple local branches track this remote branch. Check your tracking configuration.",
                "このリモートを追跡するローカルブランチが複数あります。追跡設定を確認してください"
            ));
        }
        candidate
    };
    let local_ref = existing.map_or(default_ref.as_str(), |(name, _)| name);
    if let Some((_, upstream)) = existing
        && !upstream.is_empty()
        && upstream != remote_ref
    {
        bail!(tr!(
            "A local branch with the same name tracks a different remote. Check its upstream.",
            "同名のローカルブランチは別のリモートを追跡しています。追跡先を確認してください"
        ));
    }
    if update {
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
    }
    let target = resolve_commit(path, &remote_ref)?;
    let local_name = local_ref
        .strip_prefix("refs/heads/")
        .context(tr!("Invalid local branch", "不正なローカルブランチです"))?;
    if existing.is_none() {
        text(
            path,
            &["switch", "-c", local_name, "--track", "--", &remote_ref],
        )?;
    } else {
        let mut restore = None;
        if update {
            let local = resolve_commit(path, local_ref)?;
            let fast_forward = is_ancestor(path, &local, &target)?;
            if !fast_forward && !is_ancestor(path, &target, &local)? {
                bail!(tr!(
                    "The local and remote branches have diverged. Merge or rebase them before updating.",
                    "ローカルとリモートの履歴が分岐しています。上書きせず更新を中止しました。マージまたはrebaseで統合してください"
                ));
            }
            // Switching to the old local tip may succeed even when the fetched
            // tip would overwrite local work. Check the final tree before switching.
            let previous = text(path, &["branch", "--show-current"])?;
            if previous != local_name
                && let Ok(head) = resolve_commit(path, "HEAD")
            {
                if fast_forward && local != target {
                    // read-tree trusts the index stat cache. Refresh timestamps without
                    // staging content so a touch alone cannot block a safe switch.
                    run(path, &["update-index", "-q", "--refresh"])?;
                    run(
                        path,
                        &["read-tree", "--dry-run", "-m", "-u", &head, &target],
                    )?;
                }
                restore = Some((previous, head, local));
            }
        }
        text(path, &["switch", "--", local_name])?;
        // Git protects staged/working changes and branches checked out in other worktrees.
        if update && let Err(error) = text(path, &["merge", "--ff-only", "--no-edit", &target]) {
            // A late failure (for example, a merge option error) can still occur.
            // Never force a checkout or undo a concurrent change to the destination.
            if let Some((previous, head, local)) = restore
                && text(path, &["symbolic-ref", "-q", "HEAD"]).as_deref().ok() == Some(local_ref)
                && resolve_commit(path, "HEAD").as_deref().ok() == Some(local.as_str())
            {
                let restored = if previous.is_empty() {
                    run(path, &["switch", "--detach", "--", &head])
                } else {
                    run(path, &["switch", "--no-guess", "--", &previous])
                };
                if let Err(restore_error) = restored {
                    bail!(tr_format!(
                        "{error}\nCould not restore the previous checkout: {restore_error}",
                        "{error}\n元のチェックアウトに戻せませんでした: {restore_error}"
                    ));
                }
            }
            return Err(error);
        }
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
    if update {
        Ok(tr_format!(
            "Updated {local_name} from {name}",
            "{local_name} を {name} から更新しました"
        ))
    } else {
        Ok(tr_format!(
            "Switched to {local_name}",
            "{local_name} に切り替えました"
        ))
    }
}

fn is_ancestor(path: &Path, ancestor: &str, descendant: &str) -> Result<bool> {
    let output = command(path, &["merge-base", "--is-ancestor", ancestor, descendant]).output()?;
    match output.status.code() {
        Some(0) => Ok(true),
        Some(1) => Ok(false),
        _ => bail!("{}", String::from_utf8_lossy(&output.stderr).trim()),
    }
}

pub fn local_branch_deletion_mode(path: &Path, name: &str, oid: &str) -> Result<BranchDeletion> {
    // Like git branch -d, compare with the upstream when it resolves, otherwise with HEAD.
    let base = match resolve_commit(path, &format!("{name}@{{upstream}}")) {
        Ok(upstream) => upstream,
        Err(_) => {
            let head = command(path, &["rev-parse", "--verify", "--quiet", "HEAD"]).output()?;
            if head.status.code() == Some(1) {
                // An unborn HEAD contains no commits.
                return Ok(BranchDeletion::ForceLocal);
            }
            String::from_utf8(checked_stdout(head)?)?
        }
    };
    if is_ancestor(path, oid, base.trim_end())? {
        Ok(BranchDeletion::Local)
    } else {
        Ok(BranchDeletion::ForceLocal)
    }
}

fn validate_local_branch_deletions<'a>(
    path: &Path,
    branches: impl Iterator<Item = &'a LocalBranchDeletion>,
) -> Result<()> {
    ensure_no_git_operation(
        path,
        tr!(
            "Finish the Git operation in progress before deleting branches.",
            "進行中のGit操作を完了してからブランチを削除してください。"
        ),
    )?;
    let refs = text(
        path,
        &[
            "for-each-ref",
            "--format=%(refname:strip=2)%09%(objectname)",
            "refs/heads",
        ],
    )?;
    let tips: HashMap<_, _> = refs
        .lines()
        .filter_map(|line| line.split_once('\t'))
        .collect();
    let trees = worktrees(path)?;
    for branch in branches {
        let name = &branch.name;
        if tips.get(name.as_str()).copied() != Some(branch.expected_oid.as_str())
            || trees.iter().any(|tree| tree.branch == *name)
        {
            bail!(tr_format!(
                "{name} changed or is checked out. Refresh and try again.",
                "{name} は変更されたか使用中です。更新してから削除し直してください。"
            ));
        }
    }
    Ok(())
}

fn delete_local_branches(path: &Path, branches: &[LocalBranchDeletion]) -> Result<String> {
    // Check the entire confirmed set before deleting anything. Never expand the
    // folder again here, since new branches may have appeared since confirmation.
    validate_local_branch_deletions(path, branches.iter())?;

    // Keep Git's own worktree protections and branch configuration cleanup.
    // Only branches explicitly marked unmerged in the dialog may use -D.
    let mut deleted = 0;
    for (unmerged, flag) in [(false, "-d"), (true, "-D")] {
        let group = branches.iter().filter(|b| b.unmerged == unmerged);
        let names: Vec<_> = group.clone().map(|b| b.name.as_str()).collect();
        if names.is_empty() {
            continue;
        }
        if deleted > 0 {
            // The previous Git command (including its hooks) may have changed refs.
            validate_local_branch_deletions(path, group)?;
        }
        let mut args = vec!["branch", flag, "--"];
        args.extend_from_slice(&names);
        if let Err(error) = run(path, &args) {
            bail!(tr_format!(
                "Some branches may already have been deleted. Check the branch list.\n{error}",
                "一部のブランチは削除済みの可能性があります。一覧を確認してください。\n{error}"
            ));
        }
        deleted += names.len();
    }
    Ok(tr_format!(
        "Local branches deleted: {deleted}",
        "ローカルブランチを{deleted}件削除しました"
    ))
}

fn delete_branch(
    path: &Path,
    name: &str,
    mode: BranchDeletion,
    expected_oid: &str,
) -> Result<String> {
    let remote = mode == BranchDeletion::Remote;
    let reference = format!("refs/{}/{name}", if remote { "remotes" } else { "heads" });
    text(path, &["check-ref-format", &reference])?;
    if resolve_commit(path, &reference)? != expected_oid {
        bail!(tr!(
            "The branch moved. Refresh before trying to delete it again.",
            "ブランチの位置が変わりました。更新してから削除し直してください"
        ));
    }
    if remote {
        if command(path, &["symbolic-ref", "-q", &reference])
            .output()?
            .status
            .success()
        {
            bail!(tr!(
                "The remote HEAD cannot be deleted",
                "リモートのHEADは削除できません"
            ));
        }
        let (remote_name, branch) = remote_branch_parts(path, name)?;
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
        Ok(tr_format!(
            "Deleted remote branch {name}",
            "リモートブランチ {name} を削除しました"
        ))
    } else {
        let worktrees = text(path, &["worktree", "list", "--porcelain"])?;
        if worktrees
            .lines()
            .any(|line| line == format!("branch {reference}"))
        {
            bail!(tr!(
                "The branch is checked out in a worktree. Switch that worktree to a different branch before deleting it.",
                "使用中のブランチは削除できません。別のブランチへ切り替えてください（他のワークツリーも含みます）"
            ));
        }
        let flag = if mode == BranchDeletion::ForceLocal {
            "-D"
        } else {
            "-d"
        };
        text(path, &["branch", flag, "--", name])?;
        Ok(tr_format!(
            "Deleted local branch {name}",
            "ローカルブランチ {name} を削除しました"
        ))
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
        .context(tr!(
            "Worktree not found. Please refresh.",
            "ワークツリーが見つかりません。更新してください"
        ))?;
    if actual.head != target.head
        || actual.branch != target.branch
        || actual.locked != target.locked
    {
        bail!(tr!(
            "The worktree state changed. Refresh and try again.",
            "ワークツリーの状態が変わりました。更新してから操作し直してください"
        ));
    }
    let name = actual.path.to_str().context(tr!(
        "Could not read the worktree path",
        "ワークツリーのパスを読み取れません"
    ))?;
    match action {
        WorktreeAction::Detach => {
            if actual.prunable || !actual.path.is_dir() {
                bail!(tr!(
                    "The worktree folder is missing",
                    "ワークツリーのフォルダがありません"
                ));
            }
            if actual.branch == "detached HEAD" || actual.branch.is_empty() {
                bail!(tr!(
                    "The branch is already released",
                    "ブランチはすでに解放されています"
                ));
            }
            ensure_no_git_operation(
                &actual.path,
                tr!(
                    "Finish the Git operation in progress before releasing the branch",
                    "進行中のGit操作を完了してからブランチを解放してください"
                ),
            )?;
            // With no revision, Git detaches the current HEAD without changing files.
            text(&actual.path, &["switch", "--detach"])?;
            Ok(tr_format!(
                "Released {}. The worktree is still at the same commit.",
                "{} を解放しました。ワークツリーは同じコミットのままです",
                actual.branch
            ))
        }
        WorktreeAction::Lock => {
            if actual.main {
                bail!(tr!(
                    "The main worktree cannot be locked",
                    "メインのワークツリーはロックできません"
                ));
            }
            if actual.locked {
                bail!(tr!(
                    "The worktree is already locked",
                    "ワークツリーはすでにロックされています"
                ));
            }
            if actual.prunable || !actual.path.is_dir() {
                bail!(tr!(
                    "The worktree folder is missing",
                    "ワークツリーのフォルダがありません"
                ));
            }
            text(
                path,
                &[
                    "worktree",
                    "lock",
                    "--reason",
                    tr!("Locked by Nekora", "Nekoraでロック"),
                    "--",
                    name,
                ],
            )?;
            Ok(tr!("Locked the worktree", "ワークツリーをロックしました").into())
        }
        WorktreeAction::Unlock => {
            if !actual.locked {
                bail!(tr!(
                    "The worktree is not locked",
                    "ワークツリーはロックされていません"
                ));
            }
            text(path, &["worktree", "unlock", "--", name])?;
            Ok(tr!(
                "Unlocked the worktree",
                "ワークツリーのロックを解除しました"
            )
            .into())
        }
        WorktreeAction::Remove => {
            if actual.main {
                bail!(tr!(
                    "The main worktree cannot be removed",
                    "メインのワークツリーは削除できません"
                ));
            }
            if same_path(path, &actual.path) {
                bail!(tr!(
                    "To remove this worktree, close its tab and remove it from another worktree",
                    "現在開いているワークツリーは削除できません。別のワークツリーから操作してください"
                ));
            }
            if actual.locked {
                bail!(tr!(
                    "Unlock the worktree before removing it",
                    "ロックを解除してから削除してください"
                ));
            }
            // Git refuses modified/untracked files and submodules; never force removal.
            text(path, &["worktree", "remove", "--", name])
                .map_err(|error| anyhow::anyhow!(tr_format!("Could not remove the worktree. Check for changes and untracked files.\n{error}", "ワークツリーを削除できませんでした。変更・未追跡ファイルなどを確認してください。\n{error}")))?;
            Ok(tr_format!(
                "Removed worktree {name}. The branch was kept.",
                "ワークツリーを削除しました（ブランチは残ります）: {name}"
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
        bail!(tr!(
            "Enter a subject for the commit message",
            "コミットメッセージの件名を入力してください"
        ));
    }
    let branch = current_branch(path);
    if text(path, &["rev-parse", "HEAD"])? != expected_head || branch != expected_branch {
        bail!(tr!(
            "HEAD or the branch changed. Refresh and edit the message again.",
            "HEADまたはブランチが変わりました。更新してから編集し直してください"
        ));
    }
    ensure_no_git_operation(
        path,
        tr!(
            "Finish the Git operation in progress before editing the message",
            "進行中のGit操作を完了してからメッセージを編集してください"
        ),
    )?;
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
        .context(tr!(
            "Could not pass the commit message to Git",
            "コミットメッセージを渡せませんでした"
        ))?
        .write_all(message.as_bytes())?;
    let output = child.wait_with_output()?;
    if !output.status.success() {
        bail!("{}", String::from_utf8_lossy(&output.stderr).trim());
    }
    Ok(String::from_utf8_lossy(&output.stdout).trim_end().into())
}

fn start_rebase(
    path: &Path,
    expected_branch: &str,
    expected_head: &str,
    onto: &str,
    target_branch: Option<&(String, bool)>,
) -> Result<String> {
    ensure_no_git_operation(
        path,
        tr!(
            "Finish the Git operation in progress before rebasing",
            "進行中のGit操作を完了してからリベースしてください"
        ),
    )?;
    if text(path, &["symbolic-ref", "-q", "HEAD"]).ok()
        != Some(format!("refs/heads/{expected_branch}"))
        || resolve_commit(path, "HEAD")? != expected_head
    {
        bail!(tr!(
            "The current branch or HEAD changed. Refresh before rebasing.",
            "現在のブランチまたはHEADが変わりました。更新してからリベースしてください"
        ));
    }
    let target = resolve_commit(path, onto)?;
    if let Some((name, remote)) = target_branch {
        let namespace = if *remote { "remotes" } else { "heads" };
        if resolve_commit(path, &format!("refs/{namespace}/{name}"))? != target {
            bail!(tr!(
                "The rebase target changed. Refresh and try again.",
                "リベース先が変わりました。更新してからやり直してください"
            ));
        }
    }
    // Only rewrite the confirmed branch, even with rebase.updateRefs enabled.
    rebase(
        path,
        &[
            "-c",
            "rebase.updateRefs=false",
            "rebase",
            "--no-autostash",
            &target,
        ],
    )
}

fn is_rebasing(dir: &Path) -> Result<bool> {
    // git am also uses rebase-apply, but does not set the rebasing marker.
    Ok(dir.join("rebase-merge").try_exists()? || dir.join("rebase-apply/rebasing").try_exists()?)
}

fn rebase(path: &Path, args: &[&str]) -> Result<String> {
    let output = command(path, args).env("GIT_EDITOR", "true").output()?;
    if !output.status.success() && is_rebasing(&git_dir(path)?)? {
        let hint = tr!(
            "Resolve conflicts and stage the files, then choose Continue Rebase. Abort Rebase restores the previous state.",
            "競合を解消してステージ後、「リベースを続行」を選んでください。「リベースを中断」で開始前に戻せます。"
        );
        bail!(
            "{hint}\n{}{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
    }
    Ok(String::from_utf8_lossy(&checked_stdout(output)?)
        .trim_end()
        .into())
}

fn cherry_pick_in_progress(path: &Path) -> bool {
    git_dir(path).is_ok_and(|dir| dir.join("CHERRY_PICK_HEAD").exists())
}

fn cherry_pick(path: &Path, args: &[&str]) -> Result<String> {
    let output = command(path, args).env("GIT_EDITOR", "true").output()?;
    if !output.status.success() {
        let hint = if cherry_pick_in_progress(path) {
            tr!(
                "\nResolve and stage the conflicting files, then choose Continue Cherry-pick. Choose Abort Cherry-pick to return to the previous state.",
                "\n競合ファイルを修正してステージ後、操作メニューから「チェリーピックを続行」を選んでください。「チェリーピックを中断」で開始前に戻せます。"
            )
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
            if line.starts_with("diff --git ") || line.starts_with("diff --cc ") {
                in_hunk = false;
                return None;
            }
            if !in_hunk
                && (line.starts_with("index ")
                    || line.starts_with("--- ")
                    || line.starts_with("+++ "))
            {
                return None;
            }
            if line.starts_with("@@ ") {
                in_hunk = true;
                let mut fields = line.split_whitespace().skip(1);
                let start_line = |range: Option<&str>, prefix| {
                    range
                        .and_then(|s| s.strip_prefix(prefix)?.split(',').next()?.parse().ok())
                        .unwrap_or(0)
                };
                old = start_line(fields.next(), '-');
                new = start_line(fields.next(), '+');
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
mod tests;
