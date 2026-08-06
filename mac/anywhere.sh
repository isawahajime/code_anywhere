#!/usr/bin/env bash
# anywhere - Keep your Mac (and Claude Code) running on the go.
# Blocks BOTH idle sleep (caffeinate) AND lid-close sleep (pmset disablesleep).
# Works on battery, lid closed.
#
# Usage:
#   anywhere setup     one-time: install passwordless-sudo rule for pmset
#   anywhere on [DUR]  turn the mode ON (optional: auto-off after DUR, e.g. 30m, 2h, 90s)
#   anywhere off       turn the mode OFF
#   anywhere status    show current state
#   anywhere tips      tethering / battery tips
#   anywhere teardown  remove the sudoers rule

set -euo pipefail

STATE_DIR="${XDG_STATE_HOME:-$HOME/.local/state}/anywhere"
PID_FILE="$STATE_DIR/caffeinate.pid"
TIMER_PID_FILE="$STATE_DIR/timer.pid"
TIMER_END_FILE="$STATE_DIR/timer.end"
LOCK_DIR="$STATE_DIR/lock"
LOG_FILE="$STATE_DIR/anywhere.log"
SUDOERS_FILE="/etc/sudoers.d/anywhere"
PMSET="/usr/bin/pmset"

# Sanity cap for auto-off duration: beyond 30 days a timer is almost
# certainly a typo (e.g. "300h" for "30m").
MAX_DURATION_SEC=$((30 * 86400))

# Resolve this script's absolute path so the timer watcher can call back into it.
SCRIPT_PATH="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)/$(basename "${BASH_SOURCE[0]}")"

mkdir -p "$STATE_DIR"

C_GREEN=$'\033[32m'
C_RED=$'\033[31m'
C_YELLOW=$'\033[33m'
C_DIM=$'\033[2m'
C_BOLD=$'\033[1m'
C_RESET=$'\033[0m'

# True if $1 is a live PID whose command name ends with $2. Guards against
# PID reuse (e.g. after a reboot a stale pid file could point at — or worse,
# kill — an unrelated process).
pid_is() {
  local pid="$1" name="$2"
  [[ "$(ps -p "$pid" -o comm= 2>/dev/null)" == *"$name" ]]
}

is_running() {
  local pid
  [[ -f "$PID_FILE" ]] || return 1
  pid=$(cat "$PID_FILE")
  pid_is "$pid" caffeinate
}

is_timer_running() {
  local tpid
  [[ -f "$TIMER_PID_FILE" ]] || return 1
  tpid=$(cat "$TIMER_PID_FILE")
  pid_is "$tpid" bash
}

# Parse "30s" / "30m" / "2h" / "1d" / "90" (bare = seconds) into integer seconds.
# Prints the seconds on stdout; returns non-zero on bad input.
parse_duration() {
  local input="$1"
  if [[ "$input" =~ ^([0-9]+)([smhd]?)$ ]]; then
    local num="${BASH_REMATCH[1]}"
    local unit="${BASH_REMATCH[2]:-s}"
    num=$((10#$num))  # force base-10 so a leading zero ("010m") isn't octal
    case "$unit" in
      s) echo "$num" ;;
      m) echo $((num * 60)) ;;
      h) echo $((num * 3600)) ;;
      d) echo $((num * 86400)) ;;
    esac
  else
    return 1
  fi
}

# Human-readable duration: 3725 -> "1h2m"
format_duration() {
  local s="$1"
  if (( s < 0 )); then s=0; fi
  local h=$((s / 3600))
  local m=$(((s % 3600) / 60))
  local sec=$((s % 60))
  if (( h > 0 )); then
    printf '%dh%dm' "$h" "$m"
  elif (( m > 0 )); then
    printf '%dm%ds' "$m" "$sec"
  else
    printf '%ds' "$sec"
  fi
}

