#!/usr/bin/env python3
"""Create an isolated, real Git repository for UI exploration; never edits an existing repo."""
import os
from pathlib import Path
import subprocess
import tempfile

root = Path(tempfile.mkdtemp(prefix="nekora-demo-"))
repo = root / "nekora"
repo.mkdir()
env = {**os.environ, "GIT_CONFIG_GLOBAL": "/dev/null", "GIT_CONFIG_NOSYSTEM": "1"}
clock = 1794578400

def git(*args):
    return subprocess.check_output(["git", "-C", str(repo), *args], env=env, stderr=subprocess.DEVNULL).decode().strip()

def commit(file, content, subject, author="Noah"):
    global clock
    clock += 600
    env.update(GIT_AUTHOR_DATE=f"{clock} +0900", GIT_COMMITTER_DATE=f"{clock} +0900",
               GIT_AUTHOR_NAME=author, GIT_AUTHOR_EMAIL=f"{author.lower().replace(' ', '.')}@example.com")
    path = repo / file
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(content)
    git("add", "--", file)
    git("commit", "-m", subject)

git("init", "-b", "main")
git("config", "user.name", "Noah")
git("config", "user.email", "noah@example.com")
git("config", "commit.gpgsign", "false")
commit("README.md", "# Nekora\n\nA calmer place for your code.\n", "chore: プロジェクトを初期化")
commit("Cargo.toml", '[package]\nname = "nekora"\nversion = "0.1.0"\nedition = "2024"\n', "build: Rustワークスペースを構成", "Yuki Tanaka")
commit("src/main.rs", 'fn main() {\n    println!("Nekora");\n}\n', "feat: アプリのエントリーポイントを追加")
commit("src/theme.rs", "pub const BACKGROUND: u32 = 0x1d1f21;\npub const ACCENT: u32 = 0xa5e9cd;\n", "style: ダークテーマとアクセントカラーを定義", "Yuki Tanaka")
git("tag", "v0.1.0")
git("branch", "feat/stash")
git("branch", "feat/worktree")
git("branch", "fix/diff-scroll")
git("switch", "feat/stash")
commit("src/stash.rs", "pub struct Stash {\n    pub name: String,\n    pub message: String,\n}\n", "feat: Stashの一覧と作業の一時保存", "Yuki Tanaka")
git("switch", "feat/worktree")
commit("src/worktree.rs", "pub struct Worktree {\n    pub path: String,\n    pub branch: String,\n}\n", "feat: Worktreeから別の作業へ切り替え", "Ren Sato")
git("switch", "fix/diff-scroll")
commit("src/diff.rs", "pub const LINE_HEIGHT: f32 = 22.0;\npub const VIRTUALIZED: bool = true;\n", "fix: 大きな差分のスクロールを滑らかに", "Mika")
git("switch", "main")
commit("src/graph.rs", "pub struct CommitNode {\n    pub id: String,\n    pub parents: Vec<String>,\n}\n", "feat: コミットグラフの分岐とマージを描画")
git("merge", "--no-ff", "fix/diff-scroll", "-m", "Merge branch 'fix/diff-scroll'")
git("branch", "feat/repository-tabs")
git("switch", "feat/repository-tabs")
commit("src/tabs.rs", "pub struct RepositoryTab {\n    pub name: String,\n    pub active: bool,\n}\n", "feat: ブラウザのようなリポジトリタブを追加")
git("switch", "main")
commit("src/home.rs", "pub struct Home {\n    pub recent_repositories: Vec<String>,\n}\n", "feat: 最近のリポジトリをホームに表示", "Ren Sato")
git("merge", "--no-ff", "feat/repository-tabs", "-m", "Merge branch 'feat/repository-tabs'")
git("switch", "-c", "feat/compact-inspector")
commit("src/inspector.rs", "pub struct Inspector {\n    pub width: f32,\n}\n\nimpl Inspector {\n    pub fn new() -> Self {\n        Self { width: 420.0 }\n    }\n}\n", "feat: コミット詳細パネルを追加")
commit("src/inspector.rs", "pub struct Inspector {\n    pub width: f32,\n    pub compact_metadata: bool,\n}\n\nimpl Inspector {\n    pub fn new() -> Self {\n        Self {\n            width: 344.0,\n            compact_metadata: true,\n        }\n    }\n\n    pub fn content_width(&self) -> f32 {\n        self.width - 32.0\n    }\n}\n", "feat: コミット内容を広く読めるレイアウトに調整\n\n作成者とハッシュをコンパクトにまとめ、\nコミットメッセージと変更ファイルの表示領域を拡大。\n\n・メタ情報を2行に集約\n・差分を行単位で表示\n・ファイル選択に合わせて差分を更新")
(repo / "README.md").write_text("# Nekora\n\nRust + GPUIでつくる、MacのためのGit GUI。\n")
git("stash", "push", "-m", "ホーム画面の文言を調整")
git("worktree", "add", str(root / "nekora-worktree"), "feat/worktree")
(repo / "src/theme.rs").write_text("pub const BACKGROUND: u32 = 0x1d1f21;\npub const ACCENT: u32 = 0xa5e9cd;\npub const SURFACE: u32 = 0x242629;\n")
(repo / "notes.md").write_text("# 次の作業\n\n- ブランチの比較\n- キーボード操作\n")
print(repo)
