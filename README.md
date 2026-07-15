# anywhere

**Keep your laptop working on the go — on battery, lid closed, tethered to your phone.**

Claude Code のような長時間タスクやビルドなどのバックグラウンド処理を、
移動中（バッテリー駆動・フタを閉じた状態）でも止めずに動かし続けるためのツールです。

| Platform | Status | Directory |
|---|---|---|
| macOS CLI + メニューバー | ✅ Available | [`mac/`](mac/) |
| Windows CLI + トレイ | 🧪 Implemented (実機検証中) | [`windows/`](windows/) |
| デスクトップアプリ (Mac/Win) | 🧪 Implemented (Tauri) | [`app/`](app/) |

## How it works

どの OS でも同じコマンド体系で動きます:

```sh
anywhere setup     # one-time: permission setup
anywhere on [DUR]  # turn ON (optional auto-off: 30m, 2h, ...)
anywhere off       # turn OFF
anywhere status    # show current state
```

CLI に加えて、**メニューバー（Mac）/ タスクトレイ（Windows）から
ワンクリックで操作**できることを目指しています。
プロダクトの方向性は [docs/VISION.md](docs/VISION.md) を参照してください。

## Repository structure

```
code_anywhere/
├── app/          # デスクトップアプリ（Tauri — Mac/Windows 共通、GUI）
├── mac/          # macOS CLI + SwiftBar メニューバープラグイン
├── windows/      # Windows CLI + タスクトレイスクリプト
├── lp/           # ランディングページ（GitHub Pages で公開予定）
└── docs/         # プロダクトビジョン・設計ドキュメント
```

## Getting started

- **macOS**: [`mac/README.md`](mac/README.md) — インストール・セットアップ・使い方
- **Windows**: [`windows/README.md`](windows/README.md) — セットアップ・使い方・テストチェックリスト