# Kill any pending auto-off timer. Safe to call when none is running.
# Also kills the watcher's `sleep` child so it doesn't linger as an orphan.
kill_timer() {
  if is_timer_running; then
    local tpid
    tpid=$(cat "$TIMER_PID_FILE")
    # When the watcher fires it runs `anywhere off` AS ITS OWN CHILD, so the
    # watcher is this process's parent — pkill -P would SIGTERM this very run
    # mid-cleanup. Just clear the files; the watcher exits on its own.
    if [[ "$tpid" == "$PPID" ]]; then
      rm -f "$TIMER_PID_FILE" "$TIMER_END_FILE"
      return 0
    fi
    pkill -P "$tpid" 2>/dev/null || true
    kill "$tpid" 2>/dev/null || true
  fi
  rm -f "$TIMER_PID_FILE" "$TIMER_END_FILE"
}

# Serialize cmd_on / cmd_off so concurrent invocations can't race on the
# kill_timer → spawn → write-pid sequence (which leaks watchers).
# Uses an atomic mkdir as a lockfile — works on macOS without flock(1).
acquire_lock() {
  local tries=50 holder  # 50 × 0.1s = 5s timeout
  while ! mkdir "$LOCK_DIR" 2>/dev/null; do
    ((tries--)) || { echo "${C_RED}Could not acquire lock at $LOCK_DIR${C_RESET}" >&2; return 1; }
    # If the holder is gone (crashed), break the lock. Read the pid into a
    # variable first — the file can vanish between a -f test and a cat, and
    # `kill -0 ""` would then error and break a LIVE lock.
    holder=$(cat "$LOCK_DIR/pid" 2>/dev/null || true)
    if [[ -n "$holder" ]] && ! kill -0 "$holder" 2>/dev/null; then
      rm -rf "$LOCK_DIR"
      continue
    fi
    sleep 0.1
  done
  echo "$$" > "$LOCK_DIR/pid"
  trap 'release_lock' EXIT
  trap 'exit 130' INT
  trap 'exit 143' TERM
}

release_lock() {
  rm -rf "$LOCK_DIR"
}

is_disablesleep_on() {
  # macOS reports the value of `pmset -a disablesleep` as `SleepDisabled`
  # in the "System-wide power settings" section of `pmset -g`.
  pmset -g | awk '/SleepDisabled/{print $2; exit}' | grep -qx '1'
}

current_power_source() {
  pmset -g batt | awk -F"'" 'NR==1{print $2}'
}

current_battery_pct() {
  # Desktop Macs report no battery — fall back to "n/a" instead of "".
  local pct
  pct=$(pmset -g batt | grep -Eo '[0-9]+%' | head -1 || true)
  echo "${pct:-n/a}"
}

tethering_hint() {
  local iface
  iface=$(networksetup -listallhardwareports 2>/dev/null \
    | awk '/iPhone|iPad/{getline; print $2; exit}')
  if [[ -n "${iface:-}" ]] && ifconfig "$iface" 2>/dev/null | grep -q "status: active"; then
    printf '%sUSB tethering active on %s%s' "$C_GREEN" "$iface" "$C_RESET"
  else
    printf '%sno USB tether (Wi-Fi tether may drop on lid close)%s' "$C_DIM" "$C_RESET"
  fi
}

sudoers_ok() {
  # Ask sudo whether the whitelisted command would be allowed passwordless
  # (`sudo -l command`), WITHOUT running it — this is called from read-only
  # paths like `status`, which must never write power settings.
  sudo -n -l "$PMSET" -a disablesleep 1 >/dev/null 2>&1
}

