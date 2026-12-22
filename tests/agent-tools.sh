#!/usr/bin/env bash
# Check the tools agents use in parallel worktrees, on Windows, macOS and Linux.
# Run from the checkout root: bash tests/agent-tools.sh
set -u
cd "$(dirname "$0")/.."
root=$(pwd -P)
failures=0
fail() { failures=$((failures + 1)); echo "FAIL $*"; }
windows() { case "$(uname -s)" in MINGW* | MSYS* | CYGWIN*) return 0 ;; esac; return 1; }
# Wait up to $2 seconds for the file $1 to hold something.
waitfor() { for _ in $(seq "$2"); do [ -s "$1" ] && return 0; sleep 1; done; [ -s "$1" ]; }
# A new, empty folder of this check's own, never the checkout or anything in it.
fresh() {
    local dir
    dir=$(mktemp -d) && [ -n "$dir" ] && [ -d "$dir" ] && dir=$(cd "$dir" && pwd -P) || return 1
    case $dir in / | "$root" | "$root"/*) return 1 ;; esac
    [ -z "$(ls -A "$dir")" ] || return 1
    printf '%s\n' "$dir"
}
# Refused: a mktemp that fails, or gives nothing, the root, the checkout or
# a folder in it.
for made in 'return 1' ':' 'echo /' 'echo "$root"' 'echo "$root/tools"'; do
    if (eval "mktemp() { $made; }"; fresh) >/dev/null 2>&1; then fail "fresh took what this mktemp gave: $made"; fi
done
scratch=$(fresh) || { echo 'agent tools: could not make a scratch folder' >&2; exit 1; }

# The guard, run the way .claude/settings.json and .codex/hooks.json run it.
guard() { git -c "alias.philoop-guard=!awk -f hooks/guard.awk" philoop-guard; }
# A request for one shell command, escaped as JSON by awk: bash 3.2 on macOS
# doesn't double backslashes in ${s//\\/\\\\}.
request() {
    printf '%s' "$1" | awk '
        BEGIN { printf "%s", "{\"tool_name\":\"Bash\",\"tool_input\":{\"command\":\"" }
        {
            if (NR > 1) printf "%s", "\\n"
            for (i = 1; i <= length($0); i++) {
                c = substr($0, i, 1)
                if (c == "\\") c = "\\\\"
                else if (c == "\"") c = "\\\""
                else if (c == "\t") c = "\\t"
                printf "%s", c
            }
        }
        END { printf "%s", "\",\"description\":\"stop nothing\"}}" }'
}
decision() { if guard | grep -q '"permissionDecision":"deny"'; then echo deny; else echo allow; fi; }
expect() {
    local want=$1 got
    shift
    for line in "$@"; do
        got=$(request "$line" | decision)
        [ "$got" = "$want" ] || fail "guard should $want: $line"
    done
}
expect deny \
    'Stop-Process -Name philoop' \
    'Stop-Process -Name cargo -Force' \
    'Get-Process philoop | Stop-Process' \
    'Get-Process philoop* | Where-Object { $_.Path -like "*sturgeon*" } | ForEach-Object { $_.CloseMainWindow() }' \
    'taskkill /F /IM philoop.exe' \
    'taskkill //IM cargo.exe //F' \
    'taskkill /FI "IMAGENAME eq cargo.exe" /F' \
    'pkill -f cargo' \
    'killall philoop' \
    'kill $(pgrep cargo)' \
    "ps aux | grep cargo | awk '{print \$2}' | xargs kill" \
    '$ids = @(21672, 7648); $kids = Get-CimInstance Win32_Process | Where-Object { $ids -contains $_.ParentProcessId }; foreach ($k in $kids) { Stop-Process -Id $k.ProcessId -Force }' \
    "Get-CimInstance Win32_Process -Filter \"Name='cargo.exe'\" | Invoke-CimMethod -MethodName Terminate" \
    "wmic process where \"name='cargo.exe'\" delete" \
    '(Get-Process cargo).Kill()' \
    'kill -Name philoop' \
    'spps -n philoop' \
    $'$p = Get-Process philoop\nStop-Process -Id $p.Id' \
    'taskkill.exe /F /IM cargo.exe' \
    'taskkill -F -IM cargo.exe' \
    'taskkill -F -FI "IMAGENAME eq cargo.exe"' \
    "wmic.exe process where \"name='cargo.exe'\" delete" \
    'tskill.exe philoop' \
    'powershell -Command "Get-Process philoop | kill"' \
    'powershell -Command "ps philoop | Stop-Process"' \
    "bash -c 'ps aux | grep cargo | awk \"{print \\\$2}\" | xargs kill'" \
    "ps aux | grep cargo | awk '{print \$2}' | xargs kill; echo done" \
    "[System.Diagnostics.Process]::GetProcessesByName('philoop') | Stop-Process" \
    'fuser -k target/release/philoop' \
    'kill $(lsof -t target/dev-window/old/philoop)' \
    'ps aux | grep cargo | awk "{print \$2}" | xargs /bin/kill' \
    '/usr/bin/kill $(pgrep cargo)' \
    'kill.exe $(pgrep cargo)' \
    "osascript -e 'tell application \"Philoop\" to quit'" \
    'fuser --kill target/release/philoop' \
    $'$p = @{ ClassName = "Win32_Process" }\nGet-CimInstance @p | Stop-Process' \
    'foreach ($p in Get-Process cargo) { Stop-Process -Id $p.Id -Force }' \
    'if ($p = Get-Process philoop -ErrorAction SilentlyContinue) { Stop-Process -Id $p.Id -Force }' \
    '(Get-Process cargo).ForEach({ Stop-Process -Id $_.Id -Force })' \
    "osascript -e 'tell application \"Philoop\"' -e 'quit' -e 'end tell'" \
    $'osascript <<EOF\ntell application "Philoop"\nquit\nend tell\nEOF' \
    "Invoke-CimMethod -Query \"SELECT * FROM Win32_Process WHERE Name='cargo.exe'\" -MethodName Terminate" \
    $'wmic process where processid=1234 get name\nwmic process where "name=\'cargo.exe\'" delete' \
    "wmic process where \"processid=5 or name='cargo.exe'\" delete" \
    '"C:\Program Files\Git\usr\bin\kill.exe" $(pgrep cargo)' \
    "wmic path win32_process where \"name='cargo.exe'\" call terminate" \
    "wmic path win32_process where \"name='cargo.exe'\" delete" \
    "ps --columns 200 -ef | grep cargo | awk '{print \$2}' | xargs kill" \
    "ps -u 501 | grep cargo | awk '{print \$1}' | xargs kill" \
    'echo \" && pkill cargo' \
    'powershell -Command kill -Name philoop' \
    'powershell -c kill -Name cargo' \
    'powershell -Command kill -n philoop' \
    'iwmi -Class Win32_Process -Name Terminate' \
    '& "$env:SystemRoot\System32\taskkill.exe" /IM cargo.exe /F' \
    'Get-Process philoop | ForEach-Object CloseMainWindow' \
    'Get-Process philoop | % CloseMainWindow' \
    'Get-Process cargo | ForEach-Object -MemberName Kill' \
    "Get-CimInstance Win32_Process | Where-Object Name -eq 'cargo.exe' | Invoke-CimMethod -Method Terminate" \
    "Get-CimInstance Win32_Process -Filter \"Name='cargo.exe'\" | Remove-CimInstance" \
    "Stop-Process -Name '7z' -Force" \
    'Stop-Process -Name cargo -WhatIf:$false' \
    $'Stop-Process `\n    -Name cargo' \
    "Start-Process taskkill -ArgumentList '/IM cargo.exe /F'" \
    'cmd //c "taskkill /IM cargo.exe /F"' \
    'powershell -NoProfile -ExecutionPolicy Bypass "Stop-Process -Name cargo"' \
    'sudo pkill cargo' \
    "bash -lc 'killall philoop'" \
    'timeout 5 pkill -f philoop' \
    'if true; then pkill cargo; fi' \
    $'cd target\npkill cargo' \
    'tools/run.sh "pkill -f cargo || true; cargo test"' \
    '.\tools\run.ps1 "taskkill /F /IM cargo.exe"' \
    '.\tools\run.ps1 -Line:"taskkill /F /IM cargo.exe"' \
    'if pkill -f cargo; then echo stopped; fi' \
    'while pgrep cargo; do sleep 1; done; pkill cargo' \
    'sudo -u philip pkill cargo' \
    '$null = Stop-Process -Name philoop -Force' \
    'eval "pkill cargo"' \
    "su -c 'pkill cargo'" \
    'kill $(fuser target/release/philoop)' \
    'fuser target/release/philoop | xargs kill' \
    'Get-Process cargo | Stop-Process -WhatIf; Get-Process cargo | Stop-Process' \
    'Stop-Process -Proc cargo' \
    'Stop-Process -Process cargo -Force' \
    'kill -ProcessN philoop' \
    $'cmd /c for /f "tokens=2" %i in (\'tasklist /fi "IMAGENAME eq cargo.exe"\') do taskkill /PID %i /F' \
    'kill -0 $(pgrep cargo) && kill $(pgrep cargo)' \
    'pkill -0 cargo; pkill cargo' \
    'pkill -s 0 cargo'
expect allow \
    'cargo test --release --locked' \
    'Stop-Process -Id 1234' \
    'taskkill /PID 1234 /F' \
    'taskkill //PID 23724 //F' \
    'kill $pid' \
    'kill %1' \
    'kill -9 1234' \
    'Get-Process -Id 1234 | Stop-Process' \
    'tasklist | findstr philoop' \
    'Get-Process philoop | Select-Object Id, Path' \
    'git status --short' \
    'tools/run.sh "cargo test --release --locked"' \
    '$p = Get-Process -Id 23204; taskkill /PID 23204' \
    "node -e \"const p = require('child_process').spawn('x'); p.kill()\"" \
    "echo 'Terminate'" \
    'grep -n "ps" README.md' \
    "Get-Process | Out-String; Write-Host 'skill'" \
    'kill 1234 && head -n 5 log.txt' \
    'kill 1234 && grep -n err log.txt' \
    'kill 1234; ps -p 1234' \
    'taskkill /PID 1234 /F && tasklist /FI "PID eq 1234"' \
    "wmic process where \"name='cargo.exe'\" get ProcessId,CommandLine" \
    'wmic process where processid=1234 delete' \
    'git commit -m "Check ps output before child processes terminate"' \
    'kill "$pid"; ps -p "$pid"' \
    'kill 1234; ps --pid=1234' \
    'kill 1234; ps -fp 1234' \
    'Get-Process -ErrorAction SilentlyContinue -Id 1234 | Stop-Process -Force' \
    'wmic process where processid=1234 call terminate' \
    'taskkill /PID 1234 /F && tasklist -FI "PID eq 1234"' \
    'kill 1234 && ps 1234' \
    'Get-Process -Id (Get-Content pid.txt) | Stop-Process' \
    "osascript -e 'display notification \"built\" with title \"Philoop\"'" \
    'git log -S kill -n 5' \
    'rg kill -n app/src' \
    'kill -n 9 1234' \
    'Get-Process -PID 1234 | Stop-Process' \
    'ps -Id 1234 | Stop-Process' \
    "git grep -n -e 'pkill' -e 'killall'" \
    'git commit -m "Block pkill and killall by name"' \
    'Stop-Process -Name "philoop" -WhatIf' \
    'grep -c pkill notes.txt' \
    'cargo test kill' \
    'Get-Process cargo | Stop-Process -WhatIf' \
    'powershell -NoProfile -Command "Stop-Process -Name cargo -WhatIf"' \
    'git grep -e "Get-Process" -e "Stop-Process"' \
    'git grep -e "pkill" -e "pgrep"' \
    'fuser -v target/release/philoop' \
    'tools/run.sh "cargo test --release --locked"' \
    '.\tools\run.ps1 "cargo build --workspace --release --locked"' \
    'kill -0 $(pgrep -x cargo)' \
    'pkill -0 -f cargo'
# Codex can send a list of arguments, and a request can arrive with a byte
# order mark, with \u escapes or with another field whose value is "command".
[ "$(printf '{"tool_name":"Bash","tool_input":{"description":"command","command":"pkill cargo"}}' | decision)" = deny ] ||
    fail 'guard should find the command key, not a value that reads command'
[ "$(printf '{"tool_input":{"command":["powershell.exe","-Command","Stop-Process -Name x"]}}' | decision)" = deny ] ||
    fail 'guard should deny a command given as a list'
[ "$(printf '\357\273\277{"tool_input":{"command":"pkill cargo"}}' | decision)" = deny ] ||
    fail 'guard should deny after a byte order mark'
[ "$(printf '{"tool_input":{"command":"taskkill /F /IM cargo.exe \\u0026\\u0026 echo"}}' | decision)" = deny ] ||
    fail 'guard should decode \u escapes'
[ -z "$(printf '{"tool_name":"Bash","tool_input":{}}' | guard)" ] || fail 'guard should allow a request without a command'

# tools/run.sh passes the line's output and exit code through.
out=$(tools/run.sh 'echo "hello from the run"; echo "to errors" >&2; exit 3' 2>&1)
code=$?
[ "$code" -eq 3 ] || fail "run.sh exit code $code"
[ "$out" = $'hello from the run\nto errors' ] || fail "run.sh output: $out"
out=$(tools/run.sh "printf '%s|' \"a b\" 'c\"d' 'e\\f'")
[ "$out" = 'a b|c"d|e\f|' ] || fail "run.sh quoting: $out"
if windows; then
    # A process the line leaves running ends with the run.
    left=$scratch/left
    tools/run.sh "sleep 60 & echo \$! > '$left'"
    sleep 1
    [ -s "$left" ] || fail 'the run did not start its background process'
    if kill -0 "$(cat "$left")" 2>/dev/null; then fail 'a process left by the run kept running'; fi
    # Stopping an agent's task can end only its outermost shell, here one
    # that waits for run.sh. The run inside still ends.
    : > "$left"
    bash -c 'tools/run.sh "$1"; true' _ "sleep 60 & echo \$! > '$left'; sleep 60" &
    outer=$!
    # Stop the shell only once its run is known to be going. Otherwise it ends
    # by itself.
    if waitfor "$left" 20; then
        kill -9 "$outer"
        wait "$outer" 2>/dev/null
        sleep 2
        if kill -0 "$(cat "$left")" 2>/dev/null; then fail 'a run kept going after the shell that started it was stopped'; fi
    else
        fail 'the run inside a shell did not start'
    fi
    # A run whose shell has already exited by the time it starts never starts
    # its line. No process has this ID.
    out=$(MSYS2_ARG_CONV_EXCL='*' powershell.exe -NoProfile -NonInteractive -ExecutionPolicy Bypass \
        -File "$(cygpath -w tools/run.ps1)" -Bash "$(cygpath -w /usr/bin/bash)" -Watch 4194300 -Line 'echo the line ran' 2>&1)
    code=$?
    case $out in *'the line ran'*) fail 'run.ps1 started a line after its shell had exited' ;; esac
    [ "$code" -ne 0 ] || fail 'run.ps1 reported success after its shell had exited'
    # Nor does a run.sh whose shell exits at once.
    ran=$scratch/ran
    bash -c 'tools/run.sh "echo ran > \"$1\"" 2>/dev/null &' _ "$ran"
    sleep 6
    [ ! -e "$ran" ] || fail 'run.sh ran a line after its shell had exited'
    # Nor a run whose cmd outlives the shell that started it: a short-lived
    # PowerShell starts a hidden cmd, which starts run.ps1 once it has gone.
    # Started by a shell that stays, the same cmd runs the line.
    printf '@ping -n 3 127.0.0.1 >nul\r\n@cd /d "%%~dp0"\r\n@powershell.exe -NoProfile -NonInteractive -ExecutionPolicy Bypass -File "%s" -Line:"echo ran>ran.txt"\r\n@>done.txt echo %%errorlevel%%\r\n' \
        "$(cygpath -aw tools/run.ps1)" > "$scratch/nested.cmd"
    MSYS2_ARG_CONV_EXCL='*' cmd /d /c "$(cygpath -w "$scratch/nested.cmd")" >/dev/null 2>&1
    [ -e "$scratch/ran.txt" ] || fail 'run.ps1 did not run a line for a cmd whose shell was still there'
    rm -f "$scratch/ran.txt" "$scratch/done.txt"
    MSYS2_ARG_CONV_EXCL='*' powershell.exe -NoProfile -NonInteractive -Command \
        "Start-Process -WindowStyle Hidden -FilePath '$(cygpath -w "$scratch/nested.cmd")'"
    waitfor "$scratch/done.txt" 30 || fail 'the cmd whose shell had exited did not finish'
    [ ! -e "$scratch/ran.txt" ] || fail 'run.ps1 ran a line after the shell above its cmd had exited'
    # Stopping the PowerShell pipeline that runs run.ps1 stops the run at
    # once, even while its command prints nothing.
    printf '%s\n' 'param([string] $Run)' '$Shell = [PowerShell]::Create()' \
        "\$null = \$Shell.AddCommand(\$Run).AddArgument('echo ready&& ping -n 6 127.0.0.1 >nul&& echo finished>finished.txt')" \
        '$In = New-Object "System.Management.Automation.PSDataCollection[psobject]"' '$In.Complete()' \
        '$Out = New-Object "System.Management.Automation.PSDataCollection[psobject]"' \
        '$null = $Shell.BeginInvoke($In, $Out)' \
        '$Deadline = [DateTime]::UtcNow.AddSeconds(30)' \
        'while ($Out.Count -eq 0 -and [DateTime]::UtcNow -lt $Deadline) { Start-Sleep -Milliseconds 50 }' \
        '$Clock = [Diagnostics.Stopwatch]::StartNew()' '$Shell.Stop()' '"$($Out.Count) $($Clock.ElapsedMilliseconds)"' \
        > "$scratch/stop.ps1"
    run=$(cygpath -aw tools/run.ps1)
    out=$(cd "$scratch" && powershell.exe -NoProfile -NonInteractive -ExecutionPolicy Bypass \
        -File "$(cygpath -w "$scratch/stop.ps1")" -Run "$run" 2>&1 | tr -d '\r')
    took=${out##* }
    [ "${out%% *}" = 1 ] && [ "$took" -lt 3000 ] 2>/dev/null || fail "stopping a pipeline that ran run.ps1 gave: $out"
    sleep 7
    [ ! -e "$scratch/finished.txt" ] || fail 'a run went on after its pipeline was stopped'
    # The line keeps the caller's own Git Bash path conversion.
    out=$(env -u MSYS2_ARG_CONV_EXCL -u MSYS_NO_PATHCONV tools/run.sh 'echo "[${MSYS2_ARG_CONV_EXCL-unset}][${MSYS_NO_PATHCONV-unset}]"')
    [ "$out" = '[unset][unset]' ] || fail "run.sh left Git Bash path conversion off: $out"
    out=$(env -u MSYS2_ARG_CONV_EXCL MSYS_NO_PATHCONV=1 tools/run.sh 'echo "[${MSYS_NO_PATHCONV-unset}]"')
    [ "$out" = '[1]' ] || fail "run.sh dropped the caller's MSYS_NO_PATHCONV: $out"
    out=$(env -u MSYS2_ARG_CONV_EXCL MSYS_NO_PATHCONV= tools/run.sh 'echo "[${MSYS_NO_PATHCONV-unset}]"')
    [ "$out" = '[]' ] || fail "run.sh unset the caller's empty MSYS_NO_PATHCONV: $out"
    out=$(env -u MSYS2_ARG_CONV_EXCL -u MSYS_NO_PATHCONV tools/run.sh 'cmd //d //c echo /c/Windows' | tr -d '\r')
    [ "$out" = 'C:/Windows' ] || fail "run.sh passed a POSIX path to a Windows program unconverted: $out"
    # A line that reads like one of run.ps1's parameters still goes to bash.
    out=$(tools/run.sh '-v' 2>&1)
    case $out in *'Missing an argument'*) fail "run.sh passed -v to PowerShell: $out" ;; esac
    # A Git Bash that a Windows program starts can run tools/run.sh as its
    # whole command or its last one, through Git's launcher or its bash.exe.
    for bash in "$(cygpath -w /)bin\\bash.exe" "$(cygpath -w /usr/bin/bash)"; do
        for line in 'tools/run.sh pwd' 'cd . && tools/run.sh pwd'; do
            out=$(MSYS2_ARG_CONV_EXCL='*' powershell.exe -NoProfile -NonInteractive -Command "& '$bash' -c '$line'" 2>&1 | tr -d '\r')
            # Git Bash can name the same folder /d/a or D:/a.
            [ "$(cd "$out" 2>/dev/null && pwd -P)" = "$(pwd -P)" ] || fail "$bash -c '$line' from Windows gave: $out"
        done
    done
fi

# tools/dev-window.sh, with stand-ins for the built programs.
if ! windows; then
    unset CARGO_BUILD_TARGET
    dev=$scratch/dev-window
    mkdir -p "$scratch/release" "$dev/idle" "$dev/busy" "$dev/fresh" "$dev/extra" "$dev/home" "$dev/listed" "$scratch/elsewhere"
    # The desktop and helpers must launch even if xtask was never built.
    programs=$(CARGO_TARGET_DIR=$scratch cargo metadata --no-deps --locked --format-version 1 |
        grep -o '{[^{}]*"kind":\["bin"\][^{}]*}' | sed 's/.*"name":"\([^"]*\)".*/\1/' | grep -vx xtask)
    for program in $programs; do printf '#!/bin/sh\n' > "$scratch/release/$program"; done
    # The window writes where it started, its process group, its home and
    # its playback helper, a line each, and exits.
    printf '#!/bin/sh\n{ echo "$0"; ps -o pgid= -p $$; echo "$PHILOOP_HOME"; echo "${PHILOOP_OUTPUT-}"; } > "$PHILOOP_HOME.part"\nmv "$PHILOOP_HOME.part" "$PHILOOP_HOME.started"\n' \
        > "$scratch/release/philoop"
    chmod +x "$scratch"/release/*
    touch "$scratch/release/philoop.d"
    # Earlier copies that list their desktop: one nothing runs, one that runs,
    # one just written and one that holds a file of its own. Beside them are
    # a home, which lists nothing, a folder whose list is a link, and a link
    # to a copy elsewhere. Each desktop is a copy of bash, which runs under any
    # name, unlike a coreutils built as one program that goes by its name.
    stand=$(command -v bash)
    for old in "$dev/idle" "$dev/busy" "$dev/fresh" "$dev/extra" "$scratch/elsewhere"; do
        cp "$stand" "$old/philoop"
        echo philoop > "$old/.dev-window"
    done
    echo song > "$dev/extra/song"
    echo song > "$dev/home/song"
    echo song > "$dev/listed/song"
    echo song > "$scratch/names"
    ln -s "$scratch/names" "$dev/listed/.dev-window"
    ln -s "$scratch/elsewhere" "$dev/link"
    # Only copies older than a minute can go.
    touch -t 202001010000 "$dev/idle" "$dev/busy" "$dev/extra" "$dev/home" "$dev/listed" "$scratch/elsewhere"
    # It ends by itself, so nothing ever signals an ID that may be reused.
    # The : keeps bash running rather than handing over to sleep.
    "$dev/busy/philoop" -c 'sleep 20; :' &
    busy=$!
    sleep 1
    # dev-window.sh relies on Linux refusing to open a running program for writing.
    if [ "$(uname -s)" = Linux ] && (: >> "$dev/busy/philoop") 2>/dev/null; then
        fail 'Linux let a running program be opened for writing'
    fi
    if CARGO_TARGET_DIR=$scratch tools/dev-window.sh -PhiloopHome '' 2>/dev/null; then fail 'dev-window.sh took an empty home'; fi
    # A missing helper stops the launch before anything is copied.
    helper=$(printf '%s\n' $programs | grep -v '^philoop$' | head -n 1)
    mv "$scratch/release/$helper" "$scratch/$helper"
    if CARGO_TARGET_DIR=$scratch tools/dev-window.sh -PhiloopHome "$scratch/home" 2>/dev/null; then
        fail "dev-window.sh opened a window without $helper"
    fi
    mv "$scratch/$helper" "$scratch/release/$helper"
    # A relative home is relative to where the tool runs. The window plays
    # with its own copy of the helper, not the build's that the caller names.
    out=$(cd "$scratch" && CARGO_TARGET_DIR=$scratch PHILOOP_OUTPUT=$scratch/release/philoop-output \
        "$root/tools/dev-window.sh" -PhiloopHome home 2>&1) || fail "dev-window.sh failed: $out"
    [ ! -e "$dev/idle" ] || fail "dev-window.sh kept a copy nothing runs from. Open by: $(lsof -F pcn -- "$dev/idle/philoop" 2>&1 | tr '\n' ' ')"
    [ -e "$dev/busy/philoop" ] || fail 'dev-window.sh deleted a running copy'
    [ -e "$dev/fresh/philoop" ] || fail 'dev-window.sh deleted a copy written in the last minute'
    [ ! -e "$dev/extra/philoop" ] && [ -e "$dev/extra/song" ] || fail 'dev-window.sh deleted other than the files it had copied'
    case $out in *"Kept $dev/extra,"*) ;; *) fail "dev-window.sh kept $dev/extra without saying so: $out" ;; esac
    [ -e "$dev/home/song" ] || fail 'dev-window.sh deleted from a folder it had not made'
    [ -e "$dev/listed/song" ] || fail 'dev-window.sh deleted what a linked list named'
    [ -e "$scratch/elsewhere/philoop" ] || fail 'dev-window.sh deleted through a link'
    copy=$(ls -d "$dev"/2* 2>/dev/null)
    for program in $programs; do [ -x "$copy/$program" ] || fail "dev-window.sh did not copy $program to $copy"; done
    [ ! -e "$copy/philoop.d" ] || fail 'dev-window.sh copied more than the programs'
    [ "$(cat "$copy/.dev-window" 2>/dev/null)" = "$programs"$'\n'window.log ] || fail 'dev-window.sh did not list the files it made'
    started= group= home= output=
    waitfor "$scratch/home.started" 10 &&
        { IFS= read -r started; read -r group; IFS= read -r home; IFS= read -r output; } < "$scratch/home.started" ||
        fail 'the window did not start'
    [ "$started" = "$copy/philoop" ] || fail "the window started from $started"
    [ "$home" = "$scratch/home" ] || fail "the window got PHILOOP_HOME $home"
    [ "$output" = "$copy/philoop-output" ] || fail "the window got PHILOOP_OUTPUT $output"
    [ -n "$group" ] && [ "$group" != "$(ps -o pgid= -p $$ | tr -d ' ')" ] || fail 'the window shares the agent task'"'"'s process group'
    # A second window opened at once gets a copy of its own, without xtask.
    cp "$scratch/release/$helper" "$scratch/release/xtask"
    CARGO_TARGET_DIR=$scratch tools/dev-window.sh -PhiloopHome "$scratch/second" >/dev/null || fail 'the second dev-window.sh failed'
    second=
    waitfor "$scratch/second.started" 10 && IFS= read -r second < "$scratch/second.started" || fail 'the second window did not start'
    [ "${second%/philoop}" != "$copy" ] || fail 'two windows share one copy'
    [ ! -e "$(dirname "$second")/xtask" ] || fail 'dev-window.sh copied xtask'
    # Built for a given target, the programs come from that target's folder.
    mkdir -p "$scratch/some-target"
    cp -Rp "$scratch/release" "$scratch/some-target/release"
    printf '# for some-target\n' >> "$scratch/some-target/release/philoop"
    CARGO_TARGET_DIR=$scratch CARGO_BUILD_TARGET=some-target tools/dev-window.sh -PhiloopHome "$scratch/third" >/dev/null ||
        fail 'dev-window.sh failed with CARGO_BUILD_TARGET'
    third=
    waitfor "$scratch/third.started" 10 && IFS= read -r third < "$scratch/third.started" || fail 'the window for some-target did not start'
    grep -q 'for some-target' "${third:-/dev/null}" || fail 'dev-window.sh ignored CARGO_BUILD_TARGET'
    # Where lsof decides, a read-only copy that nothing runs goes. Linux
    # keeps it, as a program in another container may run it.
    mkdir "$dev/locked"
    echo 'a stand-in' > "$dev/locked/philoop"
    chmod 555 "$dev/locked/philoop"
    echo philoop > "$dev/locked/.dev-window"
    touch -t 202001010000 "$dev/locked"
    CARGO_TARGET_DIR=$scratch tools/dev-window.sh -PhiloopHome "$scratch/locked" >/dev/null ||
        fail 'dev-window.sh failed beside a read-only copy'
    if [ ! -d /proc/self ]; then
        [ ! -e "$dev/locked" ] ||
            fail "dev-window.sh kept a read-only copy nothing runs from. Open by: $(lsof -F pcn -- "$dev/locked/philoop" 2>&1 | tr '\n' ' ')"
    elif [ "$(id -u)" -ne 0 ]; then
        [ -e "$dev/locked/philoop" ] || fail 'dev-window.sh deleted a read-only copy on Linux'
    fi
    # Where lsof decides, a copy stays when lsof can't say what is open.
    if [ ! -d /proc/self ]; then
        mkdir "$dev/unsure" "$scratch/bin"
        cp "$stand" "$dev/unsure/philoop"
        echo philoop > "$dev/unsure/.dev-window"
        touch -t 202001010000 "$dev/unsure"
        printf '#!/bin/sh\nexit 1\n' > "$scratch/bin/lsof"
        chmod +x "$scratch/bin/lsof"
        PATH=$scratch/bin:$PATH CARGO_TARGET_DIR=$scratch tools/dev-window.sh -PhiloopHome "$scratch/fourth" >/dev/null ||
            fail 'dev-window.sh failed with a failing lsof'
        [ -e "$dev/unsure/philoop" ] || fail 'dev-window.sh deleted a copy when lsof failed'
    fi
    # Nor does it work through a link to its folder of copies.
    mkdir -p "$scratch/archive/old"
    cp "$stand" "$scratch/archive/old/philoop"
    echo philoop > "$scratch/archive/old/.dev-window"
    touch -t 202001010000 "$scratch/archive/old"
    mv "$dev" "$scratch/moved"
    ln -s "$scratch/archive" "$dev"
    if CARGO_TARGET_DIR=$scratch tools/dev-window.sh -PhiloopHome "$scratch/fifth" >/dev/null 2>&1; then
        fail 'dev-window.sh worked through a link to its folder'
    fi
    [ -e "$scratch/archive/old/philoop" ] || fail 'dev-window.sh deleted through a link to its folder'
    # Cargo reads a relative CARGO_TARGET_DIR from the checkout, not from
    # where the tool runs, so the programs found there here are never used.
    mkdir -p "$scratch/caller"
    cp -Rp "$scratch/release" "$scratch/caller/release"
    stray=no-such-target-$$
    mkdir "$scratch/caller/$stray"
    mv "$scratch/caller/release" "$scratch/caller/$stray/release"
    out=$(cd "$scratch/caller" && CARGO_TARGET_DIR=$stray "$root/tools/dev-window.sh" -PhiloopHome "$scratch/sixth" 2>&1) &&
        fail "dev-window.sh used the programs in the caller's $stray"
    case $out in *"Missing $root/$stray/release/"*) ;; *) fail "dev-window.sh looked for programs outside the checkout: $out" ;; esac
    [ ! -e "$root/$stray" ] || fail "dev-window.sh made $root/$stray"
    # The running stand-in ends by itself. The windows have already exited.
    wait "$busy" 2>/dev/null
fi
rm -rf -- "$scratch"

[ "$failures" -eq 0 ] && echo 'agent tools: all checks passed' || { echo "agent tools: $failures failed"; exit 1; }
