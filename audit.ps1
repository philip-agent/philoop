# Audit the locked workspace, including active build scripts.
[CmdletBinding()]
param([string] $Package)
$ErrorActionPreference = 'Stop'
if ($Package) { $Package = (Resolve-Path -LiteralPath $Package).Path }
$TypedFiles = @('examples/flare.py','examples/veil.py')
$EngineInputs = @('audio/core/examples/processors/arc.py','audio/core/examples/processors/glaze.py',
    'music/examples/processors/pulse.py','music/examples/processors/shimmer.py')
$Audits = @('audit.ps1','audio/core/examples/audio_audit.rs','music/core/examples/music_audit.rs')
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
Push-Location -LiteralPath $PSScriptRoot
try {
    $Files = git ls-files
    if ($LASTEXITCODE) { throw 'Run the source audit in a Git checkout.' }
    if (@($Files -match '(^|/)Cargo\.lock$').Count -ne 1 -or 'Cargo.lock' -cnotin $Files) {
        throw 'Expected only the root workspace lockfile.'
    }
    $LanguageFiles = @('.gitattributes','.gitignore','.github/workflows/rust.yml','AGENTS.md','NATIVE.md','README.md',
        'SESSION.md','audit.ps1','package.ps1','src/actions.rs','src/bench.rs','src/bridge.rs',
        'src/lib.rs','src/mcp.rs','src/typed.rs','src/rehearsal/processors.rs','src/rehearsal/processors/feedback.rs',
        'src/rehearsal/processors/python.rs','tests/native.rs','tests/playlist_agent.rs','Cargo.toml','Cargo.lock',
        'audio/.gitignore','audio/AGENTS.md','audio/README.md','audio/core/examples/processors/arc.json',
        'audio/core/examples/processors/glaze.json','audio/core/src/cli.rs','audio/core/src/processor/build.rs',
        'audio/core/src/processor/mod.rs','audio/core/tests/python_dsp.rs','audio/docs/agents-research.md',
        'audio/docs/engines.md','audio/docs/monitor.md','audio/docs/processors.md','audio/docs/validation.md',
        'audio/python-compiler/Cargo.toml','audio/python-compiler/src/main.rs','audio/python-compiler/src/profile.rs',
        'audio/sandbox/Dockerfile','audio/sandbox/Dockerfile.dockerignore','music/AGENTS.md','music/README.md',
        'music/core/src/program.rs','music/core/src/workspace.rs','music/core/tests/project.rs','music/core/tests/typed_python.rs',
        'music/docs/authoring.md','music/docs/port.md','music/examples/processors/pulse.json',
        'music/examples/processors/shimmer.json') + $Audits + $EngineInputs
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
        'philoop' = 'Cargo.toml'
        'philoop-music' = 'music/core/Cargo.toml'
        'philoop-engine' = 'audio/core/Cargo.toml'
        'philoop-python' = 'audio/python-compiler/Cargo.toml'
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
        $Expected = $TypedFiles + @('philoop.exe','philoop-agent.exe','philoop-score.exe','philoop-render.exe','philoop-output.exe','philoop-python.exe',
            'README.md','NATIVE.md','SESSION.md','AGENTS.md','PHILOSOPHY.md','TASKS.md','LICENSE-APACHE','LICENSE-MIT','examples/rush.json','examples/bloom.json',
            'examples/cross.json','examples/dusk.json','examples/lift.json',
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
            $From = if ($File.EndsWith('.exe')) { $HostRelease } else { $PSScriptRoot }
            if ((Get-FileHash -LiteralPath (Join-Path $From $File)).Hash -ne (Get-FileHash -LiteralPath (Join-Path $Package $File)).Hash) {
                throw "Package byte mismatch $File"
            }
        }
        # Only run the staged tools after every name and byte has been checked.
        Assert-PhiloopPlayback $Package
        Write-Host "Verified all $($Expected.Count) portable files."
    }
} finally { Pop-Location }