cmd_setup() {
  local user
  user=$(whoami)

  if sudoers_ok && [[ -f "$SUDOERS_FILE" ]]; then
    echo "${C_DIM}Sudoers rule already installed at $SUDOERS_FILE${C_RESET}"
    return 0
  fi

  echo "Installing passwordless-sudo rule for pmset disablesleep..."
  echo "  ${C_DIM}Target:${C_RESET}  $SUDOERS_FILE"
  echo "  ${C_DIM}User:${C_RESET}    $user"
  echo "  ${C_DIM}Allows:${C_RESET}  $PMSET -a disablesleep [0|1]   (and nothing else)"
  echo
  echo "You will be prompted for your sudo password ONCE."
  echo

  # Not `local`: the single-quoted EXIT trap expands after this function has
  # returned, in global scope — a local would be unbound there under `set -u`.
  tmpfile=$(mktemp)
  trap 'rm -f "$tmpfile"' EXIT

  cat > "$tmpfile" <<EOF
# Installed by the 'anywhere' CLI (code_anywhere)
# Allows passwordless toggling of system lid-close sleep.
$user ALL=(root) NOPASSWD: $PMSET -a disablesleep 0, $PMSET -a disablesleep 1
EOF

  if ! sudo visudo -c -f "$tmpfile" >/dev/null; then
    echo "${C_RED}Sudoers content failed validation. Aborting.${C_RESET}" >&2
    return 1
  fi

  sudo install -m 0440 -o root -g wheel "$tmpfile" "$SUDOERS_FILE"

  # Verify with `sudo -l` (a dry check) rather than by running pmset — running
  # `disablesleep 0` here would silently switch the mode off if it was ON.
  if sudoers_ok; then
    echo "${C_GREEN}${C_BOLD}✓ Setup complete${C_RESET}"
    echo "  ${C_DIM}You can now run 'anywhere on' / 'anywhere off' without a password.${C_RESET}"
  else
    echo "${C_RED}Setup verification failed.${C_RESET}" >&2
    return 1
  fi
}

cmd_teardown() {
  if [[ ! -f "$SUDOERS_FILE" ]]; then
    echo "${C_DIM}Sudoers file not installed (nothing to remove).${C_RESET}"
    return 0
  fi
  echo "Removing $SUDOERS_FILE (sudo password may be required)..."
  sudo rm "$SUDOERS_FILE"
  echo "${C_GREEN}✓ Removed${C_RESET}"
}

