# Nekora

Rust + [GPUI](https://gpui.rs/) で実装した、macOS向けGit GUIの初期版です。
[Figmaの確定デザイン](https://www.figma.com/design/mu9wUnL7haJ91AvaarQutQ/Nekora?node-id=4-13)をもとに、ネイティブのウィンドウと描画で構成しています。

## 起動

必要なもの: macOS 13以降、Rust（edition 2024対応）、Git、XcodeとMetal Toolchain。

```sh
# Metalコンパイラがない場合だけ実行
xcodebuild -downloadComponent MetalToolchain

# ホーム、または前回開いていたリポジトリで起動
cargo run --locked

# リポジトリを指定して起動（複数指定可能）
cargo run --locked -- /path/to/repository /path/to/another
```

ホームの「リポジトリを開く」、タブ横の「＋」、または `⌘O` でフォルダを選択します。タブと最近開いたリポジトリは `~/Library/Application Support/Nekora/session.json` に保存します。`--no-session` で設定の読み書きを無効にできます。

## 実装済み

- ホーム、最近のリポジトリ、ブラウザ形式のタブ、サイドバーの開閉
- ローカル／リモートブランチ、タグ、Stash、Worktreeの一覧
- 実コミットの親子関係を描くカラーグラフ、コミット検索、コンパクトな詳細パネル
- ファイル選択、追加／削除の差分、行番号、大きな一覧の仮想スクロール
- 作業ツリーの確認、ファイル単位のステージ／解除、コミット作成
- ブランチ切り替え（上部のブランチ名）、Fetch、Pull（fast-forwardのみ）、Push
- Stashへの保存と適用、既存Worktreeを別タブで開く
- 日本語IME、コピー／貼り付け、ネイティブのフォルダ選択

サイドバーのローカル／リモートブランチやタグをクリックすると、対象コミットを選択し、グラフの中央付近へスクロールします。検索中の場合は検索を解除します。チェックアウトは上部のブランチ選択から行います。左下の作業ツリー表示をクリックすると、変更ファイルとコミット作成画面に切り替わります。Stashの適用後も元のStashは残ります。

Gitコマンドはバックグラウンドで実行します。認証やリモートの設定には既存のGit／SSH設定を使います。GUI内の認証設定、クローン／リポジトリ作成、ブランチ作成・削除、Worktree作成・削除、コンフリクト解消、rebaseなどは未実装です。認証が必要な場合は、事前にターミナルでGitの認証を設定してください。

履歴は初期表示で最新500件を表示します。範囲外のブランチやタグへ移動すると、対象周辺の最大500件を読み込みます。`⌘R` で最新の履歴へ戻ります。マージコミットは第1親との差分を表示します。2 MBを超える差分はプレビューを省略します。外部で変更した内容も `⌘R` で再読み込みしてください。

## キーボード

| 操作 | キー |
| --- | --- |
| リポジトリを開く | `⌘O` |
| ホーム | `⌘1` |
| コミット検索 | `⌘F` |
| サイドバー切り替え | `⌘B` |
| 更新 | `⌘R` |
| タブを閉じる | `⌘W` |
| コントロールを移動 | `Tab` / `Shift+Tab` |
| フォーカス中のボタンを実行 | `Enter` / `Space` |
| メニューと通知を閉じる | `Esc` |

## テスト・デモ

```sh
cargo test --locked
cargo fmt --check
cargo clippy --locked --all-targets -- -D warnings

# 一時ディレクトリに、実際の分岐・マージ・Stash・Worktreeを作成
python3 scripts/create-demo.py
# 表示されたパスを指定
cargo run --locked -- --no-session /path/printed/by/the/script
```

自動テストは一時リポジトリだけを操作し、ルートコミット、日本語と特殊文字のファイル名、ステージと解除、rename、分岐・マージ、Stash、Worktree、ローカルbareリモートへの通信、差分行番号を検証します。

## Macアプリとしてまとめる

```sh
sh scripts/bundle.sh            # release
sh scripts/bundle.sh debug      # 開発用
open dist/Nekora.app
```

生成する `.app` はローカル開発用のアドホック署名です。配布にはDeveloper ID署名と公証が必要です。

## 構成

- `src/ui.rs`: 画面、状態遷移、非同期Git処理の連携
- `src/git.rs`: Git CLI、履歴・差分のパーサー、操作とテスト
- `src/graph.rs`: 親子関係からのグラフ配置
- `src/input.rs`: IME対応テキスト入力
- `src/state.rs`: 最近のリポジトリとタブの永続化
- `assets/icons`: Figmaから取得したLucide SVG

ライセンスと出典: [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md)
