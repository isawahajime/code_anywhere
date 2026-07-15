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
ANYWHERE_BIN="$HOME/.local/bin/anywhere"

is_running() {
  [[ -f "$PID_FILE" ]] && kill -0 "$(cat "$PID_FILE")" 2>/dev/null
}

is_disablesleep_on() {
  pmset -g | awk '/SleepDisabled/{print $2; exit}' | grep -qx '1'
}

if ! is_running; then
  # Mode is OFF — output nothing so the menu bar item is hidden.
  exit 0
fi

# --- Mode is ON: render menu bar item ---

# Battery info
battery_pct=$(pmset -g batt | grep -Eo '[0-9]+%' | head -1)
power_src=$(pmset -g batt | awk -F"'" 'NR==1{print $2}')

# Color depends on battery level (warn red below 20%)
pct_num="${battery_pct%\%}"
if [[ "$power_src" == "Battery Power" && -n "$pct_num" && "$pct_num" -lt 20 ]]; then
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
echo "Turn OFF | bash='$ANYWHERE_BIN' param1=off terminal=false refresh=true"
echo "Show full status in Terminal | bash='$ANYWHERE_BIN' param1=status terminal=true"
echo "---"
echo "Refresh now | refresh=true"
