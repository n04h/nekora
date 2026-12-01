# macOSアプリの正式配布

この手順は、App Store以外で配布するNekoraのDeveloper ID署名・Apple公証・リリース作成を準備するものです。コードを置くだけでは実行されません。Push、タグ作成、Secrets登録、ワークフロー起動、Releaseの公開は、必要なタイミングで手動で行います。

## できること

- `Release macOS` ワークフローを **mainから手動実行**し、既存のリリースタグを指定します。
- タグと`Cargo.toml`のバージョン、チェックアウトしたコミット、`origin/main`への到達可能性、作業ツリーのクリーン状態を確認します。
- フォーマット、Clippy、Rustテスト、配布ツールのPythonテストを実行します。
- Apple Silicon向けアプリをビルドし、Developer ID Application証明書・Hardened Runtime・タイムスタンプ付きで署名します。
- アプリを公証し、公証チケットを`.app`に添付してからZIPを作り直します。
- アプリと`Applications`へのリンクを含むDMGを作り、DMG自体も署名・公証・チケット添付します。
- 署名・チケット・Gatekeeper・ZIPの展開結果・DMGを検証し、ZIP、DMG、SHA256SUMS、ソースのコミットID等を含むメタデータを出力します。
- 任意でGitHub Releaseの**下書き**を作成します。一般公開は自動で行いません。

通常の`CI`は従来どおり開発用のアドホック署名で、Appleの認証情報は使用しません。正式配布用のワークフローはPush、PR、タグのPushだけでは起動しません。

## 依存ライブラリのライセンスを更新する

各ビルドは `LICENSE`、`THIRD_PARTY_NOTICES.md` と `licenses/` を `.app` に同梱します。Rust依存ライブラリの一覧はmacOSのApple SiliconとIntel、およびSparkle有効構成を対象にしています。Sparkle有効構成には、Sparkle SDKに付属するライセンスも同梱します。

`Cargo.toml` や `Cargo.lock` を変更したら、次の手順で一覧を再生成し、ライセンス本文と著作権表示を確認して依存関係の変更と一緒にコミットします。

```sh
cargo install --locked cargo-about --version 0.9.3 --features cli
cargo fetch --locked
sh scripts/rust-licenses.sh
sh scripts/rust-licenses.sh --check
```

cargo-aboutがライセンスの原文を特定できない依存については、`licenses/Rust-supplemental-notices.txt` に対象バージョン、出典、上流の表記を記載します。再生成時に不足分が表示されます。

## 1. Developer ID Application証明書を用意する

必要なものは、有効なApple Developer ProgramメンバーシップとDeveloper ID Application証明書です。証明書の新規作成にはAccount Holderの権限が必要です。

