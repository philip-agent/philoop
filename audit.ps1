# Audit the locked workspace, including active build scripts.
[CmdletBinding()]
param([string] $Package)
$ErrorActionPreference = 'Stop'
if ($Package) { $Package = (Resolve-Path -LiteralPath $Package).Path }
$TypedFiles = @('examples/flare.py','examples/veil.py')
$EngineInputs = @('airlathe/core/examples/processors/arc.py','airlathe/core/examples/processors/glaze.py',
    'endpin/examples/processors/pulse.py','endpin/examples/processors/shimmer.py')
$Audits = @('audit.ps1','airlathe/core/examples/airlathe_audit.rs','endpin/core/examples/endpin_audit.rs')
$Forbidden = 'pyo3|cpython|python[-_]sys|libpython|pythonnet|rustpython-vm|maturin|setuptools|(?<![-\w])python\d*(?:\.\d+)?\.(exe|dll)|ROOMFUL_PYTHON|PHILOOP_PYTHON|legacy_export|Command::new\(\s*"(python[0-9.]*|py|pip)"|(?:^|\s)(python[0-9.]*|pip[0-9.]*|py)\s+(-[a-z]|[^\s]*\.py\b)'
$Triple = (rustc -vV | Select-String '^host: ').Line.Substring(6)
function Assert-PhiloopPlayback([string]$Folder) {
    $Transport = & (Join-Path $Folder 'airlathe.exe') describe --section transport | ConvertFrom-Json
    if ($LASTEXITCODE -or $Transport.device_support -isnot [bool] -or !$Transport.device_support -or
        $Transport.binary_present -isnot [bool] -or !$Transport.binary_present -or
        $Transport.commands -cnotcontains 'play' -or $Transport.commands -cnotcontains 'rehearse') {
        throw 'Packaged transport lacks playback support.'
    }
    # CLI discovery only checks that a sibling exists. The real output handler
    # rejects a missing mapping before it can attach or access a device.
    $Start = [Diagnostics.ProcessStartInfo]::new((Join-Path $Folder 'airlathe-audio.exe'), 'output-v1')
    $Start.UseShellExecute = $false
    $Start.CreateNoWindow = $true
    $Start.RedirectStandardError = $true
    $Probe = [Diagnostics.Process]::Start($Start)
    try {
        $Reason = $Probe.StandardError.ReadToEnd().Trim()
        $Probe.WaitForExit()
        if ($Probe.ExitCode -ne 1 -or $Reason -cne 'missing device mapping') {
            throw "Packaged audio helper failed output-v1 probe: $Reason"
        }
    } finally { $Probe.Dispose() }
    Write-Host 'Verified playback transport and output-v1 handler without a device.'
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
            if ($Node.name -notmatch '^(airlathe-python|rustpython-(ast|parser(-core|-vendored)?)|waspy)$') {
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
        'src/rehearsal/processors/python.rs','tests/native.rs','Cargo.toml','Cargo.lock',
        'airlathe/.gitignore','airlathe/AGENTS.md','airlathe/README.md','airlathe/core/examples/processors/arc.json',
        'airlathe/core/examples/processors/glaze.json','airlathe/core/src/cli.rs','airlathe/core/src/processor/build.rs',
        'airlathe/core/src/processor/mod.rs','airlathe/core/tests/python_dsp.rs','airlathe/docs/agents-research.md',
        'airlathe/docs/engines.md','airlathe/docs/monitor.md','airlathe/docs/processors.md','airlathe/docs/validation.md',
        'airlathe/python-compiler/Cargo.toml','airlathe/python-compiler/src/main.rs','airlathe/python-compiler/src/profile.rs',
        'airlathe/sandbox/Dockerfile','airlathe/sandbox/Dockerfile.dockerignore','endpin/AGENTS.md','endpin/README.md',
        'endpin/core/src/program.rs','endpin/core/src/workspace.rs','endpin/core/tests/project.rs','endpin/core/tests/typed_python.rs',
        'endpin/docs/authoring.md','endpin/docs/port.md','endpin/examples/processors/pulse.json',
        'endpin/examples/processors/shimmer.json') + $Audits + $EngineInputs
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
        'endpin-session' = 'endpin/core/Cargo.toml'
        'airlathe-core' = 'airlathe/core/Cargo.toml'
        'airlathe-python' = 'airlathe/python-compiler/Cargo.toml'
    }
    foreach ($Name in $Local.Keys) {
        $Found = @($Main.packages | Where-Object { $_.name -eq $Name })
        $Manifest = (Resolve-Path -LiteralPath $Local[$Name]).Path
        if ($Found.Count -ne 1 -or $Found[0].source -or $Found[0].manifest_path -ne $Manifest -or
            $Found[0].id -notin $Main.workspace_members) { throw "Expected one local $Name" }
    }
    $Runtime = cargo tree --locked --target $Triple -p philoop -p endpin-session -p airlathe-core --all-features -e normal,build,dev --prefix none
    if ($LASTEXITCODE -or ($Runtime -match '^\S*(python|waspy)\S* ')) {
        throw 'Check runtime tree for compiler-only dependencies.'
    }
    if ($Package) {
        if ($Triple -notmatch '-windows-') { throw 'The portable package requires a Windows host.' }
        $HostRelease = Join-Path $Main.target_directory "$Triple/release"
        $Expected = $TypedFiles + @('philoop.exe','philoop-agent.exe','endpin-native.exe','airlathe.exe','airlathe-audio.exe','airlathe-python.exe',
            'README.md','NATIVE.md','SESSION.md','AGENTS.md','PHILOSOPHY.md','TASKS.md','LICENSE-APACHE','LICENSE-MIT','examples/rush.json','examples/bloom.json',
            'examples/cross.json','examples/dusk.json','examples/lift.json',
            'endpin/LICENSE-APACHE','endpin/LICENSE-MIT','airlathe/LICENSE-APACHE','airlathe/LICENSE-MIT')
        $Expected += @(
            'airlathe/AGENTS.md','airlathe/README.md','airlathe/docs/agents-research.md',
            'airlathe/docs/checkpoints.md','airlathe/docs/clap.md','airlathe/docs/design.md',
            'airlathe/docs/engines.md','airlathe/docs/feedback.md','airlathe/docs/format.md',
            'airlathe/docs/incremental.md','airlathe/docs/live.md','airlathe/docs/midi.md',
            'airlathe/docs/monitor.md','airlathe/docs/processors.md','airlathe/docs/revisions.md',
            'airlathe/docs/sandbox.md','airlathe/docs/session.md','airlathe/docs/storage.md',
            'airlathe/docs/transport.md','airlathe/docs/validation.md','airlathe/docs/vst3.md',
            'endpin/AGENTS.md','endpin/README.md','endpin/docs/alignment.md',
            'endpin/docs/arrangement.md','endpin/docs/authoring.md','endpin/docs/listening.md',
            'endpin/docs/live.md','endpin/docs/mixer.md','endpin/docs/native.md',
            'endpin/docs/notes.md','endpin/docs/output.md','endpin/docs/playback.md',
            'endpin/docs/port.md','endpin/docs/revisions.md','endpin/docs/session.md',
            'endpin/docs/workspace.md'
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
