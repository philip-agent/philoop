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
    # Resolve the compiler from exactly the same source as the audio engine.
    $Airlathe = Split-Path (Split-Path $Core[0].manifest_path)
    $Compiler = Join-Path $Airlathe 'python-compiler/Cargo.toml'
    $Release = Join-Path $Metadata.target_directory 'release'
    cargo build --release --locked --bins -p roomful
    if ($LASTEXITCODE -ne 0) { throw 'Roomful build failed.' }
    cargo build --release --locked --bin airlathe-audio -p airlathe-core
    if ($LASTEXITCODE -ne 0) { throw 'Matching audio helper build failed.' }
    # Build under its independent lock, without any local Roomful Cargo patch.
    Push-Location -LiteralPath (Split-Path $Compiler)
    try {
        cargo build --release --locked --target-dir $Metadata.target_directory --bin airlathe-python
        if ($LASTEXITCODE -ne 0) { throw 'Matching typed Python compiler build failed.' }
    } finally { Pop-Location }
    cargo test --locked --release --test native standalone_agent_and_mcp
    if ($LASTEXITCODE -ne 0) { throw 'Cannot play a fresh workspace. Check the Endpin native kernel contract.' }
    New-Item -ItemType Directory -Path $Out | Out-Null
    foreach ($File in 'roomful.exe', 'roomful-agent.exe', 'airlathe-audio.exe', 'airlathe-python.exe') {
        [System.IO.File]::Copy((Join-Path $Release $File), (Join-Path $Out $File), $false)
    }
    foreach ($File in 'README.md', 'NATIVE.md', 'SESSION.md', 'AGENTS.md', 'PHILOSOPHY.md', 'TASKS.md', 'LICENSE-APACHE', 'LICENSE-MIT') {
        [System.IO.File]::Copy((Join-Path $PSScriptRoot $File), (Join-Path $Out $File), $false)
    }
    $Examples = Join-Path $Out 'examples'
    New-Item -ItemType Directory -Path $Examples | Out-Null
    foreach ($File in 'bloom.json','rush.json','dusk.json','lift.json','cross.json','flare.py','veil.py') {
        [System.IO.File]::Copy((Join-Path $PSScriptRoot "examples/$File"), (Join-Path $Examples $File), $false)
    }
    & (Join-Path $PSScriptRoot 'audit.ps1') -Package $Out
    $PreviousPackage = $env:ROOMFUL_PACKAGE
    $PreviousCompiler = $env:AIRLATHE_PYTHON_COMPILER
    try {
        $env:ROOMFUL_PACKAGE = $Out
        $env:AIRLATHE_PYTHON_COMPILER = Join-Path $Out 'airlathe-python.exe'
        cargo test --locked --release --test native -- --include-ignored --skip native_proof_standalone --skip six_language_project
        if ($LASTEXITCODE -ne 0) { throw 'Packaged desktop or agent checks failed.' }
    } finally {
        $env:ROOMFUL_PACKAGE = $PreviousPackage
        $env:AIRLATHE_PYTHON_COMPILER = $PreviousCompiler
    }
} finally {
    Pop-Location
}