1. Macの「キーチェーンアクセス」で、メニューの「証明書アシスタント」→「認証局に証明書を要求」を開き、CSRをディスクへ保存します。
2. [Apple DeveloperのCertificates](https://developer.apple.com/account/resources/certificates/list)で追加ボタンを押し、Developer ID Applicationを選びます。
3. CSRをアップロードし、証明書を発行・ダウンロードします。新規発行のDeveloper ID G2証明書を使用してください。
4. ダウンロードした`.cer`をダブルクリックし、CSRを作成したMacのキーチェーンへ追加します。
5. 「自分の証明書」で`Developer ID Application: 名前 (TEAMID)`を探し、展開して秘密鍵が付いていることを確認します。
6. 証明書と秘密鍵をまとめて書き出し、パスワード付きの`.p12`として保存します。例: `~/Downloads/Nekora-DeveloperID.p12`。書き出し時のパスワードを控えてください。

`.cer`だけでは署名できません。CSRを別のMacで作った場合は、そのMacで秘密鍵付きの`.p12`を書き出してください。

今回のZIP/DMG配布にはDeveloper ID Applicationを使います。Developer ID Installer証明書、App Store用証明書、provisioning profileはこの構成では使用しません。

確認用コマンド:

```sh
security find-identity -v -p codesigning
```

`Developer ID Application: ... (ABCDEFGHIJ)`のような有効な証明書が表示されることを確認します。括弧内の10文字がTeam IDです。Apple DeveloperのMembership detailsでも確認できます。

## 2. 公証用のアプリ用パスワードを作る

このワークフローは、Apple Accountのメールアドレス・Team ID・アプリ用パスワードで`notarytool`に認証します。

1. Developer ProgramのチームにアクセスできるApple Accountで[Apple Account管理](https://account.apple.com/)へサインインします。
2. 「サインインとセキュリティ」→「アプリ用パスワード」から、Nekoraの公証用にパスワードを生成します。2ファクタ認証が必要です。
3. 生成した値を`APPLE_APP_SPECIFIC_PASSWORD`用に保管します。

作成方法: [Appleのアプリ用パスワードの説明](https://support.apple.com/ja-jp/102654)。証明書のTeam IDと公証で指定するTeam IDを揃えてください。

## 3. Apple署名・公証用のGitHub Secretsを登録する

GitHubの`n04h/nekora`で、**Settings → Secrets and variables → Actions → New repository secret**を開き、以下を登録します。リポジトリの公開・非公開どちらでもRepository secretsを使用できます。

| Secret名 | 設定する値 |
| --- | --- |
| `MACOS_CERTIFICATE_BASE64` | 秘密鍵付き`.p12`をBase64に変換した全文 |
| `MACOS_CERTIFICATE_PASSWORD` | `.p12`の書き出し時に設定したパスワード |
| `APPLE_ID` | 公証に使用するApple Accountのメールアドレス |
| `APPLE_TEAM_ID` | 証明書と同じ10文字のTeam ID |
| `APPLE_APP_SPECIFIC_PASSWORD` | 手順2で生成した公証用アプリ用パスワード |

Base64をクリップボードへコピーする例:

```sh
base64 -i "$HOME/Downloads/Nekora-DeveloperID.p12" | pbcopy
```

GitHub CLIを使う場合は、クリップボードを使わず登録することもできます。残りのSecretは対話入力で設定できます。

```sh
base64 -i "$HOME/Downloads/Nekora-DeveloperID.p12" |
  gh secret set MACOS_CERTIFICATE_BASE64 --repo n04h/nekora

gh secret set MACOS_CERTIFICATE_PASSWORD --repo n04h/nekora
gh secret set APPLE_ID --repo n04h/nekora
gh secret set APPLE_TEAM_ID --repo n04h/nekora
gh secret set APPLE_APP_SPECIFIC_PASSWORD --repo n04h/nekora
```

署名用の一時キーチェーンのパスワードは実行ごとに生成するため、追加のSecretは不要です。署名IDも、一時キーチェーン内でTeam IDが一致する有効なDeveloper ID Application証明書から自動取得します。

`.p12`・秘密鍵・パスワードをソースコードやIssueに貼り付けないでください。Appleの証明書はGitコミット用のSSH署名鍵とは別のものです。

### Sparkleの更新署名鍵を設定する（初回のみ）

正式配布版はSparkle 2を同梱します。利用者は「Nekora → アップデートを確認…」から新版を取得し、設定で自動確認を切り替えられます。アプリが読む固定URLは `https://github.com/n04h/nekora/releases/latest/download/appcast.xml` です。各フィードは同じReleaseのバージョン付きZIPを指します。一般利用者がアクセスするにはリポジトリをPublicにして安定版Releaseを公開してください。

以下の `--account` はキーチェーン内の鍵を指定します。すでに `dev.n04h.nekora` で更新署名鍵を作成した場合は、以降のコマンドでもそのアカウント名を指定して既存の鍵を使います。

1. Macで次を実行します。スクリプトは公式SDKのバージョンとSHA-256を固定しています。鍵はこのMacのログインキーチェーンに保存されます。

   ```sh
   sh scripts/prepare-sparkle.sh
   dist/sparkle-sdk/bin/generate_keys --account jp.n04h.nekora
   ```

2. GitHubの **Settings → Secrets and variables → Actions → Variables** にRepository variable `SPARKLE_PUBLIC_ED_KEY` を登録します。値は次のコマンドが表示する公開鍵の1行です。

   ```sh
   dist/sparkle-sdk/bin/generate_keys --account jp.n04h.nekora -p
   ```

3. 同じ画面の **Secrets** にRepository secret `SPARKLE_PRIVATE_ED_KEY` を登録します。GitHub CLIが使える場合、次の手順で秘密鍵を画面やコマンド履歴に表示せずに登録できます。

   ```sh
   (
     set -eu
     umask 077
     keydir=$(mktemp -d)
     trap 'rm -f "$keydir/update-key"; rmdir "$keydir"' EXIT
     dist/sparkle-sdk/bin/generate_keys --account jp.n04h.nekora -x "$keydir/update-key"
     gh secret set SPARKLE_PRIVATE_ED_KEY --repo n04h/nekora < "$keydir/update-key"
   )
   ```

この鍵はDeveloper ID証明書の更新後も引き続き使います。暗号化したバックアップを保管してください。署名済みのフィードとZIPはアプリに埋め込んだ公開鍵で検証されます。[Sparkleの鍵管理と署名](https://sparkle-project.org/documentation/)

## 4. バージョンとタグを準備する

以下は設定完了後、リリースを進めるときの操作例です。

1. `Cargo.toml`の`package.version`を更新し、`Cargo.lock`も同期します。初回の`0.1.0`はそのまま使用できます。
2. 正式配布ワークフロー・配布スクリプトを含む変更をmainへコミットし、通常CIで確認します。
3. 対象コミットに、バージョンと一致する既存タグを用意します。例: `v0.1.0`。
4. mainとタグをGitHubへ反映します。

```sh
# 対象コミットがmainにあり、0.1.0のリリース内容が確定した後に実行
# 既に同名のタグがある場合は上書きせず、内容を確認してください。
git tag -a v0.1.0 -m 'Nekora 0.1.0'
git push origin main refs/tags/v0.1.0
```

`v0.1.0-beta.1`のようなプレリリースも使えます。その場合、Cargoのバージョンも`0.1.0-beta.1`にします。macOSの`CFBundleShortVersionString`には数値部分の`0.1.0`を設定します。`CFBundleVersion`にはワークフローの実行番号と試行番号（例: `12.1`）を使います。`packaging/Info.plist`のバージョンを手動で揃える必要はありません。

ワークフローは、タグのコミットが実行時のmainの履歴に含まれ、Cargoのバージョンと一致することを検証します。ビルドには検証済みのコミットIDを使います。署名は別のmacOSランナーで行い、ビルド済みの実行ファイル、同じコミットのリソース、ワークフローが固定したSparkle SDKからアプリを組み立てます。署名・公証の資格情報は署名ステップで使用します。

## 5. 手動で正式配布ビルドを実行する

1. GitHubの **Actions → Release macOS → Run workflow**を開きます。
2. Workflowを実行するブランチには **main** を選びます。main以外は署名ジョブがスキップされます。
3. `tag`に既存のタグ（例: `v0.1.0`）を入力します。
4. `create_draft`を有効にすると、成功後にGitHub Releaseの下書きを作ります。無効にするとArtifactsへの保存までで終了します。
5. Run workflowを押します。

成功時の配布ファイル:

```text
Nekora-0.1.0-macos-arm64.zip
Nekora-0.1.0-macos-arm64.dmg
appcast.xml
SHA256SUMS
release-metadata.json
```

Artifactsの`Nekora-v0.1.0-macos-arm64`から取得できます（30日保持）。下書きを作った場合はReleasesにも添付されます。既存のReleaseは上書きしません。同じタグですでに下書き・正式Releaseがある場合、作成ジョブは失敗します。Artifactsだけ再作成する場合は`create_draft`を無効にしてください。

下書きの内容を確認し、別のMacでもブラウザからダウンロードして起動できることを確認した後、必要なタイミングでGitHubの「Publish release」を押します。プレリリースタグでは下書きにもプレリリース指定を付けます。サイトのダウンロードボタンは、公開済みReleaseのZIPまたはDMGへリンクさせます。

安定版を配信する際は、ZIPと `appcast.xml` がそろったReleaseを **Latest** として公開します。フィードとZIPは署名後のバイト列のまま添付してください。下書きとプレリリースは安定版フィードの対象外です。古い版をLatestに戻すと更新先も変わるため、新しい安定版を順番に公開し、`CFBundleVersion` が前回配布した値より大きいことを確認してください。

初回はDMGからNekoraを「アプリケーション」にコピーします。Sparkle導入前の版を利用している場合もこの手順で一度入れ替えてください。2回目の安定版を公開したら、1つ前の配布版で「アップデートを確認…」を選び、更新後に新しいバージョンが起動することを確認します。リポジトリがPrivateの間はGitHub経由の一般向け更新に認証が必要になるため、Public化後にログアウト状態で固定URLとZIPの両方が取得できることも確認してください。

GitHub側でActionsの書き込み権限を禁止する組織ポリシーがある場合は、下書き作成ジョブの`contents: write`を許可する必要があります。署名ジョブ自体のGitHub権限は`contents: read`です。

## 失敗時の確認

- Secretsが未設定の場合は署名ステップで不足している名前を表示して終了します。
- 証明書のインポートに失敗する場合は、`.p12`の秘密鍵と書き出しパスワードを確認します。
- 有効な署名IDが見つからない場合は、証明書の種類・有効期限・Team IDを確認します。ワークフローはApple公式のDeveloper ID G2中間証明書を一時キーチェーンへ追加します。
- 公証はアプリ・DMGそれぞれ最大30分待機します。時間切れでもApple側の処理は継続するため、`notarization-<tag>`の診断Artifactにあるsubmission IDを控え、Apple側の状態を確認してください。診断Artifactは14日保持します。
- `Invalid`の場合は診断Artifact内の`app-log.json`／`dmg-log.json`を確認します。`Accepted`以外では配布ファイルのアップロードとRelease作成を実行しません。
- 署名・公証後は`.app`の内容を編集しないでください。変更が必要な場合はビルドからやり直します。

実行後は一時キーチェーンと`.p12`を削除します。中断時にも`always()`の後片付けを実行し、通常のログインキーチェーンに証明書をインポートしません。証明書やパスワードを成果物に含めません。診断Artifactと一般配布用Artifactは分けています。

## ローカルでできる検証

Appleの証明書・認証情報を使わずに実行できます。

```sh
python3 -m unittest discover -s scripts -p 'test_release_macos.py' -v
sh -n scripts/bundle.sh
sh scripts/bundle.sh release
codesign --verify --deep --strict dist/Nekora.app
```

この検証で作るローカルアプリは開発用アドホック署名です。Developer IDでの実署名、公証サービスへの送信、Gatekeeperでの正式配布検証には、Secrets設定後の手動実行が必要です。

Sparkleを組み込んだローカルビルドも確認できます。通常の開発用バンドルと出力先を分けています。

```sh
sh scripts/prepare-sparkle.sh
SPARKLE_PUBLIC_ED_KEY="$(dist/sparkle-sdk/bin/generate_keys --account jp.n04h.nekora -p)" sh scripts/bundle.sh debug --sparkle
codesign --verify --deep --strict dist/sparkle/Nekora.app
python3 -m unittest discover -s scripts -p 'test_release_macos.py' -v
```

## 公式資料

- [Apple: Developer ID証明書](https://developer.apple.com/help/account/certificates/create-developer-id-certificates/)
- [Apple: CSRの作成](https://developer.apple.com/help/account/certificates/create-a-certificate-signing-request/)
- [Apple: 公証ワークフロー](https://developer.apple.com/documentation/security/customizing-the-notarization-workflow)
- [Apple: アプリ用パスワード](https://support.apple.com/ja-jp/102654)
- [GitHub: macOS runnerへの証明書インポート](https://docs.github.com/en/actions/how-tos/deploy/deploy-to-third-party-platforms/sign-xcode-applications)
