# Run from a reviewed checkout with the root lockfile.
# Creates a fresh portable folder. Never installs into a live application.
[CmdletBinding()]
param([Parameter(Mandatory)][string] $Destination)
$ErrorActionPreference = 'Stop'
$Out = $ExecutionContext.SessionState.Path.GetUnresolvedProviderPathFromPSPath($Destination)
if (Test-Path -LiteralPath $Out) { throw 'Choose a new package directory.' }
$Repo = Split-Path -Parent $PSScriptRoot
Push-Location -LiteralPath $Repo
try {
    $HostTriple = (rustc -vV | Select-String '^host: ').Line.Substring(6)
    if ($HostTriple -notmatch '-windows-') { throw 'The portable package requires a Windows host.' }
    $Metadata = cargo metadata --format-version 1 --locked --filter-platform $HostTriple | ConvertFrom-Json
    if ($LASTEXITCODE -ne 0) { throw 'Could not resolve locked dependencies.' }
    # Pin the host even if Cargo has no default target, or a different configured target.
    # The unqualified release folder can contain a previous file-only build.
    $Release = Join-Path $Metadata.target_directory "$HostTriple/release"
    cargo test --locked --release --target $HostTriple --test native standalone_agent_and_mcp
    if ($LASTEXITCODE -ne 0) { throw 'Cannot play a fresh workspace. Check the Philoop native kernel contract.' }
    cargo build --workspace --release --locked --target $HostTriple --bins
    if ($LASTEXITCODE -ne 0) { throw 'Philoop workspace build failed.' }
    New-Item -ItemType Directory -Path $Out | Out-Null
    foreach ($File in 'philoop.exe', 'philoop-agent.exe', 'philoop-score.exe', 'philoop-render.exe', 'philoop-output.exe', 'philoop-python.exe') {
        [System.IO.File]::Copy((Join-Path $Release $File), (Join-Path $Out $File), $false)
    }
    New-Item -ItemType Directory -Path (Join-Path $Out 'docs') | Out-Null
    foreach ($File in 'README.md', 'AGENTS.md', 'PHILOSOPHY.md', 'LICENSE-APACHE', 'LICENSE-MIT',
            'docs/editor.md', 'docs/agent-api.md', 'docs/testing.md') {
        [System.IO.File]::Copy((Join-Path $Repo $File), (Join-Path $Out $File), $false)
    }
    foreach ($Component in 'audio','music') {
        New-Item -ItemType Directory -Path (Join-Path $Out $Component) | Out-Null
        New-Item -ItemType Directory -Path (Join-Path $Out "$Component/docs") | Out-Null
        $Manuals = git ls-files -- "$Component/docs/*.md"
        if ($LASTEXITCODE) { throw "Cannot list $Component reference files." }
        foreach ($File in @('LICENSE-APACHE','LICENSE-MIT','README.md','AGENTS.md') + @($Manuals | ForEach-Object { $_.Substring($Component.Length + 1) })) {
            [System.IO.File]::Copy((Join-Path $Repo "$Component/$File"), (Join-Path $Out "$Component/$File"), $false)
        }
    }
    $Templates = Join-Path $Out 'app/src/templates'
    New-Item -ItemType Directory -Path $Templates | Out-Null
    foreach ($File in 'bloom.json','rush.json','dusk.json','lift.json','cross.json','flare.py','veil.py') {
        [System.IO.File]::Copy((Join-Path $Repo "app/src/templates/$File"), (Join-Path $Templates $File), $false)
    }
    & (Join-Path $PSScriptRoot 'audit.ps1') -Package $Out
    foreach ($Tool in 'philoop-score.exe','philoop-render.exe') {
        & (Join-Path $Out $Tool) describe | Out-Null
        if ($LASTEXITCODE) { throw "Packaged $Tool discovery failed." }
    }
    $PreviousPackage = $env:PHILOOP_PACKAGE
    $PreviousCompiler = $env:PHILOOP_PYTHON_COMPILER
    try {
        $env:PHILOOP_PACKAGE = $Out
        $env:PHILOOP_PYTHON_COMPILER = Join-Path $Out 'philoop-python.exe'
        cargo test --locked --release --target $HostTriple --test native -- --include-ignored --skip native_proof_standalone --skip six_language_project
        if ($LASTEXITCODE -ne 0) { throw 'Packaged desktop or agent checks failed.' }
    } finally {
        $env:PHILOOP_PACKAGE = $PreviousPackage
        $env:PHILOOP_PYTHON_COMPILER = $PreviousCompiler
    }
} finally {
    Pop-Location
}
