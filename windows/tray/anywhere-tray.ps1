# anywhere - system tray app (Windows counterpart of the Mac SwiftBar plugin).
#
# Shows a colored dot in the system tray:
#   orange = anywhere mode ON
#   red    = ON but battery below 20% (on battery)
#   gray   = OFF
#
# Right-click menu: Turn ON / Turn ON for 30m-4h / Turn OFF / Status / Exit.
# Double-click the icon to toggle ON/OFF.
#
# Launch without a console window:
#   wscript anywhere-tray.vbs        (recommended)
#   or: anywhere tray                (from the anywhere CLI)

Add-Type -AssemblyName System.Windows.Forms
Add-Type -AssemblyName System.Drawing

$ErrorActionPreference = 'SilentlyContinue'

$AnywherePs1  = Join-Path (Split-Path -Parent $PSScriptRoot) 'anywhere.ps1'
# Must match $StateDir in anywhere.ps1 (see the MSIX note there).
$StateDir     = Join-Path $env:USERPROFILE '.anywhere'
$PidFile      = Join-Path $StateDir 'keepawake.pid'
$TimerEndFile = Join-Path $StateDir 'timer.end'

# ---------------------------------------------------------------- helpers ---

function Test-AnywhereOn {
    if (-not (Test-Path $PidFile)) { return $false }
    $raw = (Get-Content $PidFile -Raw).Trim()
    $savedPid = 0
    if (-not [int]::TryParse($raw, [ref]$savedPid)) { return $false }
    $proc = Get-Process -Id $savedPid -ErrorAction SilentlyContinue
    return ($null -ne $proc -and $proc.ProcessName -like 'powershell*')
}

function Get-BatteryInfo {
    $ps = [System.Windows.Forms.SystemInformation]::PowerStatus
    $onBattery = ($ps.PowerLineStatus -ne [System.Windows.Forms.PowerLineStatus]::Online)
    $pct = -1
    try {
        $raw = [int]($ps.BatteryLifePercent * 100)
        if ($raw -ge 0 -and $raw -le 100) { $pct = $raw }
    } catch { }
    return @{ OnBattery = $onBattery; Percent = $pct }
}

function Invoke-Anywhere([string[]]$CliArgs) {
    # ProcessStartInfo with CreateNoWindow, NOT `Start-Process -WindowStyle
    # Hidden`: the latter flashes a console frame on every menu action.
    $psi = New-Object System.Diagnostics.ProcessStartInfo
    $psi.FileName        = 'powershell.exe'
    $psi.Arguments       = "-NoProfile -ExecutionPolicy Bypass -File `"$AnywherePs1`" " + ($CliArgs -join ' ')
    $psi.UseShellExecute = $false
    $psi.CreateNoWindow  = $true
    ([System.Diagnostics.Process]::Start($psi)).WaitForExit()
}

function New-DotIcon([System.Drawing.Color]$Color) {
    $bmp = New-Object System.Drawing.Bitmap 16, 16
    $g = [System.Drawing.Graphics]::FromImage($bmp)
    $g.SmoothingMode = [System.Drawing.Drawing2D.SmoothingMode]::AntiAlias
    $brush = New-Object System.Drawing.SolidBrush $Color
    $g.FillEllipse($brush, 2, 2, 12, 12)
    $brush.Dispose()
    $g.Dispose()
    $icon = [System.Drawing.Icon]::FromHandle($bmp.GetHicon())
    $bmp.Dispose()
    return $icon
}

$IconOn      = New-DotIcon ([System.Drawing.Color]::Orange)
$IconOnLow   = New-DotIcon ([System.Drawing.Color]::Red)
$IconOff     = New-DotIcon ([System.Drawing.Color]::Gray)

# -------------------------------------------------------------------- UI ----

$notify = New-Object System.Windows.Forms.NotifyIcon
$notify.Visible = $true

$menu = New-Object System.Windows.Forms.ContextMenuStrip

$header = $menu.Items.Add('anywhere: ...')
$header.Enabled = $false
[void]$menu.Items.Add('-')

$itemOn = $menu.Items.Add('Turn ON')
$itemOn.add_Click({ Invoke-Anywhere @('on');  Update-TrayState })

$subOnFor = New-Object System.Windows.Forms.ToolStripMenuItem 'Turn ON for...'
foreach ($pair in @(@('30 min', '30m'), @('1 hour', '1h'), @('2 hours', '2h'), @('4 hours', '4h'))) {
    $label = $pair[0]; $dur = $pair[1]
    $sub = New-Object System.Windows.Forms.ToolStripMenuItem $label
    $sub.Tag = $dur
    $sub.add_Click({ param($s, $e) Invoke-Anywhere @('on', $s.Tag); Update-TrayState })
    [void]$subOnFor.DropDownItems.Add($sub)
}
[void]$menu.Items.Add($subOnFor)

$itemOff = $menu.Items.Add('Turn OFF')
$itemOff.add_Click({ Invoke-Anywhere @('off'); Update-TrayState })

[void]$menu.Items.Add('-')

$itemStatus = $menu.Items.Add('Show status in terminal')
$itemStatus.add_Click({
    Start-Process -FilePath 'powershell.exe' -ArgumentList `
        '-NoProfile', '-ExecutionPolicy', 'Bypass', '-NoExit', '-File', $AnywherePs1, 'status'
})

[void]$menu.Items.Add('-')

$itemExit = $menu.Items.Add('Exit tray')
$itemExit.add_Click({
    $notify.Visible = $false
    $notify.Dispose()
    [System.Windows.Forms.Application]::Exit()
})

$notify.ContextMenuStrip = $menu

# Double-click toggles ON/OFF.
$notify.add_MouseDoubleClick({
    if (Test-AnywhereOn) { Invoke-Anywhere @('off') } else { Invoke-Anywhere @('on') }
    Update-TrayState
})

function Update-TrayState {
    $on = Test-AnywhereOn
    $batt = Get-BatteryInfo

    $battText = ''
    if ($batt.Percent -ge 0) {
        if ($batt.OnBattery) { $battText = " (Battery $($batt.Percent)%)" }
        else                 { $battText = " (AC $($batt.Percent)%)" }
    }

    if ($on) {
        if ($batt.OnBattery -and $batt.Percent -ge 0 -and $batt.Percent -lt 20) {
            $notify.Icon = $IconOnLow
        } else {
            $notify.Icon = $IconOn
        }
        $tip = "anywhere: ON$battText"
        if (Test-Path $TimerEndFile) {
            $endTs = [int64](Get-Content $TimerEndFile -Raw).Trim()
            $remaining = $endTs - [DateTimeOffset]::Now.ToUnixTimeSeconds()
            if ($remaining -gt 0) {
                $mins = [math]::Ceiling($remaining / 60)
                $tip = "anywhere: ON, auto-off in ${mins}m$battText"
            }
        }
        $header.Text = $tip
        $itemOn.Enabled = $false
        $itemOff.Enabled = $true
    } else {
        $notify.Icon = $IconOff
        $header.Text = "anywhere: OFF$battText"
        $itemOn.Enabled = $true
        $itemOff.Enabled = $false
    }

    # Tray tooltips are limited to 63 chars.
    $tipText = $header.Text
    if ($tipText.Length -gt 63) { $tipText = $tipText.Substring(0, 63) }
    $notify.Text = $tipText
}

Update-TrayState

# Refresh every 10 seconds (same cadence as the Mac SwiftBar plugin).
$timer = New-Object System.Windows.Forms.Timer
$timer.Interval = 10000
$timer.add_Tick({ Update-TrayState })
$timer.Start()

[System.Windows.Forms.Application]::Run()