cmd_on() {
  local duration_arg="${1:-}"
  local duration_sec=""
  if [[ -n "$duration_arg" ]]; then
    if ! duration_sec=$(parse_duration "$duration_arg"); then
      echo "${C_RED}Invalid duration: '$duration_arg'${C_RESET}" >&2
      echo "  ${C_DIM}Examples: 90s, 30m, 2h, 1d (bare number = seconds)${C_RESET}" >&2
      return 1
    fi
    if (( duration_sec <= 0 )); then
      echo "${C_RED}Duration must be > 0${C_RESET}" >&2
      return 1
    fi
    if (( duration_sec > MAX_DURATION_SEC )); then
      echo "${C_RED}Duration too large (max $(format_duration "$MAX_DURATION_SEC"))${C_RESET}" >&2
      return 1
    fi
  fi

  if ! sudoers_ok; then
    echo "${C_RED}Sudoers rule not configured.${C_RESET}" >&2
    echo "  ${C_DIM}Run once:${C_RESET} ${C_BOLD}anywhere setup${C_RESET}" >&2
    return 1
  fi

  acquire_lock || return 1

  # Only replace the timer when a new duration is given. Bare `on` should
  # not silently cancel a pending auto-off (surprising side effect).
  if [[ -n "$duration_sec" ]]; then
    kill_timer
  fi

  if is_running && is_disablesleep_on && [[ -z "$duration_sec" ]]; then
    local timer_state=""
    if is_timer_running && [[ -f "$TIMER_END_FILE" ]]; then
      local remaining
      remaining=$(( $(cat "$TIMER_END_FILE") - $(date +%s) ))
      timer_state=" ${C_DIM}(auto-off in $(format_duration "$remaining"))${C_RESET}"
    fi
    echo "${C_YELLOW}Anywhere mode is already ON${C_RESET} (PID $(cat "$PID_FILE"))${timer_state}"
    return 0
  fi

  if ! sudo -n "$PMSET" -a disablesleep 1 >/dev/null 2>&1; then
    echo "${C_RED}Failed to set pmset disablesleep=1${C_RESET}" >&2
    return 1
  fi

  if ! is_running; then
    nohup caffeinate -dimu >/dev/null 2>&1 &
    echo $! > "$PID_FILE"
  fi

  local pid
  pid=$(cat "$PID_FILE")

  local timer_note=""
  if [[ -n "$duration_sec" ]]; then
    local end_ts=$(( $(date +%s) + duration_sec ))
    # Pass values as positional args (not interpolated into the script string),
    # so paths containing quotes or spaces don't break the callback. If the
    # callback fails (script moved, lock timeout), log it — a silent failure
    # here means lid-close sleep stays disabled with no trace.
    # shellcheck disable=SC2016
    nohup bash -c 'sleep "$1" && { "$2" off >/dev/null 2>&1 || printf "[%s] auto-off callback FAILED (%s off)\n" "$(date "+%Y-%m-%d %H:%M:%S")" "$2" >> "$3"; }' _ "$duration_sec" "$SCRIPT_PATH" "$LOG_FILE" >/dev/null 2>&1 &
    local tpid=$!
    echo "$tpid"    > "$TIMER_PID_FILE"
    echo "$end_ts"  > "$TIMER_END_FILE"
    disown "$tpid" 2>/dev/null || true
    timer_note=" (auto-off in $(format_duration "$duration_sec"))"
  fi

  echo "[$(date '+%Y-%m-%d %H:%M:%S')] ON  pid=$pid power=$(current_power_source)${duration_sec:+ duration=${duration_sec}s}" >> "$LOG_FILE"

  echo "${C_GREEN}${C_BOLD}Anywhere mode: ON${C_RESET}${timer_note}"
  echo "  ${C_DIM}PID:${C_RESET}         $pid"
  echo "  ${C_DIM}Power:${C_RESET}       $(current_power_source) ($(current_battery_pct))"
  echo "  ${C_DIM}Lid sleep:${C_RESET}   ${C_GREEN}disabled${C_RESET}"
  echo "  ${C_DIM}Idle sleep:${C_RESET}  ${C_GREEN}blocked${C_RESET}"
  echo "  ${C_DIM}Tether:${C_RESET}      $(tethering_hint)"
  if [[ -n "$duration_sec" ]]; then
    local end_human
    end_human=$(date -r "$(cat "$TIMER_END_FILE")" '+%H:%M:%S')
    echo "  ${C_DIM}Auto-off:${C_RESET}    ${C_GREEN}$(format_duration "$duration_sec")${C_RESET} ${C_DIM}(at $end_human)${C_RESET}"
  fi
  echo
  echo "  ${C_DIM}Lid can now be closed. Works on battery.${C_RESET}"
  echo "  ${C_DIM}Run 'anywhere off' when you're done.${C_RESET}"
}

cmd_off() {
  acquire_lock || return 1

  # Always try to revert pmset, even if no PID — pmset is idempotent.
  if sudoers_ok; then
    sudo -n "$PMSET" -a disablesleep 0 >/dev/null 2>&1 || true
  elif is_disablesleep_on; then
    echo "${C_YELLOW}Warning: lid-close sleep still disabled (sudoers not configured).${C_RESET}" >&2
    echo "  ${C_DIM}Manually run:${C_RESET} sudo $PMSET -a disablesleep 0" >&2
  fi

  # Cancel any pending auto-off timer so it doesn't fire later.
  kill_timer

  if is_running; then
    local pid
    pid=$(cat "$PID_FILE")
    kill "$pid" 2>/dev/null || true
    rm -f "$PID_FILE"
    echo "[$(date '+%Y-%m-%d %H:%M:%S')] OFF pid=$pid" >> "$LOG_FILE"
    echo "${C_RED}${C_BOLD}Anywhere mode: OFF${C_RESET} ${C_DIM}(killed PID $pid, pmset reverted)${C_RESET}"
  else
    rm -f "$PID_FILE"
    echo "${C_DIM}Anywhere mode: OFF${C_RESET}"
  fi
}

