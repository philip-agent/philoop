# Run from a reviewed checkout with the pinned Cargo sources available.
# Creates a fresh portable folder. Never installs into a live application.
[CmdletBinding()]
param([Parameter(Mandatory)][string] $Destination)
$ErrorActionPreference = 'Stop'
$Out = $ExecutionContext.SessionState.Path.GetUnresolvedProviderPathFromPSPath($Destination)
if (Test-Path -LiteralPath $Out) { throw 'Choose a new package directory.' }
Push-Location -LiteralPath $PSScriptRoot
try {
    $HostTriple = (rustc -vV | Select-String '^host: ').Line.Substring(6)
    $Metadata = cargo metadata --format-version 1 --locked --filter-platform $HostTriple | ConvertFrom-Json
    if ($LASTEXITCODE -ne 0) { throw 'Could not resolve locked dependencies.' }
    $Core = @($Metadata.packages | Where-Object { $_.name -eq 'airlathe-core' })
    if ($Core.Count -ne 1) { throw 'Expected one Airlathe dependency.' }
    # Use the compiler from the engine's pinned Git checkout.
    $Airlathe = Split-Path (Split-Path $Core[0].manifest_path)
    $Compiler = Join-Path $Airlathe 'python-compiler/Cargo.toml'
    $Release = Join-Path $Metadata.target_directory 'release'
    cargo build --release --locked --bins -p roomful
    if ($LASTEXITCODE -ne 0) { throw 'Roomful build failed.' }
    cargo build --release --locked --bin airlathe-audio -p airlathe-core
    if ($LASTEXITCODE -ne 0) { throw 'Matching audio helper build failed.' }
    cargo build --release --locked --manifest-path $Compiler --target-dir $Metadata.target_directory --bin airlathe-python
    if ($LASTEXITCODE -ne 0) { throw 'Matching typed Python compiler build failed.' }
    New-Item -ItemType Directory -Path $Out | Out-Null
    foreach ($File in 'roomful.exe', 'roomful-agent.exe', 'airlathe-audio.exe', 'airlathe-python.exe') {
        [System.IO.File]::Copy((Join-Path $Release $File), (Join-Path $Out $File), $false)
    }
    foreach ($File in 'README.md', 'NATIVE.md', 'LICENSE-APACHE', 'LICENSE-MIT') {
        [System.IO.File]::Copy((Join-Path $PSScriptRoot $File), (Join-Path $Out $File), $false)
    }
    Copy-Item -LiteralPath (Join-Path $PSScriptRoot 'examples') -Destination $Out -Recurse
} finally {
    Pop-Location
}
