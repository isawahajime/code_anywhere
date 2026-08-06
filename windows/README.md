# anywhere for Windows

Mac 版と同じコマンド体系・同じ操作感を Windows で実現する。
全体の操作イメージは [docs/VISION.md](../docs/VISION.md) を参照。

> **Status: 実装済み・実機検証待ち**（この CLI 版は Windows 実機での動作確認がまだです。
> デスクトップアプリ版 [`app/`](../app/) は v0.1.1 で実機検証済み。
> 検証項目は下の[テストチェックリスト](#テストチェックリスト)を参照）

## 構成ファイル

| ファイル | 役割 |
|---|---|
| `anywhere.ps1` | メイン CLI（Mac 版 `anywhere.sh` に相当） |
| `anywhere.cmd` | シム。このフォルダを PATH に入れると `anywhere on` で呼べる |
| `tray/anywhere-tray.ps1` | タスクトレイ常駐アプリ（Mac 版 SwiftBar プラグインに相当） |
| `tray/anywhere-tray.vbs` | コンソールを出さずにトレイを起動するランチャー |

## 仕組み（Mac 版との対応）

| 役割 | macOS 版 | Windows 版 |
|---|---|---|
| アイドルスリープ抑止 | `caffeinate -dimu` | 常駐 PowerShell プロセスが `SetThreadExecutionState(ES_CONTINUOUS \| ES_SYSTEM_REQUIRED)` を 60 秒ごとに再要求 |
| フタ閉じスリープ抑止 | `pmset -a disablesleep 1` | `powercfg` でフタ閉じアクションを「何もしない」に変更（**元の値をバックアップし、OFF 時に復元**） |
| 権限まわり | sudoers ルール | `anywhere setup` が管理者権限の **Scheduled Task**（`anywhere-powercfg`）を1回だけ登録。以降の on/off はそのタスク経由で powercfg を実行するので **UAC プロンプトなし** |
| メニューバー/トレイ | SwiftBar プラグイン | `NotifyIcon` によるタスクトレイ常駐（10 秒ごと更新、ON でオレンジ / バッテリー20%未満で赤 / OFF でグレー） |
| 状態ファイル | `~/.local/state/anywhere/` | `%USERPROFILE%\.anywhere\`（PID・タイマー・lid 設定バックアップ・ログ。MSIX の AppData 仮想化を避けるため LOCALAPPDATA ではなくここ） |

ディスプレイは消灯を許可しています（バックグラウンド処理は動き続け、バッテリーを節約）。

## セットアップ

```powershell
# 1. (初回のみ) ダウンロードした場合はブロック解除
Unblock-File .\anywhere.ps1, .\anywhere.cmd, .\tray\*

# 2. 初回セットアップ — UAC プロンプトが1回だけ出ます
.\anywhere.ps1 setup
```

`setup` は管理者権限で動く Scheduled Task `anywhere-powercfg` を登録します。
このタスクは anywhere のスクリプト（`%USERPROFILE%\.anywhere\bin` に置いた安定コピー）を
管理者権限で実行し、powercfg のフタ閉じ設定の変更/復元を行います。

PATH にこのフォルダを追加すると、どこからでも `anywhere on` と打てます。

## 日常の使い方

```powershell
anywhere on        # 出かける前・フタを閉じる前に
anywhere on 2h     # 2時間後に自動OFF（90s / 30m / 2h / 1d）
anywhere off       # 戻ってきたら（フタ閉じ設定を元に戻す）
anywhere status    # 状態確認
anywhere tray      # タスクトレイアプリを起動
anywhere tips      # テザリング・バッテリーTips
anywhere teardown  # Scheduled Task を削除（アンインストール時）
```

## タスクトレイアプリ

- `anywhere tray` または `tray\anywhere-tray.vbs` のダブルクリックで起動
- ログイン時に自動起動したい場合: `Win+R` → `shell:startup` → `anywhere-tray.vbs` のショートカットを置く
- 右クリックメニュー: Turn ON / Turn ON for 30m〜4h / Turn OFF / Status / Exit
- アイコンのダブルクリックで ON/OFF トグル

## 安全設計

- **元の電源設定は必ずバックアップ**（`%USERPROFILE%\.anywhere\lid-backup.json`）し、`off` で復元する
- 繰り返し `on` してもバックアップは上書きされない（最初の1回の値を保持）
- クラッシュなどで復元されないまま残った場合、`anywhere status` が警告を出し、`anywhere off` で復元できる
- Scheduled Task は `anywhere teardown` でいつでも削除できる

## テストチェックリスト（Windows 実機で確認すること）

1. [ ] `.\anywhere.ps1 setup` → UAC が1回出て `[OK] Setup complete`
2. [ ] `.\anywhere.ps1 on` → UAC **なし**で ON になる
3. [ ] `powercfg /query SCHEME_CURRENT SUB_BUTTONS LIDACTION` → AC/DC とも `0x00000000`
4. [ ] フタを閉じて数分待つ → 処理（ダウンロード等）が止まっていない
5. [ ] `.\anywhere.ps1 off` → フタ閉じ設定が **元の値に戻る**（手順3の再確認）
6. [ ] `.\anywhere.ps1 on 2m` → 2分後に自動で OFF になり、設定も復元される
7. [ ] `.\anywhere.ps1 status` → ON/OFF・電源・バッテリー・タイマー残りが正しく表示される
8. [ ] `tray\anywhere-tray.vbs` → トレイにアイコンが出て、右クリック操作・ダブルクリックトグルが機能する
9. [ ] `powercfg /query SCHEME_CURRENT SUB_BUTTONS LIDACTION` が AC/DC 値を返すか
   （返さない機種が実在する。その場合 CLI は `on`/`off` の判定をバックアップ
   ファイルの有無にフォールバックする。日本語版でのパースもここで確認）
10. [ ] Modern Standby (S0) 機の場合: フタ閉じ中も処理が継続するか（`powercfg /a` で確認）

## Microsoft Store 配布（MSIX）

Store 用パッケージのビルド手順は [msix/README.md](msix/README.md) を参照。
Store が再署名するため自前の証明書は不要。

## 既知の注意点

- **Modern Standby (S0) 機**では、フタ閉じアクション「何もしない」+ `SetThreadExecutionState` でも
  OS がバックグラウンド処理を絞る可能性があります。実機検証項目です。
- PowerShell 5.1（Windows 標準）を前提に書いています。pwsh 7 でも動く想定です。
- `anywhere setup` が登録する昇格タスクは、ユーザー書き込み可能な場所にあるスクリプトを
  管理者権限で実行します。これは毎回の UAC プロンプトを省くための仕組みであり、
  **同一ユーザーで動作する悪意あるプログラムに対するセキュリティ境界にはなりません**
  （Mac 版の sudoers 方式と同様の、ローカルツールとしての割り切りです）。
  デスクトップアプリ版（`app/`）も同じ割り切りで、タスクは
  `%USERPROFILE%\.anywhere\app\bin\anywhere-helper.exe`（アプリ実行ファイルの
  安定コピー、ユーザー書き込み可能）を昇格実行するため、境界の強さは同じです
  （厳密にしたい場合は Program Files への管理者インストールが必要）。
- リポジトリのフォルダを移動しても Scheduled Task は影響を受けません
  （`%USERPROFILE%\.anywhere\bin` の安定コピーを実行するため）。ただし PATH に通した
  `anywhere.cmd` シムと、実行中の自動OFFタイマーは古いパスを参照するため、
  移動後は PATH を直し、タイマーは `anywhere on <DUR>` をかけ直してください。
- 会社管理の PC では、EDR / ウイルス対策ソフトが非表示の PowerShell プロセスや
  昇格タスクをブロック・警告する場合があります。
