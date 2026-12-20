# Run from the workspace root after the isolated file-only tests. Never
# replace installed files or change the workspace's regular build outputs.
[CmdletBinding()]
param([Parameter(Mandatory)][string] $Scratch, [string] $FileOnlyDirectory = 'target/file-only/release')
$ErrorActionPreference = 'Stop'
$Root = $ExecutionContext.SessionState.Path.GetUnresolvedProviderPathFromPSPath($Scratch)
if (Test-Path -LiteralPath $Root) { throw 'Choose a new regression directory.' }
$Triple = (rustc -vV | Select-String '^host: ').Line.Substring(6)
$OldTarget = $env:CARGO_BUILD_TARGET
$OldDir = $env:CARGO_TARGET_DIR
$FileOnly = (Resolve-Path -LiteralPath $FileOnlyDirectory).Path
function Assert-AuditRejection([string]$Folder, [string]$Expected) {
    try { .\tools\audit.ps1 -Package $Folder } catch {
        if (!$_.Exception.Message.StartsWith($Expected)) { throw }
        Write-Host "Rejected as expected: $($_.Exception.Message)"
        return
    }
    throw "Audit accepted $Folder"
}
try {
    $env:CARGO_BUILD_TARGET = $Triple
    $env:CARGO_TARGET_DIR = Join-Path $Root 'Cargo outputs'
    $Stale = Join-Path $env:CARGO_TARGET_DIR 'release'
    New-Item -ItemType Directory -Path $Stale | Out-Null
    foreach ($Name in 'philoop-render.exe','philoop-output.exe') {
        Copy-Item -LiteralPath (Join-Path $FileOnly $Name) -Destination $Stale
    }
    $Good = Join-Path $Root 'Target Variant'
    .\tools\package.ps1 -Destination $Good
    .\tools\audit.ps1 -Package $Good
    $Binaries = @(Get-ChildItem -LiteralPath $Good -Filter '*.exe' -File -Recurse)
    if ($Binaries.Count -ne 5) { throw 'Expected five shipped executables.' }
    foreach ($Binary in $Binaries) {
        $Built = Join-Path $env:CARGO_TARGET_DIR "$Triple/release/$($Binary.Name)"
        if ((Get-FileHash -LiteralPath $Built).Hash -ne (Get-FileHash -LiteralPath $Binary.FullName).Hash) {
            throw "Wrong host artifact for $($Binary.Name)"
        }
    }

    # Check byte rejection against the good build. Then simulate a bad
    # staging source with identical bytes to exercise both capability checks.
    $Mixed = Join-Path $Root 'Mixed'
    Copy-Item -LiteralPath $Good -Destination $Mixed -Recurse
    Copy-Item -LiteralPath (Join-Path $Stale 'philoop-output.exe') -Destination (Join-Path $Mixed 'bin')
    Assert-AuditRejection $Mixed 'Package byte mismatch bin/philoop-output.exe'

    # A helper left beside philoop.exe, as by copying an older flat folder over this one.
    $Flat = Join-Path $Root 'Flat'
    Copy-Item -LiteralPath $Good -Destination $Flat -Recurse
    Copy-Item -LiteralPath (Join-Path $Good 'bin/philoop-output.exe') -Destination $Flat
    Assert-AuditRejection $Flat 'Unexpected package contents philoop-output.exe'

    $env:CARGO_TARGET_DIR = Join-Path $Root 'Simulated build'
    $Mirror = Join-Path $env:CARGO_TARGET_DIR "$Triple/release"
    New-Item -ItemType Directory -Path $Mirror | Out-Null
    Get-ChildItem -LiteralPath $Mixed -Filter '*.exe' -File -Recurse | Copy-Item -Destination $Mirror
    Assert-AuditRejection $Mixed 'Packaged audio helper failed philoop-output-v1 probe'
    $Pair = Join-Path $Root 'File only'
    Copy-Item -LiteralPath $Mixed -Destination $Pair -Recurse
    foreach ($Folder in (Join-Path $Pair 'bin'),$Mirror) {
        Copy-Item -LiteralPath (Join-Path $Stale 'philoop-render.exe') -Destination $Folder
    }
    Assert-AuditRejection $Pair 'Packaged transport lacks playback support'

    # A regular Cargo build still needs the Visual C++ Redistributable.
    $Runtime = Join-Path $Root 'Shared runtime'
    Copy-Item -LiteralPath $Good -Destination $Runtime -Recurse
    Copy-Item -LiteralPath (Join-Path $FileOnly 'philoop-score.exe') -Destination (Join-Path $Runtime 'bin')
    $env:CARGO_TARGET_DIR = Join-Path $Root 'Runtime build'
    $Mirror = Join-Path $env:CARGO_TARGET_DIR "$Triple/release"
    New-Item -ItemType Directory -Path $Mirror | Out-Null
    Get-ChildItem -LiteralPath $Runtime -Filter '*.exe' -File -Recurse | Copy-Item -Destination $Mirror
    Assert-AuditRejection $Runtime 'Packaged bin/philoop-score.exe needs the Visual C++ runtime'
} finally {
    $env:CARGO_BUILD_TARGET = $OldTarget
    $env:CARGO_TARGET_DIR = $OldDir
}
