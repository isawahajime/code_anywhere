# Builds the Store-ready MSIX package for the desktop app (Tauri).
# Run on Windows (PowerShell 5.1+) after building the app:
#
#   cd app
#   npm install
#   npx tauri build --no-bundle     # produces app\src-tauri\target\release\anywhere-app.exe
#                                   # (renaming to anywhere.exe happens in the
#                                   #  bundler, which --no-bundle skips)
#
# The three identity values come from Partner Center:
#   (your app) > Product management > Product identity
#     Package/Identity/Name                   -> -IdentityName
#     Package/Identity/Publisher              -> -Publisher      (looks like "CN=XXXX-...")
#     Package/Properties/PublisherDisplayName -> -PublisherDisplayName
#
# Example:
#   .\build-msix.ps1 -IdentityName '12345YourName.anywhere' `
#                    -Publisher 'CN=AAAAAAAA-BBBB-CCCC-DDDD-EEEEEEEEEEEE' `
#                    -PublisherDisplayName 'Your Name'
#
# No signing needed: the Store re-signs MSIX packages after certification.
param(
    [Parameter(Mandatory)][string]$IdentityName,
    [Parameter(Mandatory)][string]$Publisher,
    [Parameter(Mandatory)][string]$PublisherDisplayName,
    # Store rule: the 4th (revision) part must be 0.
    # Default: app version from tauri.conf.json + ".0".
    [string]$Version = '',
    # Must exactly match the app name reserved in Partner Center.
    [string]$DisplayName = 'anywhere',
    # Pre-built Tauri exe. Default: the release build output.
    [string]$AppExe = ''
)

$ErrorActionPreference = 'Stop'

$msixDir = $PSScriptRoot
$winDir  = Split-Path -Parent $msixDir                 # windows/
$repoDir = Split-Path -Parent $winDir                  # repo root
$iconDir = Join-Path $repoDir 'app\src-tauri\icons'
$staging = Join-Path $msixDir 'staging'
$outDir  = Join-Path $msixDir 'out'

if (-not $AppExe) {
    # --no-bundle leaves the cargo binary name; a full `tauri build` renames
    # it to the product name. Accept whichever exists.
    $candidates = @(
        (Join-Path $repoDir 'app\src-tauri\target\release\anywhere-app.exe'),
        (Join-Path $repoDir 'app\src-tauri\target\release\anywhere.exe')
    )
    $AppExe = $candidates | Where-Object { Test-Path $_ } | Select-Object -First 1
    if (-not $AppExe) { $AppExe = $candidates[0] }
}
if (-not (Test-Path $AppExe)) {
    throw "App exe not found: $AppExe  (build first: cd app; npx tauri build --no-bundle)"
}

if (-not $Version) {
    $conf = Get-Content (Join-Path $repoDir 'app\src-tauri\tauri.conf.json') -Raw | ConvertFrom-Json
    $Version = "$($conf.version).0"
}

Remove-Item -Recurse -Force $staging -ErrorAction SilentlyContinue
New-Item -ItemType Directory -Force -Path $staging, (Join-Path $staging 'Assets'), $outDir | Out-Null

# --- stage the app and assets ---
Copy-Item $AppExe (Join-Path $staging 'anywhere.exe')
foreach ($logo in 'Square44x44Logo.png', 'Square150x150Logo.png', 'StoreLogo.png') {
    Copy-Item (Join-Path $iconDir $logo) (Join-Path $staging 'Assets')
}

# --- fill in the manifest ---
$manifest = Get-Content (Join-Path $msixDir 'AppxManifest.xml') -Raw
$manifest = $manifest.
    Replace('__IDENTITY_NAME__', $IdentityName).
    Replace('__PUBLISHER__', $Publisher).
    Replace('__PUBLISHER_DISPLAY_NAME__', $PublisherDisplayName).
    Replace('__DISPLAY_NAME__', $DisplayName).
    Replace('__VERSION__', $Version)
Set-Content -Path (Join-Path $staging 'AppxManifest.xml') -Value $manifest -Encoding UTF8

# --- pack with makeappx from the Windows SDK ---
$makeappx = Get-ChildItem "${env:ProgramFiles(x86)}\Windows Kits\10\bin\*\x64\makeappx.exe" -ErrorAction SilentlyContinue |
    Sort-Object FullName -Descending | Select-Object -First 1
if (-not $makeappx) {
    throw 'makeappx.exe not found. Install the Windows SDK first: winget search Microsoft.WindowsSDK'
}

$outFile = Join-Path $outDir "anywhere_$Version.msix"
Remove-Item $outFile -Force -ErrorAction SilentlyContinue
& $makeappx.FullName pack /d $staging /p $outFile /o
if ($LASTEXITCODE -ne 0) { throw 'makeappx pack failed' }

Write-Host ''
Write-Host "[OK] Built: $outFile" -ForegroundColor Green
Write-Host 'Upload this file on the Partner Center Packages page (unsigned is fine; the Store signs it).'
