#!/usr/bin/env bash
# SwiftBar plugin for `anywhere` mode indicator.
#
# Filename convention: anywhere.<refresh>.sh   (10s = refresh every 10 seconds)
#
# Behavior:
#   - When anywhere is ON  → show ⚡ ANYWHERE in orange + dropdown menu
#   - When anywhere is OFF → output nothing (icon disappears from menu bar)

# SwiftBar runs plugins with a minimal PATH; make sure we can find anywhere + pmset.
export PATH="$HOME/.local/bin:/usr/local/bin:/opt/homebrew/bin:/usr/bin:/bin"

PID_FILE="${XDG_STATE_HOME:-$HOME/.local/state}/anywhere/caffeinate.pid"
# Resolve the CLI via PATH (set above), falling back to the default install path.
ANYWHERE_BIN="$(command -v anywhere || echo "$HOME/.local/bin/anywhere")"

# Keep in sync with is_running / pid_is in mac/anywhere.sh: the command-name
# check guards against a stale pid file matching a recycled PID after reboot.
is_running() {
  local pid
  [[ -f "$PID_FILE" ]] || return 1
  pid=$(cat "$PID_FILE")
  [[ "$(ps -p "$pid" -o comm= 2>/dev/null)" == *caffeinate ]]
}

# Keep in sync with is_disablesleep_on in mac/anywhere.sh.
is_disablesleep_on() {
  pmset -g | awk '/SleepDisabled/{print $2; exit}' | grep -qx '1'
}

if ! is_running; then
  # Mode is OFF — output nothing so the menu bar item is hidden.
  exit 0
fi

# --- Mode is ON: render menu bar item ---

# Battery info (desktop Macs report no battery — fall back to "n/a",
# matching current_battery_pct in mac/anywhere.sh)
battery_pct=$(pmset -g batt | grep -Eo '[0-9]+%' | head -1)
battery_pct="${battery_pct:-n/a}"
power_src=$(pmset -g batt | awk -F"'" 'NR==1{print $2}')

# Color depends on battery level (warn red below 20%)
pct_num="${battery_pct%\%}"
if [[ "$power_src" == "Battery Power" && "$pct_num" =~ ^[0-9]+$ && "$pct_num" -lt 20 ]]; then
  bar_color="red"
else
  bar_color="orange"
fi

# Lid sleep status
if is_disablesleep_on; then
  lid_state="disabled"
else
  lid_state="WARNING: re-enabled"
fi

# --- Menu bar line (top, always visible) ---
# Single-char icon to save menu bar space (avoid getting pushed behind the notch).
echo "⚡ | color=$bar_color"

# --- Dropdown menu ---
echo "---"
echo "Anywhere mode: ON | color=$bar_color"
echo "Power: $power_src ($battery_pct)"
echo "Lid sleep: $lid_state"
echo "Idle sleep: blocked (caffeinate)"
echo "---"
if [[ -x "$ANYWHERE_BIN" ]]; then
  echo "Turn OFF | bash='$ANYWHERE_BIN' param1=off terminal=false refresh=true"
  echo "Show full status in Terminal | bash='$ANYWHERE_BIN' param1=status terminal=true"
else
  echo "anywhere CLI not found ($ANYWHERE_BIN) | color=red"
fi
echo "---"
echo "Refresh now | refresh=true"
