# Microsoft Store 配布用 MSIX パッケージ

デスクトップアプリ（`app/` の Tauri アプリ）を Store で配布するためのパッケージング一式。
Store が審査後にパッケージへ再署名するので、**自前のコード署名証明書は不要**
（＝ SmartScreen の警告なしでインストールできる無料の配布経路）。

## 構成

| ファイル | 役割 |
|---|---|
| `AppxManifest.xml` | マニフェストのテンプレート（`__PLACEHOLDER__` はビルド時に置換） |
| `build-msix.ps1` | Windows 上で実行するビルドスクリプト |

CI でもビルドできる: Actions タブ →「Build MSIX」→ Run workflow
（Partner Center の製品ID3点を入力。Windows 実機不要）。

## ビルド手順（Windows 実機で）

1. **Windows SDK を入れる**（makeappx.exe のため・初回のみ）

   ```powershell
   winget search Microsoft.WindowsSDK   # 最新を選んで install
   ```

2. **アプリをビルド**

   ```powershell
   cd app
   npm install
   npx tauri build --no-bundle    # app\src-tauri\target\release\anywhere.exe ができる
   ```

3. **Partner Center で製品IDを確認**
   対象アプリ → 「製品管理」→「製品ID」に以下の3つが表示される:
   - `Package/Identity/Name`
   - `Package/Identity/Publisher`（`CN=...` 形式）
   - `Package/Properties/PublisherDisplayName`

4. **パッケージング**

   ```powershell
   cd windows\msix
   .\build-msix.ps1 -IdentityName '<Identity/Name>' `
                    -Publisher '<Identity/Publisher>' `
                    -PublisherDisplayName '<PublisherDisplayName>'
   ```

   `out\anywhere_<version>.0.msix` ができる（バージョンは tauri.conf.json から自動取得）。

5. **アップロード**
   Partner Center の提出画面 → Packages ページに .msix をドラッグ。

## パッケージの中身

```
anywhere.exe        デスクトップアプリ本体（Tauri。トレイ常駐＋パネル）
Assets\*.png        ロゴ（app/src-tauri/icons から流用）
AppxManifest.xml
```

## MSIX 対応でアプリ側に入れた変更（メモ）

- 状態ディレクトリを `%LOCALAPPDATA%\anywhere` → `%USERPROFILE%\.anywhere\app` に変更。
  MSIX は AppData への書き込みをパッケージ単位で仮想化するため、パッケージ外で動く
  管理者 Scheduled Task と同じファイルが見えなくなる問題の回避（旧ディレクトリからは
  初回起動時に自動移行）。
- Scheduled Task の参照先を、パッケージ内のパス（バージョンごとに変わる）ではなく
  `%USERPROFILE%\.anywhere\app\bin\anywhere-helper.exe` の安定コピーに変更。コピーは
  セットアップ時に自動配置・更新される。

## 注意

- **バージョンの4桁目は必ず 0**（Store の規則。例: `0.1.3.0`）。
- `DisplayName` は Partner Center で予約したアプリ名と完全一致が必要
  （デフォルト: `anywhere`。違う名前で予約した場合は `-DisplayName` で指定）。
- Store 版は WebView2 ランタイム前提（Windows 11 は標準搭載。無い環境では
  Tauri が起動時にインストールを促す）。
- ローカルで .msix をそのままインストールして試すには自己署名証明書が必要なので、
  動作確認は通常のビルド（NSIS 版）で行い、パッケージ自体の検証は Store の審査に
  任せるのが手軽。
- 初回起動時にセットアップ（UAC 1回）が必要な点は Store 版でも同じ。
