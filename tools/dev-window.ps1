# Open the built desktop for the musician from a copy under target\dev-window,
# so later builds can replace target\release while the window stays open. The
# window starts outside the agent's session and stays open when it ends.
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
# Cargo builds for a target it's given in a folder named after that target.
$Release = if ($env:CARGO_BUILD_TARGET) {
    Join-Path $Metadata.target_directory "$([IO.Path]::GetFileName($env:CARGO_BUILD_TARGET) -replace '\.json$')\release"
} else {
    Join-Path $Metadata.target_directory 'release'
}
$Programs = @($Metadata.packages.targets | Where-Object { $_.kind -contains 'bin' } | ForEach-Object { "$($_.name).exe" })
foreach ($Program in $Programs) {
    if (!(Test-Path -LiteralPath (Join-Path $Release $Program) -PathType Leaf)) {
        throw "Missing $(Join-Path $Release $Program). Build first with cargo build --workspace --release --locked."
    }
}
$Dev = Join-Path $Metadata.target_directory 'dev-window'
# Copies live only in a folder of their own, never through a link to one.
$Link = [IO.FileAttributes]::ReparsePoint
if ((Test-Path -LiteralPath $Dev) -and ((Get-Item -LiteralPath $Dev -Force).Attributes -band $Link)) {
    throw "$Dev is a link or junction. Make it a folder of its own."
}
# Each copy lists the programs copied into it, and only those are deleted.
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
# Delete earlier copies that nothing runs from, never a folder, a list or a
# file through a link. One written in the last minute may belong to another
# launch that hasn't started its window yet. A copy that holds files of its
# own keeps them and stays.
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
# The list comes first, so a copy cut short can still be deleted later.
[IO.File]::WriteAllLines((Join-Path $Copy $List), [string[]] $Programs)
foreach ($Program in $Programs) {
    Copy-Item -LiteralPath (Join-Path $Release $Program) -Destination $Copy
}
$Desktop = Join-Path $Copy 'philoop.exe'
# The window plays and compiles with its own helpers, even where the user's
# settings point Philoop at others, such as the ones a rebuild replaces.
$Settings = "set `"PHILOOP_HOME=$PhiloopHome`""
foreach ($Helper in @{ PHILOOP_OUTPUT = 'philoop-output.exe'; PHILOOP_PYTHON_COMPILER = 'philoop-python.exe' }.GetEnumerator()) {
    $Path = Join-Path $Copy $Helper.Value
    if (Test-Path -LiteralPath $Path -PathType Leaf) { $Settings += " && set `"$($Helper.Key)=$Path`"" }
}
# A process WMI creates belongs to no agent's job. Without delayed expansion
# cmd leaves a ! in a path alone.
$Line = "cmd.exe /d /v:off /s /c `"$Settings && start `"`" `"$Desktop`"`""
$Started = Invoke-CimMethod -ClassName Win32_Process -MethodName Create -Arguments @{ CommandLine = $Line; CurrentDirectory = $Copy }
if ($Started.ReturnValue -ne 0) { throw "Windows did not start the desktop (Win32_Process.Create returned $($Started.ReturnValue))." }
"Opening $Desktop with PHILOOP_HOME=$PhiloopHome."
