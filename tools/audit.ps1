# Audit the locked workspace, including active build scripts.
[CmdletBinding()]
param([string] $Package)
$ErrorActionPreference = 'Stop'
if ($Package) { $Package = (Resolve-Path -LiteralPath $Package).Path }
$TypedFiles = @('app/src/templates/flare.py','app/src/templates/veil.py')
$EngineInputs = @('tests/fixtures/processors/arc.py','tests/fixtures/processors/glaze.py',
    'tests/fixtures/processors/pulse.py','tests/fixtures/processors/shimmer.py')
$Audits = @('tools/audit.ps1','tools/audio_audit.rs','tools/music_audit.rs')
$Forbidden = 'pyo3|cpython|python[-_]sys|libpython|pythonnet|rustpython-vm|maturin|setuptools|(?<![-\w])python\d*(?:\.\d+)?\.(exe|dll)|PHILOOP_PYTHON(?!_COMPILER)|legacy_export|Command::new\(\s*"(python[0-9.]*|py|pip)"|(?:^|\s)(python[0-9.]*|pip[0-9.]*|py)\s+(-[a-z]|[^\s]*\.py\b)'
$Triple = (rustc -vV | Select-String '^host: ').Line.Substring(6)
function Assert-PhiloopPlayback([string]$Folder) {
    $Transport = & (Join-Path $Folder 'philoop-render.exe') describe --section transport | ConvertFrom-Json
    if ($LASTEXITCODE -or $Transport.device_support -isnot [bool] -or !$Transport.device_support -or
        $Transport.binary_present -isnot [bool] -or !$Transport.binary_present -or
        $Transport.commands -cnotcontains 'play' -or $Transport.commands -cnotcontains 'rehearse') {
        throw 'Packaged transport lacks playback support.'
    }
    # CLI discovery only checks that a sibling exists. The real output handler
    # rejects a missing mapping before it can attach or access a device.
    $Start = [Diagnostics.ProcessStartInfo]::new((Join-Path $Folder 'philoop-output.exe'), 'philoop-output-v1')
    $Start.UseShellExecute = $false
    $Start.CreateNoWindow = $true
    $Start.RedirectStandardError = $true
    $Probe = [Diagnostics.Process]::Start($Start)
    try {
        $Reason = $Probe.StandardError.ReadToEnd().Trim()
        $Probe.WaitForExit()
        if ($Probe.ExitCode -ne 1 -or $Reason -cne 'missing device mapping') {
            throw "Packaged audio helper failed philoop-output-v1 probe: $Reason"
        }
    } finally { $Probe.Dispose() }
    Write-Host 'Verified playback transport and philoop-output-v1 handler without a device.'
}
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
        'docs/editor.md','docs/agent-api.md','docs/testing.md','tools/audit.ps1','tools/package.ps1','tools/package-macos.sh',
        'app/src/actions.rs','app/src/bench.rs','app/src/bridge.rs',
        'app/src/lib.rs','app/src/mcp.rs','app/src/typed.rs','app/src/rehearsal/processors.rs','app/src/rehearsal/processors/feedback.rs',
        'app/src/rehearsal/processors/python.rs','app/tests/native.rs','app/tests/playlist_agent.rs','Cargo.toml','Cargo.lock',
        'audio/AGENTS.md','audio/README.md','tests/fixtures/processors/arc.json',
        'tests/fixtures/processors/glaze.json','audio/src/cli.rs','audio/src/lib.rs','audio/src/processor/build.rs',
        'audio/src/processor/mod.rs','audio/tests/python_dsp.rs','audio/docs/agents-research.md',
        'audio/docs/engines.md','audio/docs/monitor.md','audio/docs/processors.md','audio/docs/validation.md',
        'audio/python-compiler/Cargo.toml','audio/python-compiler/src/main.rs','audio/python-compiler/src/profile.rs',
        'audio/sandbox/Dockerfile','audio/sandbox/Dockerfile.dockerignore','music/AGENTS.md','music/README.md',
        'music/src/program.rs','music/src/workspace.rs','music/tests/project.rs','music/tests/typed_python.rs',
        'music/docs/authoring.md','music/docs/port.md','tests/fixtures/processors/pulse.json',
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
        'philoop-music' = 'music/Cargo.toml'
        'philoop-engine' = 'audio/Cargo.toml'
        'philoop-python' = 'audio/python-compiler/Cargo.toml'
    }
    if ($Main.workspace_members.Count -ne $Local.Count -or $Main.workspace_default_members.Count -ne $Local.Count) {
        throw 'The workspace must build the app, music, audio and the typed DSP compiler by default.'
    }
    foreach ($Name in $Local.Keys) {
        $Found = @($Main.packages | Where-Object { $_.name -eq $Name })
        $Manifest = (Resolve-Path -LiteralPath $Local[$Name]).Path
        if ($Found.Count -ne 1 -or $Found[0].source -or $Found[0].manifest_path -ne $Manifest -or
            $Found[0].id -notin $Main.workspace_members) { throw "Expected one local $Name" }
    }
    $Runtime = cargo tree --locked --target $Triple -p philoop -p philoop-music -p philoop-engine --all-features -e normal,build,dev --prefix none
    if ($LASTEXITCODE -or ($Runtime -match '^\S*(python|waspy)\S* ')) {
        throw 'Check runtime tree for compiler-only dependencies.'
    }
    if ($Package) {
        if ($Triple -notmatch '-windows-') { throw 'The portable package requires a Windows host.' }
        $HostRelease = Join-Path $Main.target_directory "$Triple/release"
        $Expected = $TypedFiles + @('philoop.exe','bin/philoop-agent.exe','bin/philoop-score.exe','bin/philoop-render.exe','bin/philoop-output.exe','bin/philoop-python.exe',
            'README.md','AGENTS.md','PHILOSOPHY.md','docs/editor.md','docs/agent-api.md','docs/testing.md',
            'LICENSE-APACHE','LICENSE-MIT','app/src/templates/rush.json','app/src/templates/bloom.json',
            'app/src/templates/cross.json','app/src/templates/dusk.json','app/src/templates/lift.json',
            'music/LICENSE-APACHE','music/LICENSE-MIT','audio/LICENSE-APACHE','audio/LICENSE-MIT')
        $Expected += @(
            'audio/AGENTS.md','audio/README.md','audio/docs/agents-research.md',
            'audio/docs/checkpoints.md','audio/docs/clap.md','audio/docs/design.md',
            'audio/docs/engines.md','audio/docs/feedback.md','audio/docs/format.md',
            'audio/docs/incremental.md','audio/docs/live.md','audio/docs/midi.md',
            'audio/docs/monitor.md','audio/docs/processors.md','audio/docs/revisions.md',
            'audio/docs/sandbox.md','audio/docs/session.md','audio/docs/storage.md',
            'audio/docs/transport.md','audio/docs/validation.md','audio/docs/vst3.md',
            'music/AGENTS.md','music/README.md','music/docs/alignment.md',
            'music/docs/arrangement.md','music/docs/authoring.md','music/docs/listening.md',
            'music/docs/live.md','music/docs/mixer.md','music/docs/native.md',
            'music/docs/notes.md','music/docs/output.md','music/docs/playback.md',
            'music/docs/port.md','music/docs/revisions.md','music/docs/session.md',
            'music/docs/workspace.md'
        )
        $Actual = @(Get-ChildItem -LiteralPath $Package -Force -Recurse | ForEach-Object {
            if ($_.Attributes -band [IO.FileAttributes]::ReparsePoint) { throw 'Link in package' }
            if (!$_.PSIsContainer) { $_.FullName.Substring($Package.Length + 1).Replace('\','/') }
        })
        $Delta = Compare-Object -ReferenceObject $Expected -DifferenceObject $Actual -CaseSensitive
        if ($Delta) { throw "Unexpected package contents $($Delta.InputObject)" }
        foreach ($File in $Expected) {
            $From = if ($File.EndsWith('.exe')) { Join-Path $HostRelease (Split-Path -Leaf $File) } else { Join-Path $Repo $File }
            if ((Get-FileHash -LiteralPath $From).Hash -ne (Get-FileHash -LiteralPath (Join-Path $Package $File)).Hash) {
                throw "Package byte mismatch $File"
            }
        }
        # Only run the staged tools after every name and byte has been checked.
        Assert-PhiloopPlayback (Join-Path $Package 'bin')
        # A PC without the Visual C++ Redistributable must start every program.
        # Importing a DLL requires its name in the file.
        foreach ($File in $Expected -like '*.exe') {
            $Text = [Text.Encoding]::ASCII.GetString([IO.File]::ReadAllBytes((Join-Path $Package $File)))
            if ($Text -match '(?i)vcruntime\d|msvcp\d') { throw "Packaged $File needs the Visual C++ runtime" }
        }
        Write-Host "Verified all $($Expected.Count) portable files."
    }
} finally { Pop-Location }
