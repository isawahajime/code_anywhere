# anywhere - Keep your Windows laptop (and Claude Code) running on the go.
# Blocks BOTH idle sleep (SetThreadExecutionState) AND lid-close sleep
# (powercfg lid action override). Works on battery, lid closed.
#
# Usage:
#   anywhere setup     one-time: install an elevated Scheduled Task for powercfg
#   anywhere on [DUR]  turn the mode ON (optional: auto-off after DUR, e.g. 30m, 2h, 90s)
#   anywhere off       turn the mode OFF (restores your original lid-close setting)
#   anywhere status    show current state
#   anywhere tray      launch the system tray app
#   anywhere tips      tethering / battery tips
#   anywhere teardown  remove the Scheduled Task
#
# Requires: Windows 10/11, PowerShell 5.1+

param(
    [Parameter(Position = 0)][string]$Command = '',
    [Parameter(Position = 1)][string]$Arg = ''
)

$ErrorActionPreference = 'Stop'

$ScriptPath   = $PSCommandPath
# NOTE: not %LOCALAPPDATA% -- MSIX (Store) installs virtualize AppData writes
# per-package, but the elevated Scheduled Task runs outside the package
# context and must see the exact same files.
$StateDir     = Join-Path $env:USERPROFILE '.anywhere'
$PidFile      = Join-Path $StateDir 'keepawake.pid'
$TimerPidFile = Join-Path $StateDir 'timer.pid'
$TimerEndFile = Join-Path $StateDir 'timer.end'
$BackupFile   = Join-Path $StateDir 'lid-backup.json'
$LogFile      = Join-Path $StateDir 'anywhere.log'
$TaskName     = 'anywhere-powercfg'

# Sanity cap for auto-off duration: beyond 30 days a timer is almost
# certainly a typo (e.g. "300h" for "30m").
$MaxDurationSec = [int64]30 * 86400

New-Item -ItemType Directory -Force -Path $StateDir | Out-Null

# The Scheduled Task must reference a path that survives app updates. MSIX
# install dirs change every version, so the task targets this stable copy.
$StableScript = Join-Path $StateDir 'bin\anywhere.ps1'

function Sync-StableScript {
    if ($ScriptPath -eq $StableScript) { return }
    New-Item -ItemType Directory -Force -Path (Split-Path -Parent $StableScript) | Out-Null
    if (-not (Test-Path $StableScript) -or
        (Get-FileHash $ScriptPath).Hash -ne (Get-FileHash $StableScript).Hash) {
        Copy-Item -Path $ScriptPath -Destination $StableScript -Force
    }
}

# ---------------------------------------------------------------- helpers ---

function Write-KV([string]$Label, [string]$Value, [ConsoleColor]$Color = [ConsoleColor]::Gray) {
    Write-Host ('  {0,-12} ' -f $Label) -ForegroundColor DarkGray -NoNewline
    Write-Host $Value -ForegroundColor $Color
}

function Write-Log([string]$Message) {
    $stamp = Get-Date -Format 'yyyy-MM-dd HH:mm:ss'
    Add-Content -Path $LogFile -Value "[$stamp] $Message"
}

function Test-Admin {
    $identity = [System.Security.Principal.WindowsIdentity]::GetCurrent()
    $principal = New-Object System.Security.Principal.WindowsPrincipal($identity)
    return $principal.IsInRole([System.Security.Principal.WindowsBuiltInRole]::Administrator)
}

# Spawn a hidden powershell.exe and return the Process object.
# ProcessStartInfo with CreateNoWindow, NOT `Start-Process -WindowStyle Hidden`:
# the latter still flashes a console frame before the new process hides itself,
# which reads as "a terminal suddenly opened" to users.
function Start-HiddenPowerShell([string]$Arguments) {
    $psi = New-Object System.Diagnostics.ProcessStartInfo
    $psi.FileName        = 'powershell.exe'
    $psi.Arguments       = $Arguments
    $psi.UseShellExecute = $false
    $psi.CreateNoWindow  = $true
    return [System.Diagnostics.Process]::Start($psi)
}

