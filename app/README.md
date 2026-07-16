# anywhere デスクトップアプリ（Mac / Windows 共通）

Tauri 製のデスクトップアプリ。1 つのコードベースで macOS / Windows 両対応。
メニューバー（Mac）/ タスクトレイ（Windows）に常駐し、ワンクリックで
「フタを閉じても止まらないモード」を切り替えられる。

CLI 版（`mac/` / `windows/`）と同じ仕組み・同じ状態を操作するので、併用しても矛盾しない。

## 構成

```
app/
├── ui/                  # フロントエンド（素の HTML/CSS/JS、ビルド不要）
│   ├── index.html
│   ├── styles.css       # デザインシステム & モーション
│   └── main.js          # 状態管理・アニメーション制御
├── src-tauri/
│   ├── src/main.rs      # 状態・コマンド・トレイ・自動OFFタイマー
│   ├── src/platform/
│   │   ├── mac.rs       # caffeinate + pmset disablesleep（sudoers 1回設定）
│   │   └── win.rs       # SetThreadExecutionState + powercfg（Scheduled Task 経由）
│   └── icons/           # アプリ・トレイアイコン
└── package.json         # @tauri-apps/cli のみ
```

## 仕組み

| | macOS | Windows |
|---|---|---|
| アイドルスリープ抑止 | `caffeinate -dimu -w <自PID>`（アプリが死ねば自動解除） | 常駐スレッドが `SetThreadExecutionState` を再要求 |
| フタ閉じスリープ抑止 | `sudo -n pmset -a disablesleep 1`（初回に sudoers ルールを管理者プロンプトで設置） | Scheduled Task `anywhere-lid-on/off` が powercfg を昇格実行（初回に UAC 1回で登録） |
| 復元の安全性 | OFF・アプリ終了時に `disablesleep 0` | 元のフタ閉じ設定をバックアップし OFF で復元（CLI と共有: `%LOCALAPPDATA%\anywhere\lid-backup.json`） |

- ON 状態の判定はアプリ内フラグではなく**システムの実状態**（pmset / powercfg）を読む
- アプリを終了すると、アプリが ON にしていた場合のみ元の設定に復元する
- 自動 OFF タイマー（30分/1時間/2時間）はアプリ内で管理し、残り時間はオーブ周囲のリングに表示

## 開発

```sh
cd app
npm install
npx tauri dev          # 開発起動
npx tauri build        # 配布用ビルド（macOS: .app/.dmg）
scripts/make-dmg.sh    # 配布用カスタムDMG（tauri build 後に実行。tauri標準のDMGを上書き）
```

配布用 DMG は `scripts/make-dmg.sh` で作る（Applications リンクなし・スクロールなし・
専用背景・拡張子非表示）。アプリ自体が初回起動時に自己インストールするため、
DMG 内のアイコンをダブルクリックするだけでインストールが完了する。

Windows 版のビルドは GitHub Actions（`.github/workflows/build-app.yml`）で行う。
`v*` タグを push すると Mac/Windows 両方のインストーラがドラフト Release に添付される。

```sh
git tag v0.1.0 && git push origin v0.1.0
```

## macOS コード署名・公証（Gatekeeper 警告の解消）

GitHub Actions（`.github/workflows/build-app.yml`）は下記の Secrets が設定されていると
自動で「署名 → 公証（notarization）→ ステープル」まで行い、警告なしで開ける DMG を出力する。
Secrets 未設定の場合は従来どおり未署名ビルドになる（警告あり）。

### 1. Developer ID Application 証明書を入手（1回だけ）

会社の Apple Developer アカウント（Team）で発行する。**Developer ID 証明書を作成できるのは
Account Holder のみ**（Account Holder が Admin に権限を付与することも可能）。

1. 自分の Mac の「キーチェーンアクセス」→ 証明書アシスタント → 認証局に証明書を要求 →
   「ディスクに保存」で CSR（`.certSigningRequest`）を作成
2. CSR を Account Holder に渡し、[developer.apple.com/account/resources/certificates](https://developer.apple.com/account/resources/certificates/list)
   で **Developer ID Application** 証明書を発行してもらう
3. 発行された `.cer` を自分の Mac でダブルクリックしてキーチェーンに取り込む
   （手順1と同じ Mac で行うこと。秘密鍵とペアになる）
4. キーチェーンアクセスで該当証明書を右クリック → 書き出し → `.p12`（パスワード付き）

会社が既に Developer ID Application 証明書を運用していれば、その `.p12` をもらうだけでよい。

### 2. 公証用の認証情報を入手（どちらか一方）

- **App Store Connect API キー（推奨・CI 向き）**: Admin に
  App Store Connect → ユーザとアクセス → 統合（Integrations）→ App Store Connect API で
  「Developer」アクセスのチーム キーを発行してもらう。**Key ID / Issuer ID / `.p8` ファイル**の3点。
- **Apple ID + アプリ用パスワード**: 自分の Apple ID がチームに Developer 以上のロールで
  所属していれば使える。[account.apple.com](https://account.apple.com) → サインインとセキュリティ →
  アプリ用パスワード で発行。加えて Team ID（developer.apple.com の Membership details に記載、英数10桁）。

### 3. GitHub Secrets を設定

リポジトリの Settings → Secrets and variables → Actions → New repository secret:

| Secret | 値 |
|---|---|
| `APPLE_CERTIFICATE` | `.p12` の base64（`base64 -i cert.p12 \| pbcopy`） |
| `APPLE_CERTIFICATE_PASSWORD` | `.p12` のパスワード |
| `APPLE_SIGNING_IDENTITY` | `Developer ID Application: 会社名 (TEAMID)`（取り込み後に `security find-identity -v -p codesigning` で正確な文字列を確認） |

公証は下記のどちらか一式:

| API キー方式 | Apple ID 方式 |
|---|---|
| `APPLE_API_KEY`（Key ID） | `APPLE_ID`（Apple ID のメールアドレス） |
| `APPLE_API_ISSUER`（Issuer ID） | `APPLE_PASSWORD`（アプリ用パスワード） |
| `APPLE_API_KEY_CONTENT`（`.p8` の中身全文） | `APPLE_TEAM_ID`（Team ID） |

### 4. 確認

タグ push（または workflow_dispatch）でビルドし、出来上がった DMG で:

```sh
spctl -a -t open --context context:primary-signature -v anywhere-mac.dmg
# → accepted / source=Notarized Developer ID なら OK
```

ローカルで署名付きビルドを作る場合は、`.p12` を取り込んだ Mac で:

```sh
export APPLE_SIGNING_IDENTITY="Developer ID Application: 会社名 (TEAMID)"
npx tauri build --bundles app
scripts/make-dmg.sh
codesign --force --timestamp --sign "$APPLE_SIGNING_IDENTITY" <DMG>
xcrun notarytool submit <DMG> --apple-id <APPLE_ID> --password <アプリ用PW> --team-id <TEAMID> --wait
xcrun stapler staple <DMG>
```

## 未検証事項

- Windows 実機での動作（UAC フロー・Scheduled Task・トレイ）
- Windows のコード署名（未設定。SmartScreen の警告が出る）
- macOS の署名・公証は CI 実装済みだが Secrets 未設定（上記手順で証明書入手後に有効化）
