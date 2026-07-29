# Builds the Store-ready MSIX package. Run this on Windows (PowerShell 5.1+).
#
# The three identity values come from Partner Center:
#   (your app) > Product management > Product identity
#     Package/Identity/Name                -> -IdentityName
#     Package/Identity/Publisher           -> -Publisher      (looks like "CN=XXXX-...")
#     Package/Properties/PublisherDisplayName -> -PublisherDisplayName
#
# Example:
#   .\build-msix.ps1 -IdentityName '12345TomokiXxx.AnywhereForWindows' `
#                    -Publisher 'CN=AAAAAAAA-BBBB-CCCC-DDDD-EEEEEEEEEEEE' `
#                    -PublisherDisplayName 'Tomoki Xxx' `
#                    -Version 1.0.0.0
#
# No signing needed: the Store re-signs MSIX packages after certification.
param(
    [Parameter(Mandatory)][string]$IdentityName,
    [Parameter(Mandatory)][string]$Publisher,
    [Parameter(Mandatory)][string]$PublisherDisplayName,
    # Store rule: the 4th (revision) part must be 0.
    [string]$Version = '1.0.0.0',
    # Must exactly match the app name reserved in Partner Center.
    [string]$DisplayName = 'Anywhere for windows'
)

$ErrorActionPreference = 'Stop'

$msixDir = $PSScriptRoot
$winDir  = Split-Path -Parent $msixDir                 # windows/
$repoDir = Split-Path -Parent $winDir                  # repo root
$iconDir = Join-Path $repoDir 'app\src-tauri\icons'
$staging = Join-Path $msixDir 'staging'
$outDir  = Join-Path $msixDir 'out'

# --- compile the two launcher exes with the preinstalled .NET Framework csc ---
$csc = Join-Path $env:WINDIR 'Microsoft.NET\Framework64\v4.0.30319\csc.exe'
if (-not (Test-Path $csc)) { throw "csc.exe not found at $csc" }

Remove-Item -Recurse -Force $staging -ErrorAction SilentlyContinue
New-Item -ItemType Directory -Force -Path $staging, (Join-Path $staging 'tray'), (Join-Path $staging 'Assets'), $outDir | Out-Null

& $csc /nologo /target:exe    "/out:$staging\anywhere.exe"     (Join-Path $msixDir 'src\anywhere-cli.cs')
if ($LASTEXITCODE -ne 0) { throw 'csc failed: anywhere-cli.cs' }
& $csc /nologo /target:winexe "/out:$staging\AnywhereTray.exe" (Join-Path $msixDir 'src\AnywhereTray.cs')
if ($LASTEXITCODE -ne 0) { throw 'csc failed: AnywhereTray.cs' }

# --- stage scripts and assets ---
Copy-Item (Join-Path $winDir 'anywhere.ps1') $staging
Copy-Item (Join-Path $winDir 'tray\anywhere-tray.ps1') (Join-Path $staging 'tray')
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