# Parse "30s" / "30m" / "2h" / "1d" / "90" (bare = seconds) into integer seconds.
# Returns $null on bad input.
function ConvertFrom-Duration([string]$Input1) {
    if ($Input1 -match '^([0-9]+)([smhd]?)$') {
        # TryParse instead of a cast: an absurdly long number would make the
        # cast throw under $ErrorActionPreference = 'Stop'.
        $num = [int64]0
        if (-not [int64]::TryParse($Matches[1], [ref]$num)) { return $null }
        $unit = $Matches[2]
        if ($unit -eq '') { $unit = 's' }
        switch ($unit) {
            's' { return $num }
            'm' { return $num * 60 }
            'h' { return $num * 3600 }
            'd' { return $num * 86400 }
        }
    }
    return $null
}

# Human-readable duration: 3725 -> "1h2m"
function Format-Duration([int64]$Seconds) {
    if ($Seconds -lt 0) { $Seconds = 0 }
    $h = [math]::Floor($Seconds / 3600)
    $m = [math]::Floor(($Seconds % 3600) / 60)
    $s = $Seconds % 60
    if ($h -gt 0)     { return ('{0}h{1}m' -f $h, $m) }
    elseif ($m -gt 0) { return ('{0}m{1}s' -f $m, $s) }
    else              { return ('{0}s' -f $s) }
}

function Get-SavedPid([string]$File) {
    if (Test-Path $File) {
        $raw = (Get-Content $File -Raw).Trim()
        $parsed = 0
        if ([int]::TryParse($raw, [ref]$parsed)) { return $parsed }
    }
    return $null
}

# True if the saved PID exists AND is a powershell process (guards PID reuse).
function Test-PidAlive([string]$File) {
    $savedPid = Get-SavedPid $File
    if ($null -eq $savedPid) { return $false }
    $proc = Get-Process -Id $savedPid -ErrorAction SilentlyContinue
    return ($null -ne $proc -and $proc.ProcessName -like 'powershell*')
}

function Test-KeepAwakeRunning { return (Test-PidAlive $PidFile) }
function Test-TimerRunning     { return (Test-PidAlive $TimerPidFile) }

# Kill any pending auto-off timer. Safe to call when none is running.
function Stop-AutoOffTimer {
    # When the timer fires it runs `& '<script>' off` IN ITS OWN PROCESS, so
    # the saved timer PID is $PID itself here — killing it would terminate
    # this run before the lid setting is restored. Just clear the files.
    $savedPid = Get-SavedPid $TimerPidFile
    # Test-PidAlive guards PID reuse — never Stop-Process an unrelated process
    # that happens to have inherited a recycled PID from a stale file.
    if ($null -ne $savedPid -and $savedPid -ne $PID -and (Test-PidAlive $TimerPidFile)) {
        Stop-Process -Id $savedPid -Force -ErrorAction SilentlyContinue
    }
    Remove-Item -Path $TimerPidFile, $TimerEndFile -Force -ErrorAction SilentlyContinue
}

# Read the current lid-close action from the active power scheme.
# Returns @{ AC = <int>; DC = <int> } (0 = do nothing, 1 = sleep, 2 = hibernate, 3 = shut down).
# Parses only the "0x"-prefixed index lines so it works on localized Windows too.
function Get-LidAction {
    # Local override: with $ErrorActionPreference = 'Stop', stderr output from a
    # native command combined with redirection can throw in PS 5.1.
    $ErrorActionPreference = 'Continue'
    $out = & powercfg /query SCHEME_CURRENT SUB_BUTTONS LIDACTION 2>$null
    $ac = $null; $dc = $null
    foreach ($line in $out) {
        if ($null -eq $ac -and $line -match 'AC.*(0x[0-9a-fA-F]+)') {
            $ac = [Convert]::ToInt32($Matches[1], 16)
        }
        elseif ($null -eq $dc -and $line -match 'DC.*(0x[0-9a-fA-F]+)') {
            $dc = [Convert]::ToInt32($Matches[1], 16)
        }
    }
    return @{ AC = $ac; DC = $dc }
}

