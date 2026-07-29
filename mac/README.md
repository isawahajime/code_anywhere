# anywhere for macOS

A small CLI to keep your Mac (and any background processes like Claude Code)
alive when you're on the move — **on battery, lid closed**, tethered to your phone.

## Why two mechanisms?

macOS has two distinct sleep triggers:

| Trigger | Blocked by |
|---|---|
| Idle sleep (no input for X minutes) | `caffeinate -dimu` |
| **Lid-close sleep** (you shut the lid) | `pmset -a disablesleep 1` |

`caffeinate` alone is **not enough** — closing the lid still puts a MacBook
to sleep on battery. `anywhere` handles both at once.

## Install

From this `mac/` directory:

```sh
mkdir -p ~/.local/bin
ln -s "$(pwd)/anywhere.sh" ~/.local/bin/anywhere
```

Make sure `~/.local/bin` is on your `PATH` (add
`export PATH="$HOME/.local/bin:$PATH"` to your shell profile if not).

Note: the auto-off timer (`anywhere on 2h`) calls back through this symlink,
so moving or deleting it breaks any pending timer.

## First-time setup

`pmset` requires root. We install a tightly-scoped sudoers rule once so the
toggle works without a password prompt afterward.

```sh
anywhere setup
# ↑ enter your sudo password ONCE here
```

This creates `/etc/sudoers.d/anywhere` with a single rule that allows your
user to run **only** `pmset -a disablesleep 0` and `pmset -a disablesleep 1`
without password. Nothing else.

## Daily usage

```sh
anywhere on        # about to leave home / close the lid
anywhere on 2h     # same, but auto-off after 2 hours (90s / 30m / 2h / 1d)
anywhere off       # back at the desk
anywhere status    # is it on? power source? lid sleep state? tethering?
anywhere tips      # iPhone / battery tips
```

## Menu bar (SwiftBar)

`swiftbar/anywhere.10s.sh` is a [SwiftBar](https://github.com/swiftbar/SwiftBar)
plugin that shows a ⚡ icon in the menu bar while anywhere mode is ON, with a
dropdown to turn it off — no terminal needed.

Install: copy (or symlink) the script into your SwiftBar plugins folder.

## Files

- `anywhere.sh` — the CLI script
- `swiftbar/anywhere.10s.sh` — SwiftBar menu bar plugin
- Installed as `~/.local/bin/anywhere` (symlink to `anywhere.sh`)
- State: `~/.local/state/anywhere/` (PID + timer + log)
- Sudoers rule: `/etc/sudoers.d/anywhere` (created by `anywhere setup`)

## Uninstall

```sh
anywhere off                            # make sure lid-close sleep is restored
anywhere teardown                       # remove sudoers rule
rm ~/.local/bin/anywhere                # remove command symlink
rm -rf ~/.local/state/anywhere          # remove state
```

If you installed the SwiftBar plugin, also remove `anywhere.10s.sh` from your
SwiftBar plugins folder.
