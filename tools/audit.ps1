# Audit the locked workspace, including active build scripts.
[CmdletBinding()]
param()
$ErrorActionPreference = 'Stop'
$Audits = @('tools/audit.ps1','tools/audio_audit.rs','tools/music_audit.rs')
$Forbidden = 'pyo3|cpython|python[-_]sys|libpython|pythonnet|rustpython-vm|maturin|setuptools|(?<![-\w])python\d*(?:\.\d+)?\.(exe|dll)|PHILOOP_PYTHON|legacy_export|Command::new\(\s*"(python[0-9.]*|py|pip)"|(?:^|\s)(python[0-9.]*|pip[0-9.]*|py)\s+(-[a-z]|[^\s]*\.py\b)'
$ForbiddenDeps = 'pyo3|cpython|python[-_]sys|libpython|pythonnet|rustpython|waspy|wasmi|philoop-python'
$Triple = (rustc -vV | Select-String '^host: ').Line.Substring(6)
function Test-LockedGraph {
    $Metadata = cargo metadata --locked --format-version 1 --filter-platform $Triple | ConvertFrom-Json
    if ($LASTEXITCODE) { throw 'Locked metadata failed.' }
    $Tree = cargo tree --workspace --locked --target $Triple -e normal,build,dev --prefix none
    if ($LASTEXITCODE) { throw 'Locked dependency tree failed.' }
    $Lock = Get-Content -LiteralPath Cargo.lock
    if ($Lock -match '^source = "git\+') { throw 'Unexpected Git dependency.' }
    if (($Tree + $Lock) -match $Forbidden) { throw 'Interpreter or binding in dependency graph.' }
    if (($Tree + $Lock) -match $ForbiddenDeps) { throw 'Removed Wasm or Python dependency in dependency graph.' }
    if ($Metadata.resolve.nodes.features -match 'pyo3|cpython|python[-_]sys') {
        throw 'Python binding feature enabled.'
    }
    $Scripts = @($Metadata.packages.targets | Where-Object { $_.kind -contains 'custom-build' })
    foreach ($Script in $Scripts) {
        if (Select-String -LiteralPath $Script.src_path -Pattern $Forbidden) {
            throw "Review build script $($Script.src_path)"
        }
    }
    foreach ($Node in $Metadata.packages) {
        if ($Node.name -match 'python|waspy|wasmi') {
            throw "Unexpected dependency $($Node.name)"
        }
    }
    Write-Host "$($Metadata.packages.Count) resolved host packages, $($Scripts.Count) build scripts"
    return $Metadata
}
$Repo = Split-Path -Parent $PSScriptRoot
Push-Location -LiteralPath $Repo
try {
    $Files = git ls-files
    if ($LASTEXITCODE) { throw 'Run the source audit in a Git checkout.' }
    if (@($Files -match '(^|/)Cargo\.lock$').Count -ne 1 -or 'Cargo.lock' -cnotin $Files) {
        throw 'Expected only the root workspace lockfile.'
    }
    $LanguageFiles = @('.gitattributes','.gitignore','.github/workflows/rust.yml','README.md',
        'docs/testing.md','music/tests/project.rs') + $Audits
    foreach ($File in $Files) {
        if ($File -cnotin $LanguageFiles -and
            (Select-String -LiteralPath $File -Pattern 'python|\.py\b|\bpip\b|pybind|pyo3|^#!.*\bpy\b')) {
            throw "Unclassified language reference in $File"
        }
        if ($File -match '\.(py[co]?|pyw|whl|pyd|pyz|ipynb|egg|exe|dll)$|(^|/)(setup\.cfg|pyproject\.toml|requirements.*\.txt|MANIFEST\.in)$') {
            throw "Unexpected source or binary $File"
        } elseif ($File -cnotin $Audits -and (Select-String -LiteralPath $File -Pattern $Forbidden)) {
            throw "Review interpreter reference in $File"
        }
    }
    $Main = Test-LockedGraph
    $Local = @{
        'philoop' = 'app/Cargo.toml'
        'philoop-agent' = 'agent/Cargo.toml'
        'philoop-music' = 'music/Cargo.toml'
        'philoop-engine' = 'audio/Cargo.toml'
        'oac-spec' = 'oac/spec/Cargo.toml'
        'oac-ui' = 'oac/ui/Cargo.toml'
        'pact-spec' = 'pact/spec/Cargo.toml'
        'pact-host' = 'pact/host/Cargo.toml'
        'pact-lang' = 'pact/lang/Cargo.toml'
    }
    if ($Main.workspace_members.Count -ne $Local.Count -or $Main.workspace_default_members.Count -ne $Local.Count) {
        throw 'The workspace must build the app, agent, music, audio, oac and pact crates by default.'
    }
    foreach ($Name in $Local.Keys) {
        $Found = @($Main.packages | Where-Object { $_.name -eq $Name })
        $Manifest = (Resolve-Path -LiteralPath $Local[$Name]).Path
        if ($Found.Count -ne 1 -or $Found[0].source -or $Found[0].manifest_path -ne $Manifest -or
            $Found[0].id -notin $Main.workspace_members) { throw "Expected one local $Name" }
    }
    $Runtime = cargo tree --locked --target $Triple -p philoop -p philoop-agent -p philoop-music -p philoop-engine -p oac-spec -p oac-ui -p pact-spec -p pact-host -p pact-lang --all-features -e normal,build,dev --prefix none
    if ($LASTEXITCODE -or ($Runtime -match '^\S*(python|waspy|wasmi)\S* ')) {
        throw 'Check runtime tree for removed dependencies.'
    }
    $Headless = cargo tree --locked --target $Triple -p philoop-agent -e normal,build --prefix none
    if ($LASTEXITCODE -or ($Headless -match '^(eframe|egui|rfd|cpal|audio_thread_priority|alsa|wayland|x11)\S* ')) {
        throw 'Check philoop-agent tree for desktop or audio-device dependencies.'
    }
} finally { Pop-Location }