function Test-LidSleepDisabled {
    $lid = Get-LidAction
    if ($null -eq $lid.AC -and $null -eq $lid.DC) {
        # Some machines do not report LIDACTION through `powercfg /query` at all
        # (the setting is absent or hidden in the active scheme) even though
        # `/setacvalueindex` on it works. Treating that as "not disabled" makes
        # `on` report failure right after succeeding, and leaves `off` unable to
        # tell there is anything to undo — so fall back to our own record.
        return (Test-Path $BackupFile)
    }
    return ($lid.AC -eq 0 -and $lid.DC -eq 0)
}

function Test-TaskInstalled {
    return ($null -ne (Get-ScheduledTask -TaskName $TaskName -ErrorAction SilentlyContinue))
}

# Run the elevated powercfg helper task with "on" or "off".
# Uses the Schedule.Service COM API because schtasks /run cannot pass arguments.
function Invoke-PowercfgTask([string]$Mode) {
    $svc = New-Object -ComObject Schedule.Service
    $svc.Connect()
    $task = $svc.GetFolder('\').GetTask($TaskName)
    $task.Run($Mode) | Out-Null
}

function Wait-Until([scriptblock]$Condition, [int]$TimeoutSec = 10) {
    $deadline = (Get-Date).AddSeconds($TimeoutSec)
    while ((Get-Date) -lt $deadline) {
        if (& $Condition) { return $true }
        Start-Sleep -Milliseconds 300
    }
    return (& $Condition)
}

function Get-PowerInfo {
    Add-Type -AssemblyName System.Windows.Forms
    $ps = [System.Windows.Forms.SystemInformation]::PowerStatus
    $source = 'AC Power'
    if ($ps.PowerLineStatus -ne [System.Windows.Forms.PowerLineStatus]::Online) {
        $source = 'Battery Power'
    }
    $pct = 'n/a'
    try {
        $raw = [int]($ps.BatteryLifePercent * 100)
        if ($raw -ge 0 -and $raw -le 100) { $pct = "$raw%" }
    } catch { }
    return @{ Source = $source; Percent = $pct }
}

# --------------------------------------------------------------- commands ---

# Internal: runs ELEVATED via the Scheduled Task. Saves the user's original
# lid-close setting once, then overrides it ("on") or restores it ("off").
function Invoke-PowercfgAdmin([string]$Mode) {
    switch ($Mode) {
        'on' {
            $lid = Get-LidAction
            # Save the original values only once, so repeated "on" calls never
            # overwrite the real backup with our own override (0/0).
            if (-not (Test-Path $BackupFile)) {
                @{ ac = $lid.AC; dc = $lid.DC; savedAt = (Get-Date -Format 'o') } |
                    ConvertTo-Json | Set-Content -Path $BackupFile
            }
            & powercfg /setacvalueindex SCHEME_CURRENT SUB_BUTTONS LIDACTION 0
            & powercfg /setdcvalueindex SCHEME_CURRENT SUB_BUTTONS LIDACTION 0
            & powercfg /setactive SCHEME_CURRENT
            Write-Log "ADMIN lid override applied (backup ac=$($lid.AC) dc=$($lid.DC))"
        }
        'off' {
            if (Test-Path $BackupFile) {
                $b = Get-Content $BackupFile -Raw | ConvertFrom-Json
                # "Do nothing" is never a valid restore target -- neither a null
                # (written when the lid action could not be read) nor a genuine
                # 0/0. Restoring it would make `off` a no-op and leave the
                # machine unable to sleep with no way back. 1 = sleep.
                $ac = if ($null -ne $b.ac) { [int]$b.ac } else { 1 }
                $dc = if ($null -ne $b.dc) { [int]$b.dc } else { 1 }
                if ($ac -eq 0 -and $dc -eq 0) { $ac = 1; $dc = 1 }
                & powercfg /setacvalueindex SCHEME_CURRENT SUB_BUTTONS LIDACTION $ac
                & powercfg /setdcvalueindex SCHEME_CURRENT SUB_BUTTONS LIDACTION $dc
                & powercfg /setactive SCHEME_CURRENT
                Remove-Item -Path $BackupFile -Force
                Write-Log "ADMIN lid setting restored (ac=$ac dc=$dc)"
            }
            elseif (Test-LidSleepDisabled) {
                # Backup lost while the override was in place.
                & powercfg /setacvalueindex SCHEME_CURRENT SUB_BUTTONS LIDACTION 1
                & powercfg /setdcvalueindex SCHEME_CURRENT SUB_BUTTONS LIDACTION 1
                & powercfg /setactive SCHEME_CURRENT
                Write-Log 'ADMIN lid restore: no backup, reset to the default (sleep)'
            }
        }
        default {
            Write-Log "ADMIN unknown mode: $Mode"
        }
    }
}

function Invoke-Setup {
    if (Test-TaskInstalled) {
        Write-Host "Scheduled Task '$TaskName' is already installed." -ForegroundColor DarkGray
        return
    }

    if (-not (Test-Admin)) {
        Write-Host 'Installing the elevated powercfg helper task...'
        Write-KV 'Task:'   $TaskName
        Write-KV 'Runs:'   'the anywhere helper script, elevated, to override/restore the lid-close action'
        Write-Host ''
        Write-Host 'A UAC (administrator) prompt will appear ONCE.' -ForegroundColor Yellow
        try {
            Start-Process -FilePath 'powershell.exe' -Verb RunAs -Wait -ArgumentList `
                "-NoProfile -ExecutionPolicy Bypass -File `"$ScriptPath`" setup"
        } catch {
            Write-Host 'UAC prompt was cancelled. Setup aborted.' -ForegroundColor Red
            exit 1
        }
        if (Test-TaskInstalled) {
            Write-Host '[OK] Setup complete' -ForegroundColor Green
            Write-Host "  You can now run 'anywhere on' / 'anywhere off' without a UAC prompt." -ForegroundColor DarkGray
        } else {
            Write-Host 'Setup verification failed (task not found).' -ForegroundColor Red
            exit 1
        }
        return
    }

    # --- elevated path: actually register the task ---
    Sync-StableScript
    $psArgs = "-NoProfile -ExecutionPolicy Bypass -WindowStyle Hidden -File `"$StableScript`" __powercfg `$(Arg0)"
    $action    = New-ScheduledTaskAction -Execute 'powershell.exe' -Argument $psArgs
    $principal = New-ScheduledTaskPrincipal `
        -UserId ([System.Security.Principal.WindowsIdentity]::GetCurrent().Name) `
        -LogonType Interactive -RunLevel Highest
    # -AllowStartIfOnBatteries is essential: our whole use case is on battery.
    $settings  = New-ScheduledTaskSettingsSet -AllowStartIfOnBatteries -DontStopIfGoingOnBatteries `
        -ExecutionTimeLimit (New-TimeSpan -Minutes 5)
    Register-ScheduledTask -TaskName $TaskName -Action $action -Principal $principal `
        -Settings $settings -Force | Out-Null
    Write-Log "SETUP task '$TaskName' registered"
    Write-Host "[OK] Task '$TaskName' registered." -ForegroundColor Green
}

function Invoke-Teardown {
    # Restore power settings first if we still hold an override.
    if ((Test-TaskInstalled) -and (Test-Path $BackupFile)) {
        Invoke-PowercfgTask 'off'
        Wait-Until { -not (Test-Path $BackupFile) } | Out-Null
    }

    if (-not (Test-TaskInstalled)) {
        Write-Host 'Scheduled Task not installed (nothing to remove).' -ForegroundColor DarkGray
        return
    }

    if (-not (Test-Admin)) {
        Write-Host "Removing Scheduled Task '$TaskName' (UAC prompt will appear)..."
        try {
            Start-Process -FilePath 'powershell.exe' -Verb RunAs -Wait -ArgumentList `
                "-NoProfile -ExecutionPolicy Bypass -File `"$ScriptPath`" teardown"
        } catch {
            Write-Host 'UAC prompt was cancelled. Teardown aborted.' -ForegroundColor Red
            exit 1
        }
        if (-not (Test-TaskInstalled)) {
            Write-Host '[OK] Removed' -ForegroundColor Green
        } else {
            Write-Host 'Teardown verification failed (task still present).' -ForegroundColor Red
            exit 1
        }
        return
    }

    Unregister-ScheduledTask -TaskName $TaskName -Confirm:$false
    Write-Log "TEARDOWN task '$TaskName' removed"
    Write-Host "[OK] Task '$TaskName' removed." -ForegroundColor Green
}

function Invoke-On([string]$DurationArg) {
    $durationSec = $null
    if ($DurationArg -ne '') {
        $durationSec = ConvertFrom-Duration $DurationArg
        if ($null -eq $durationSec) {
            Write-Host "Invalid duration: '$DurationArg'" -ForegroundColor Red
            Write-Host '  Examples: 90s, 30m, 2h, 1d (bare number = seconds)' -ForegroundColor DarkGray
            exit 1
        }
        if ($durationSec -le 0) {
            Write-Host 'Duration must be > 0' -ForegroundColor Red
            exit 1
        }
        if ($durationSec -gt $MaxDurationSec) {
            Write-Host "Duration too large (max $(Format-Duration $MaxDurationSec))" -ForegroundColor Red
            exit 1
        }
    }

    if (-not (Test-TaskInstalled)) {
        Write-Host 'Setup has not been run yet.' -ForegroundColor Red
        Write-Host '  Run once: anywhere setup' -ForegroundColor DarkGray
        exit 1
    }

    # Only replace the timer when a new duration is given. Bare `on` must not
    # silently cancel a pending auto-off (matches the mac CLI's behavior).
    if ($null -ne $durationSec) {
        Stop-AutoOffTimer
    }

    if ((Test-KeepAwakeRunning) -and (Test-LidSleepDisabled) -and ($null -eq $durationSec)) {
        $timerState = ''
        if ((Test-TimerRunning) -and (Test-Path $TimerEndFile)) {
            $endTs = [int64](Get-Content $TimerEndFile -Raw).Trim()
            $remaining = $endTs - [DateTimeOffset]::Now.ToUnixTimeSeconds()
            $timerState = " (auto-off in $(Format-Duration $remaining))"
        }
        Write-Host "Anywhere mode is already ON (PID $(Get-SavedPid $PidFile))$timerState" -ForegroundColor Yellow
        return
    }

    # 1) Override the lid-close action via the elevated helper task.
    Invoke-PowercfgTask 'on'
    if (-not (Wait-Until { Test-LidSleepDisabled })) {
        Write-Host 'Failed to override the lid-close action (task did not apply).' -ForegroundColor Red
        Write-Host "  Check: Task Scheduler > '$TaskName', or re-run 'anywhere setup'." -ForegroundColor DarkGray
        exit 1
    }

    # 2) Start the keep-awake process (blocks idle sleep) if not already running.
    if (-not (Test-KeepAwakeRunning)) {
        $keepAwakeCode = @'
Add-Type -Namespace Anywhere -Name Power -MemberDefinition '[DllImport("kernel32.dll")] public static extern uint SetThreadExecutionState(uint esFlags);'
# ES_CONTINUOUS (0x80000000) | ES_SYSTEM_REQUIRED (0x00000001) = 2147483649
# NOTE: display is allowed to turn off (saves battery; background work keeps running).
$es = [uint32]2147483649
while ($true) {
    [Anywhere.Power]::SetThreadExecutionState($es) | Out-Null
    Start-Sleep -Seconds 60
}
'@
        $encoded = [Convert]::ToBase64String([System.Text.Encoding]::Unicode.GetBytes($keepAwakeCode))
        $proc = Start-HiddenPowerShell "-NoProfile -ExecutionPolicy Bypass -EncodedCommand $encoded"
        Set-Content -Path $PidFile -Value $proc.Id
    }
    $keepAwakePid = Get-SavedPid $PidFile

    # 3) Optional auto-off timer.
    $timerNote = ''
    if ($null -ne $durationSec) {
        $endTs = [DateTimeOffset]::Now.ToUnixTimeSeconds() + $durationSec
        # Double any single quotes so a path containing ' (legal in Windows
        # usernames) can't break out of the generated command string.
        $timerCode = "Start-Sleep -Seconds $durationSec; & '$($ScriptPath.Replace("'", "''"))' off"
        $timerEncoded = [Convert]::ToBase64String([System.Text.Encoding]::Unicode.GetBytes($timerCode))
        $timerProc = Start-HiddenPowerShell "-NoProfile -ExecutionPolicy Bypass -EncodedCommand $timerEncoded"
        Set-Content -Path $TimerPidFile -Value $timerProc.Id
        Set-Content -Path $TimerEndFile -Value $endTs
        $timerNote = " (auto-off in $(Format-Duration $durationSec))"
    }

    $power = Get-PowerInfo
    $durLog = ''
    if ($null -ne $durationSec) { $durLog = " duration=${durationSec}s" }
    Write-Log "ON  pid=$keepAwakePid power=$($power.Source)$durLog"

    Write-Host "Anywhere mode: ON$timerNote" -ForegroundColor Green
    Write-KV 'PID:'        $keepAwakePid
    Write-KV 'Power:'      "$($power.Source) ($($power.Percent))"
    Write-KV 'Lid sleep:'  'disabled' Green
    Write-KV 'Idle sleep:' 'blocked' Green
    if ($null -ne $durationSec) {
        $endHuman = [DateTimeOffset]::FromUnixTimeSeconds($endTs).ToLocalTime().ToString('HH:mm:ss')
        Write-KV 'Auto-off:' "$(Format-Duration $durationSec) (at $endHuman)" Green
    }
    Write-Host ''
    Write-Host '  Lid can now be closed. Works on battery.' -ForegroundColor DarkGray
    Write-Host "  Run 'anywhere off' when you're done." -ForegroundColor DarkGray
}

function Invoke-Off {
    # Cancel any pending auto-off timer so it doesn't fire later.
    Stop-AutoOffTimer

    # Always try to restore the lid setting -- the helper is a no-op when
    # there is nothing to restore.
    if (Test-TaskInstalled) {
        $hadBackup = Test-Path $BackupFile
        Invoke-PowercfgTask 'off'
        if ($hadBackup) {
            if (-not (Wait-Until { -not (Test-Path $BackupFile) })) {
                Write-Host 'Warning: lid setting may not have been restored.' -ForegroundColor Yellow
                Write-Host "  Check: powercfg /query SCHEME_CURRENT SUB_BUTTONS LIDACTION" -ForegroundColor DarkGray
            }
        }
    } elseif (Test-LidSleepDisabled) {
        Write-Host 'Warning: lid-close sleep is still disabled (setup task missing).' -ForegroundColor Yellow
        Write-Host '  Manually run (admin): powercfg /setdcvalueindex SCHEME_CURRENT SUB_BUTTONS LIDACTION 1' -ForegroundColor DarkGray
        Write-Host '                        powercfg /setacvalueindex SCHEME_CURRENT SUB_BUTTONS LIDACTION 1' -ForegroundColor DarkGray
        Write-Host '                        powercfg /setactive SCHEME_CURRENT' -ForegroundColor DarkGray
    }

    if (Test-KeepAwakeRunning) {
        $savedPid = Get-SavedPid $PidFile
        Stop-Process -Id $savedPid -Force -ErrorAction SilentlyContinue
        Remove-Item -Path $PidFile -Force -ErrorAction SilentlyContinue
        Write-Log "OFF pid=$savedPid"
        Write-Host "Anywhere mode: OFF (killed PID $savedPid, lid setting restored)" -ForegroundColor Red
    } else {
        Remove-Item -Path $PidFile -Force -ErrorAction SilentlyContinue
        Write-Host 'Anywhere mode: OFF' -ForegroundColor DarkGray
    }
}

function Invoke-Status {
    $power = Get-PowerInfo

    if (Test-KeepAwakeRunning) {
        Write-Host 'Anywhere mode: ON' -ForegroundColor Green
        Write-KV 'PID:' (Get-SavedPid $PidFile)
    } else {
        Write-Host 'Anywhere mode: OFF' -ForegroundColor DarkGray
    }

    Write-KV 'Power:' "$($power.Source) ($($power.Percent))"

    $lid = Get-LidAction
    if (Test-LidSleepDisabled) {
        Write-KV 'Lid sleep:' 'disabled' Green
    } else {
        Write-KV 'Lid sleep:' "normal (AC=$($lid.AC) DC=$($lid.DC); will sleep on lid close)"
    }

    if (Test-TaskInstalled) {
        Write-KV 'Setup task:' 'configured' Green
    } else {
        Write-KV 'Setup task:' "not configured -- run 'anywhere setup'" Yellow
    }

    if ((Test-TimerRunning) -and (Test-Path $TimerEndFile)) {
        $endTs = [int64](Get-Content $TimerEndFile -Raw).Trim()
        $remaining = $endTs - [DateTimeOffset]::Now.ToUnixTimeSeconds()
        $endHuman = [DateTimeOffset]::FromUnixTimeSeconds($endTs).ToLocalTime().ToString('HH:mm:ss')
        Write-KV 'Auto-off:' "$(Format-Duration $remaining) left (at $endHuman)" Green
    }

    # Crash leftover: lid override backup exists but keep-awake is not running.
    if ((Test-Path $BackupFile) -and -not (Test-KeepAwakeRunning)) {
        Write-Host ''
        Write-Host "  Note: a lid-setting backup is still present (previous session didn't finish cleanly)." -ForegroundColor Yellow
        Write-Host "  Run 'anywhere off' to restore your original power settings." -ForegroundColor Yellow
    }
}

function Invoke-Tray {
    $trayScript = Join-Path (Join-Path (Split-Path -Parent $ScriptPath) 'tray') 'anywhere-tray.ps1'
    if (-not (Test-Path $trayScript)) {
        Write-Host "Tray script not found: $trayScript" -ForegroundColor Red
        exit 1
    }
    [void](Start-HiddenPowerShell "-NoProfile -ExecutionPolicy Bypass -File `"$trayScript`"")
    Write-Host 'Tray app launched. Look for the anywhere icon in the system tray.' -ForegroundColor Green
}

function Invoke-Tips {
    @'
TIPS for stable long-running sessions on battery + tethering:

Phone side (iPhone/Android hotspot):
  - iPhone: Settings > Personal Hotspot > "Allow Others to Join": ON
  - iPhone: Settings > Personal Hotspot > "Maximize Compatibility": ON
  - Keep the phone plugged into power if possible

Windows side:
  - Prefer USB tethering over Wi-Fi (plug the phone in via cable).
    Wi-Fi hotspots tend to drop when the lid is closed.
  - Modern Standby (S0) machines may still throttle background work with the
    lid closed. If jobs stall, check: powercfg /a  (look for "Standby (S0...)")
    and consider "powercfg /requests" to see what is keeping the system awake.
  - Battery is finite. Expect 2-6h on light load, ~1h under heavy load
    (Claude Code + builds + Docker).
  - Heat: closing the lid traps heat. Keep it slightly open or use a
    stand for airflow during long jobs.
'@ | Write-Host
}

function Show-Help {
    @'
anywhere - keep your Windows laptop running on the go (idle sleep + lid-close sleep blocked)

Usage:
  anywhere setup     one-time: install an elevated Scheduled Task for powercfg
  anywhere on [DUR]  turn the mode ON (optional: auto-off after DUR, e.g. 30m, 2h, 90s)
  anywhere off       turn the mode OFF (restores your original lid-close setting)
  anywhere status    show current state
  anywhere tray      launch the system tray app
  anywhere tips      tethering / battery tips
  anywhere teardown  remove the Scheduled Task
'@ | Write-Host
}

# ------------------------------------------------------------------ router ---

# Keep the Scheduled Task's stable copy fresh after app updates (no-op when
# running from the stable copy itself, i.e. inside the task).
if ($Command -ne '__powercfg') { Sync-StableScript }

switch ($Command) {
    'on'         { Invoke-On $Arg }
    'off'        { Invoke-Off }
    'status'     { Invoke-Status }
    'tray'       { Invoke-Tray }
    'tips'       { Invoke-Tips }
    'setup'      { Invoke-Setup }
    'teardown'   { Invoke-Teardown }
    '__powercfg' { Invoke-PowercfgAdmin $Arg }
    ''           { Show-Help }
    '-h'         { Show-Help }
    '--help'     { Show-Help }
    'help'       { Show-Help }
    default {
        Write-Host "Unknown command: $Command" -ForegroundColor Red
        Write-Host 'Try: anywhere {setup|on|off|status|tray|tips|teardown}'
        exit 1
    }
}
