# Microsoft Store 配布用 MSIX パッケージ

Store 配布（無料・警告なし）のためのパッケージング一式。
Store が審査後にパッケージへ再署名するので、**自前のコード署名証明書は不要**。

## 構成

| ファイル | 役割 |
|---|---|
| `AppxManifest.xml` | マニフェストのテンプレート（`__PLACEHOLDER__` はビルド時に置換） |
| `src/anywhere-cli.cs` | `anywhere.exe`（AppExecutionAlias 用。インストール後どのターミナルでも `anywhere on` が使える） |
| `src/AnywhereTray.cs` | `AnywhereTray.exe`（スタートメニューから起動されるエントリ。トレイをコンソールなしで起動） |
| `build-msix.ps1` | Windows 上で実行するビルドスクリプト |

## ビルド手順（Windows 実機で）

1. **Windows SDK を入れる**（makeappx.exe のため・初回のみ）

   ```powershell
   winget search Microsoft.WindowsSDK   # 最新を選んで install
   ```

2. **Partner Center で製品IDを確認**
   対象アプリ → 「製品管理」→「製品ID」に以下の3つが表示される:
   - `Package/Identity/Name`
   - `Package/Identity/Publisher`（`CN=...` 形式）
   - `Package/Properties/PublisherDisplayName`

3. **ビルド**

   ```powershell
   cd windows\msix
   .\build-msix.ps1 -IdentityName '<Identity/Name>' `
                    -Publisher '<Identity/Publisher>' `
                    -PublisherDisplayName '<PublisherDisplayName>' `
                    -Version 1.0.0.0
   ```

   `out\anywhere_1.0.0.0.msix` ができる。

4. **アップロード**
   Partner Center の提出画面 → Packages ページに .msix をドラッグ。

## パッケージの中身

```
AnywhereTray.exe        スタートメニュー起動 → トレイ常駐
anywhere.exe            ターミナル用 CLI（AppExecutionAlias）
anywhere.ps1            本体
tray\anywhere-tray.ps1  トレイ実装
Assets\*.png            ロゴ（app/src-tauri/icons から流用）
AppxManifest.xml
```

## MSIX 対応で本体側に入れた変更（メモ）

- 状態ディレクトリを `%LOCALAPPDATA%\anywhere` → `%USERPROFILE%\.anywhere` に変更。
  MSIX は AppData への書き込みをパッケージ単位で仮想化するため、パッケージ外で動く
  管理者 Scheduled Task と同じファイルが見えなくなる問題の回避。
- Scheduled Task の参照先を、パッケージ内のパス（バージョンごとに変わる）ではなく
  `%USERPROFILE%\.anywhere\bin\anywhere.ps1` の安定コピーに変更。コピーは
  CLI 実行のたびに自動同期される（`Sync-StableScript`）。

## 注意

- **バージョンの4桁目は必ず 0**（Store の規則。例: `1.0.1.0`）。
- `DisplayName` は Partner Center で予約したアプリ名と完全一致が必要
  （デフォルト: `Anywhere for windows`。違う名前で予約した場合は `-DisplayName` で指定）。
- ローカルで .msix をそのままインストールして試すには自己署名証明書が必要なので、
  動作確認はスクリプトを直接実行する従来の方法（windows/README.md のチェックリスト）で行い、
  パッケージ自体の検証は Store の審査に任せるのが手軽。
- 初回起動時は `anywhere setup`（UAC 1回）が必要な点は Store 版でも同じ。
