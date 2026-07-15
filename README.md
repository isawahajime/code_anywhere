# anywhere

**Keep your laptop working on the go — on battery, lid closed, tethered to your phone.**

Claude Code のような長時間タスクやビルドなどのバックグラウンド処理を、
移動中（バッテリー駆動・フタを閉じた状態）でも止めずに動かし続けるためのツールです。

| Platform | Status | Directory |
|---|---|---|
| macOS | ✅ Available | [`mac/`](mac/) |
| Windows | 🧪 Implemented (実機検証中) | [`windows/`](windows/) |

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
├── mac/          # macOS 版（CLI + SwiftBar メニューバープラグイン）
├── windows/      # Windows 版（CLI + タスクトレイアプリ）
├── lp/           # ランディングページ（GitHub Pages で公開予定）
└── docs/         # プロダクトビジョン・設計ドキュメント
```

## Getting started

- **macOS**: [`mac/README.md`](mac/README.md) — インストール・セットアップ・使い方
- **Windows**: [`windows/README.md`](windows/README.md) — セットアップ・使い方・テストチェックリスト
