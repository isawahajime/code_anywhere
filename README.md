# code_anywhere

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
anywhere off       # back at the desk
anywhere status    # is it on? power source? lid sleep state? tethering?
anywhere tips      # iPhone / battery tips
```

## Files

- `anywhere.sh` — the script
- Installed as `~/.local/bin/anywhere` (symlink to this script)
- State: `~/.local/state/anywhere/` (PID + log)
- Sudoers rule: `/etc/sudoers.d/anywhere` (created by `anywhere setup`)

## Uninstall

```sh
anywhere teardown                       # remove sudoers rule
rm ~/.local/bin/anywhere                # remove command symlink
rm -rf ~/.local/state/anywhere          # remove state
rm -rf ~/Documents/Github/code_anywhere # remove this directory
```
