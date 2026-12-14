# Audit both locked dependency graphs, including active build scripts.
[CmdletBinding()]
param([string] $Package)
$ErrorActionPreference = 'Stop'
if ($Package) { $Package = (Resolve-Path -LiteralPath $Package).Path }
$TypedFiles = @('examples/flare.py','examples/veil.py')
$Forbidden = 'pyo3|cpython|python[-_]sys|libpython|pythonnet|rustpython-vm|maturin|setuptools|(?<![-\w])python\d*(?:\.\d+)?\.(exe|dll)|ROOMFUL_PYTHON|legacy_export|Command::new\(\s*"(python[0-9.]*|py|pip)"|(?:^|\s)(python[0-9.]*|pip[0-9.]*|py)\s+(-[a-z]|[^\s]*\.py\b)'
$Triple = (rustc -vV | Select-String '^host: ').Line.Substring(6)
function Test-LockedGraph([bool]$Compiler) {
    $Metadata = cargo metadata --locked --format-version 1 --filter-platform $Triple | ConvertFrom-Json
    if ($LASTEXITCODE) { throw 'Locked metadata failed.' }
    $Tree = cargo tree --locked -e normal,build,dev --prefix none
    if ($LASTEXITCODE) { throw 'Locked dependency tree failed.' }
    $Lock = Get-Content -LiteralPath Cargo.lock
    if (($Tree + $Lock) -match $Forbidden) { throw 'Interpreter or binding in dependency graph.' }
    if ($Metadata.resolve.nodes.features -match 'pyo3|cpython|python[-_]sys') {
        throw 'Python binding feature enabled.'
    }
    $Scripts = @($Metadata.packages.targets | Where-Object { $_.kind -contains 'custom-build' })
    foreach ($Script in $Scripts) {
        # Malachite's optional binding is behind a disabled feature. Require
        # both its feature and its dependency to be absent in this graph.
        $Pattern = $Forbidden
        if ($Compiler -and $Script.src_path -match 'malachite-nz-0\.4\.22[\\/]build\.rs\z') {
            $Pattern = $Pattern.Replace('pyo3|','')
            Write-Host 'Reviewed malachite-nz 0.4.22, enable_pyo3 disabled'
        }
        if (Select-String -LiteralPath $Script.src_path -Pattern $Pattern) {
            throw "Review build script $($Script.src_path)"
        }
    }
    foreach ($Node in $Metadata.packages) {
        if ($Node.name -match 'python|waspy') {
            if (!$Compiler -or $Node.name -notmatch '^(airlathe-python|rustpython-(ast|parser(-core|-vendored)?)|waspy)$') {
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
    $LanguageFiles = @('.gitignore','.github/workflows/rust.yml','AGENTS.md','NATIVE.md','README.md',
        'SESSION.md','audit.ps1','package.ps1','src/actions.rs','src/bench.rs','src/bridge.rs',
        'src/lib.rs','src/typed.rs','src/rehearsal/processors.rs','src/rehearsal/processors/feedback.rs',
        'src/rehearsal/processors/python.rs','tests/native.rs')
    foreach ($File in $Files) {
        if ($File -cnotin $LanguageFiles -and $File -cnotin $TypedFiles -and
            (Select-String -LiteralPath $File -Pattern 'python|\.py\b|\bpip\b|pybind|pyo3|^#!.*\bpy\b')) {
            throw "Unclassified language reference in $File"
        }
        if ($File -match '\.(py[co]?|pyw|whl|pyd|pyz|ipynb|egg|exe|dll)$|(^|/)(setup\.cfg|pyproject\.toml|requirements.*\.txt|MANIFEST\.in)$') {
            if ($File -cnotin $TypedFiles) { throw "Unexpected source or binary $File" }
            Write-Host "Optional typed DSP source $File"
        } elseif ($File -ne 'audit.ps1' -and (Select-String -LiteralPath $File -Pattern $Forbidden)) {
            throw "Review interpreter reference in $File"
        }
    }
    $Main = Test-LockedGraph $false
    $Core = @($Main.packages | Where-Object { $_.name -eq 'airlathe-core' })
    if ($Core.Count -ne 1) { throw 'Expected one audio engine.' }
    $Root = Split-Path (Split-Path $Core[0].manifest_path)
    Push-Location -LiteralPath (Join-Path $Root 'python-compiler')
    try { $null = Test-LockedGraph $true } finally { Pop-Location }
    if ($Package) {
        $Expected = $TypedFiles + @('roomful.exe','roomful-agent.exe','airlathe-audio.exe','airlathe-python.exe',
            'README.md','NATIVE.md','SESSION.md','AGENTS.md','PHILOSOPHY.md','TASKS.md','LICENSE-APACHE','LICENSE-MIT','examples/rush.json','examples/bloom.json',
            'examples/cross.json','examples/dusk.json','examples/lift.json')
        $Actual = @(Get-ChildItem -LiteralPath $Package -Force -Recurse | ForEach-Object {
            if ($_.Attributes -band [IO.FileAttributes]::ReparsePoint) { throw 'Link in package' }
            if (!$_.PSIsContainer) { $_.FullName.Substring($Package.Length + 1).Replace('\','/') }
        })
        $Delta = Compare-Object -ReferenceObject $Expected -DifferenceObject $Actual -CaseSensitive
        if ($Delta) { throw "Unexpected package contents $($Delta.InputObject)" }
        foreach ($File in $Expected) {
            $From = if ($File.EndsWith('.exe')) { Join-Path $Main.target_directory 'release' } else { $PSScriptRoot }
            if ((Get-FileHash -LiteralPath (Join-Path $From $File)).Hash -ne (Get-FileHash -LiteralPath (Join-Path $Package $File)).Hash) {
                throw "Package byte mismatch $File"
            }
        }
        Write-Host "Verified all $($Expected.Count) portable files."
    }
} finally { Pop-Location }
