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

## 未検証事項

- Windows 実機での動作（UAC フロー・Scheduled Task・トレイ）
- コード署名 / 公証（未設定。配布時に Gatekeeper / SmartScreen の警告が出る）
