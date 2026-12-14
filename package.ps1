# Run from a reviewed checkout with the pinned Cargo sources available.
# Creates a fresh portable folder. Never installs into a live application.
[CmdletBinding()]
param([Parameter(Mandatory)][string] $Destination)
$ErrorActionPreference = 'Stop'
$Out = $ExecutionContext.SessionState.Path.GetUnresolvedProviderPathFromPSPath($Destination)
if (Test-Path -LiteralPath $Out) { throw 'Choose a new package directory.' }
Push-Location -LiteralPath $PSScriptRoot
try {
    $Metadata = cargo metadata --format-version 1 --no-deps --locked
    if ($LASTEXITCODE -ne 0) { throw 'Could not locate the Cargo target directory.' }
    $Release = Join-Path ($Metadata | ConvertFrom-Json).target_directory 'release'
    cargo build --release --locked --bins -p roomful
    if ($LASTEXITCODE -ne 0) { throw 'Roomful build failed.' }
    cargo build --release --locked --bin airlathe-audio -p airlathe-core
    if ($LASTEXITCODE -ne 0) { throw 'Matching audio helper build failed.' }
    New-Item -ItemType Directory -Path $Out | Out-Null
    foreach ($File in 'roomful.exe', 'roomful-agent.exe', 'airlathe-audio.exe') {
        [System.IO.File]::Copy((Join-Path $Release $File), (Join-Path $Out $File), $false)
    }
    foreach ($File in 'README.md', 'NATIVE.md', 'LICENSE-APACHE', 'LICENSE-MIT') {
        [System.IO.File]::Copy((Join-Path $PSScriptRoot $File), (Join-Path $Out $File), $false)
    }
    Copy-Item -LiteralPath (Join-Path $PSScriptRoot 'examples') -Destination $Out -Recurse
} finally {
    Pop-Location
}