cmd_status() {
  local lid_state
  if is_disablesleep_on; then
    lid_state="${C_GREEN}disabled${C_RESET}"
  else
    lid_state="${C_DIM}normal (will sleep on lid close)${C_RESET}"
  fi

  local sudoers_state
  if sudoers_ok; then
    sudoers_state="${C_GREEN}configured${C_RESET}"
  else
    sudoers_state="${C_YELLOW}not configured — run 'anywhere setup'${C_RESET}"
  fi

  if is_running; then
    echo "${C_GREEN}${C_BOLD}Anywhere mode: ON${C_RESET}"
    echo "  ${C_DIM}PID:${C_RESET}         $(cat "$PID_FILE")"
  else
    echo "${C_DIM}Anywhere mode: OFF${C_RESET}"
  fi
  echo "  ${C_DIM}Power:${C_RESET}       $(current_power_source) ($(current_battery_pct))"
  echo "  ${C_DIM}Lid sleep:${C_RESET}   $lid_state"
  echo "  ${C_DIM}Tether:${C_RESET}      $(tethering_hint)"
  echo "  ${C_DIM}Sudoers:${C_RESET}     $sudoers_state"
  if is_timer_running && [[ -f "$TIMER_END_FILE" ]]; then
    local end_ts now remaining end_human
    end_ts=$(cat "$TIMER_END_FILE")
    now=$(date +%s)
    remaining=$((end_ts - now))
    end_human=$(date -r "$end_ts" '+%H:%M:%S')
    echo "  ${C_DIM}Auto-off:${C_RESET}    ${C_GREEN}$(format_duration "$remaining") left${C_RESET} ${C_DIM}(at $end_human)${C_RESET}"
  fi
}

cmd_tips() {
  cat <<'EOF'
TIPS for stable long-running sessions on battery + tethering:

iPhone side:
  - Settings > Personal Hotspot > "Allow Others to Join": ON
  - Settings > Personal Hotspot > "Maximize Compatibility": ON
  - Settings > Display & Brightness > Auto-Lock: Never (while tethering)
  - Keep the iPhone plugged into power if possible

Mac side:
  - Prefer USB tethering over Wi-Fi (just plug iPhone into Mac via cable).
    Wi-Fi hotspots tend to drop when the lid is closed.
  - Battery is finite. M-series Macs typically last 4-8h on light load,
    1-2h under heavy load (Claude Code + builds + Docker).
  - Heat: closing the lid traps heat. Keep it slightly open or use a
    stand for airflow during long jobs.
EOF
}

case "${1:-}" in
  on)        cmd_on "${2:-}" ;;
  off)       cmd_off ;;
  status)    cmd_status ;;
  tips)      cmd_tips ;;
  setup)     cmd_setup ;;
  teardown)  cmd_teardown ;;
  ""|-h|--help|help)
    cat <<EOF
anywhere - keep your Mac running on the go (idle sleep + lid-close sleep blocked)

Usage:
  anywhere setup     one-time: install passwordless-sudo rule for pmset
  anywhere on [DUR]  turn the mode ON (optional: auto-off after DUR, e.g. 30m, 2h, 90s)
  anywhere off       turn the mode OFF
  anywhere status    show current state
  anywhere tips      tethering / battery tips
  anywhere teardown  remove the sudoers rule
EOF
    ;;
  *)
    echo "Unknown command: $1" >&2
    echo "Try: anywhere {setup|on|off|status|tips|teardown}" >&2
    exit 1
    ;;
esac
