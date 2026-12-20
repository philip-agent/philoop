# Audit the locked workspace, including active build scripts.
[CmdletBinding()]
param()
$ErrorActionPreference = 'Stop'
$TypedFiles = @('app/src/templates/flare.py','app/src/templates/veil.py')
$EngineInputs = @('tests/fixtures/processors/arc.py','tests/fixtures/processors/glaze.py',
    'tests/fixtures/processors/pulse.py','tests/fixtures/processors/shimmer.py')
$Audits = @('tools/audit.ps1','tools/audio_audit.rs','tools/music_audit.rs')
$Forbidden = 'pyo3|cpython|python[-_]sys|libpython|pythonnet|rustpython-vm|maturin|setuptools|(?<![-\w])python\d*(?:\.\d+)?\.(exe|dll)|PHILOOP_PYTHON(?!_COMPILER)|legacy_export|Command::new\(\s*"(python[0-9.]*|py|pip)"|(?:^|\s)(python[0-9.]*|pip[0-9.]*|py)\s+(-[a-z]|[^\s]*\.py\b)'
$Triple = (rustc -vV | Select-String '^host: ').Line.Substring(6)
function Test-LockedGraph {
    $Metadata = cargo metadata --locked --format-version 1 --filter-platform $Triple | ConvertFrom-Json
    if ($LASTEXITCODE) { throw 'Locked metadata failed.' }
    $Tree = cargo tree --workspace --locked --target $Triple -e normal,build,dev --prefix none
    if ($LASTEXITCODE) { throw 'Locked dependency tree failed.' }
    $Lock = Get-Content -LiteralPath Cargo.lock
    if ($Lock -match '^source = "git\+') { throw 'Unexpected Git dependency.' }
    if (($Tree + $Lock) -match $Forbidden) { throw 'Interpreter or binding in dependency graph.' }
    if ($Metadata.resolve.nodes.features -match 'pyo3|cpython|python[-_]sys') {
        throw 'Python binding feature enabled.'
    }
    $Scripts = @($Metadata.packages.targets | Where-Object { $_.kind -contains 'custom-build' })
    foreach ($Script in $Scripts) {
        # Malachite's optional binding is behind a disabled feature. Require
        # both its feature and its dependency to be absent in this graph.
        $Pattern = $Forbidden
        if ($Script.src_path -match 'malachite-nz-0\.4\.22[\\/]build\.rs\z') {
            $Pattern = $Pattern.Replace('pyo3|','')
            Write-Host 'Reviewed malachite-nz 0.4.22, enable_pyo3 disabled'
        }
        if (Select-String -LiteralPath $Script.src_path -Pattern $Pattern) {
            throw "Review build script $($Script.src_path)"
        }
    }
    foreach ($Node in $Metadata.packages) {
        if ($Node.name -match 'python|waspy') {
            if ($Node.name -notmatch '^(philoop-python|rustpython-(ast|parser(-core|-vendored)?)|waspy)$') {
                throw "Unexpected dependency $($Node.name)"
            }
            Write-Host "Typed DSP compiler dependency $($Node.name) $($Node.version)"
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
    $LanguageFiles = @('.gitattributes','.gitignore','.github/workflows/rust.yml','AGENTS.md','README.md',
        'docs/editor.md','docs/agent-api.md','docs/processors.md','docs/testing.md','tools/audit.ps1','tools/dev-window.ps1','tools/dev-window.sh',
        'app/src/actions.rs','app/src/bench.rs','app/src/bridge.rs',
        'agent/src/lib.rs','agent/src/mcp.rs','agent/src/typed.rs','app/src/rehearsal/processors.rs','app/src/rehearsal/processors/feedback.rs',
        'app/src/rehearsal/processors/python.rs','app/tests/native.rs','agent/tests/playlist_agent.rs','Cargo.toml','Cargo.lock',
        'tests/fixtures/processors/arc.json',
        'tests/fixtures/processors/glaze.json','audio/src/lib.rs','audio/src/processor/build.rs',
        'audio/src/processor/mod.rs','audio/tests/python_dsp.rs',
        'audio/python-compiler/Cargo.toml','audio/python-compiler/src/main.rs','audio/python-compiler/src/profile.rs',
        'music/src/program.rs','music/src/workspace.rs','music/tests/project.rs','music/tests/typed_python.rs',
        'tests/fixtures/processors/pulse.json',
        'tests/fixtures/processors/shimmer.json') + $Audits + $EngineInputs
    foreach ($File in $Files) {
        if ($File -cnotin $LanguageFiles -and $File -cnotin $TypedFiles -and
            (Select-String -LiteralPath $File -Pattern 'python|\.py\b|\bpip\b|pybind|pyo3|^#!.*\bpy\b')) {
            throw "Unclassified language reference in $File"
        }
        if ($File -match '\.(py[co]?|pyw|whl|pyd|pyz|ipynb|egg|exe|dll)$|(^|/)(setup\.cfg|pyproject\.toml|requirements.*\.txt|MANIFEST\.in)$') {
            if ($File -cnotin ($TypedFiles + $EngineInputs)) { throw "Unexpected source or binary $File" }
            Write-Host "Optional typed DSP source $File"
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
        'philoop-python' = 'audio/python-compiler/Cargo.toml'
    }
    if ($Main.workspace_members.Count -ne $Local.Count -or $Main.workspace_default_members.Count -ne $Local.Count) {
        throw 'The workspace must build the app, agent, music, audio and the typed DSP compiler by default.'
    }
    foreach ($Name in $Local.Keys) {
        $Found = @($Main.packages | Where-Object { $_.name -eq $Name })
        $Manifest = (Resolve-Path -LiteralPath $Local[$Name]).Path
        if ($Found.Count -ne 1 -or $Found[0].source -or $Found[0].manifest_path -ne $Manifest -or
            $Found[0].id -notin $Main.workspace_members) { throw "Expected one local $Name" }
    }
    $Runtime = cargo tree --locked --target $Triple -p philoop -p philoop-agent -p philoop-music -p philoop-engine --all-features -e normal,build,dev --prefix none
    if ($LASTEXITCODE -or ($Runtime -match '^\S*(python|waspy)\S* ')) {
        throw 'Check runtime tree for compiler-only dependencies.'
    }
    $Headless = cargo tree --locked --target $Triple -p philoop-agent -e normal,build --prefix none
    if ($LASTEXITCODE -or ($Headless -match '^(eframe|egui|rfd|cpal|audio_thread_priority|alsa|wayland|x11)\S* ')) {
        throw 'Check philoop-agent tree for desktop or audio-device dependencies.'
    }
} finally { Pop-Location }
