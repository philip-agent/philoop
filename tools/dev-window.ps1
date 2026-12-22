[CmdletBinding()]
param([string] $PhiloopHome)
$ErrorActionPreference = 'Stop'
if ($PSBoundParameters.ContainsKey('PhiloopHome') -and !$PhiloopHome) { throw 'Give -PhiloopHome a folder, or leave it out.' }
$Repo = Split-Path -Parent $PSScriptRoot
# Cargo reads its settings and a relative CARGO_TARGET_DIR from where it
# runs, so it runs in this checkout, as in dev-window.sh.
Push-Location -LiteralPath $Repo
try { $Metadata = cargo metadata --no-deps --locked --format-version 1 | ConvertFrom-Json } finally { Pop-Location }
if ($LASTEXITCODE) { throw 'Cargo metadata failed.' }
$Release = if ($env:CARGO_BUILD_TARGET) {
    Join-Path $Metadata.target_directory "$([IO.Path]::GetFileName($env:CARGO_BUILD_TARGET) -replace '\.json$')\release"
} else {
    Join-Path $Metadata.target_directory 'release'
}
$Programs = @($Metadata.packages.targets | Where-Object { $_.kind -contains 'bin' -and $_.name -cne 'xtask' } | ForEach-Object { "$($_.name).exe" })
foreach ($Program in $Programs) {
    if (!(Test-Path -LiteralPath (Join-Path $Release $Program) -PathType Leaf)) {
        throw "Missing $(Join-Path $Release $Program). Build first with cargo build --workspace --release --locked."
    }
}
$Dev = Join-Path $Metadata.target_directory 'dev-window'
$Link = [IO.FileAttributes]::ReparsePoint
if ((Test-Path -LiteralPath $Dev) -and ((Get-Item -LiteralPath $Dev -Force).Attributes -band $Link)) {
    throw "$Dev is a link or junction. Make it a folder of its own."
}
$List = '.dev-window'
$PhiloopHome = if ($PhiloopHome) {
    $ExecutionContext.SessionState.Path.GetUnresolvedProviderPathFromPSPath($PhiloopHome)
} else {
    Join-Path $env:LOCALAPPDATA "Philoop-$(Split-Path -Leaf $Repo)"
}
# cmd expands %NAME% even inside quotes, and a quote or a control character
# would break its quoted arguments. Check before touching anything.
if ("$PhiloopHome$Dev" -match '[%"\x00-\x1f]') {
    throw "cmd can't take a %, a quote or a control character in $PhiloopHome or $Dev. Choose a home and a checkout path without them."
}
foreach ($Old in @(Get-ChildItem -LiteralPath $Dev -Directory -ErrorAction SilentlyContinue)) {
    $Listed = Join-Path $Old.FullName $List
    if ($Old.Attributes -band $Link) { continue }
    if (!(Test-Path -LiteralPath $Listed -PathType Leaf) -or ((Get-Item -LiteralPath $Listed -Force).Attributes -band $Link)) { continue }
    if ($Old.LastWriteTime -gt (Get-Date).AddMinutes(-1)) { continue }
    # The desktop comes first. Windows won't open a running program's file
    # for writing, though it lets its folder be renamed, so an open window
    # stops the check there and its helpers are never held even briefly.
    $Files = @(Get-Content -LiteralPath $Listed | Where-Object { $_ -match '^[A-Za-z0-9_][A-Za-z0-9_.-]*$' } |
        Sort-Object { $_ -ne 'philoop.exe' } | ForEach-Object { Join-Path $Old.FullName $_ } |
        Where-Object { (Test-Path -LiteralPath $_ -PathType Leaf) -and !((Get-Item -LiteralPath $_ -Force).Attributes -band $Link) })
    $Running = $false
    foreach ($File in $Files) {
        try { [IO.File]::Open($File, 'Open', 'ReadWrite', 'None').Dispose() } catch { $Running = $true; break }
    }
    if ($Running) { continue }
    try {
        foreach ($File in $Files) { Remove-Item -LiteralPath $File -Force }
        Remove-Item -LiteralPath $Listed -Force
        if (@(Get-ChildItem -LiteralPath $Old.FullName -Force).Count) {
            Write-Warning "Kept $($Old.FullName), which holds files no launch copied."
            continue
        }
        # Unlike Remove-Item -Recurse, this never deletes a folder that isn't empty.
        [IO.Directory]::Delete($Old.FullName)
    } catch { Write-Warning "Kept $($Old.FullName): $($_.Exception.Message)" }
}
$Copy = Join-Path $Dev "$(Get-Date -Format 'yyyyMMdd-HHmmss-fff')-$PID"
New-Item -ItemType Directory -Path $Copy | Out-Null
[IO.File]::WriteAllLines((Join-Path $Copy $List), [string[]] $Programs)
foreach ($Program in $Programs) {
    Copy-Item -LiteralPath (Join-Path $Release $Program) -Destination $Copy
}
$Desktop = Join-Path $Copy 'philoop.exe'
$Settings = "set `"PHILOOP_HOME=$PhiloopHome`""
$OutputPath = Join-Path $Copy 'philoop-output.exe'
if (Test-Path -LiteralPath $OutputPath -PathType Leaf) { $Settings += " && set `"PHILOOP_OUTPUT=$OutputPath`"" }
# A process WMI creates belongs to no agent's job. Without delayed expansion
# cmd leaves a ! in a path alone.
$Line = "cmd.exe /d /v:off /s /c `"$Settings && start `"`" `"$Desktop`"`""
$Started = Invoke-CimMethod -ClassName Win32_Process -MethodName Create -Arguments @{ CommandLine = $Line; CurrentDirectory = $Copy }
if ($Started.ReturnValue -ne 0) { throw "Windows did not start the desktop (Win32_Process.Create returned $($Started.ReturnValue))." }
"Opening $Desktop with PHILOOP_HOME=$PhiloopHome."
