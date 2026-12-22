# PreToolUse hook for Claude Code and Codex on every platform. Both run it
# through git, as `git -c "alias.philoop-guard=!awk -f hooks/guard.awk"
# philoop-guard`, so it needs only the awk that comes with Git for Windows and
# with macOS and Linux. It refuses shell commands that stop or close processes
# found by name, path, window title or command line. Every worktree runs the
# same cargo, rustc, test and desktop programs, so a name never tells whose
# process it is. Stopping one process by its ID still works.

BEGIN {
    # Where a command starts: a line, statement, group, pipeline stage or
    # command substitution, the body of cmd's for, a PowerShell assignment,
    # after a shell's -c or cmd's /c, and anywhere in the command lines of
    # PowerShell and of tools/run.sh and run.ps1, which run them. Words that
    # run the word after them can come first, with their options and values,
    # counts and variables, and so can a path or a quote before the command's
    # own name.
    at = "([\n;&|({`]|\\)[ \t]*do[ \t]|\\$[a-z_][a-z0-9_:]*[ \t]*=|(sh|su)(\\.exe)?[\"']?[ \t]([^;&|\n]*[ \t])?-[a-z]*c[ \t]"
    at = at "|(powershell|pwsh|run\\.sh|run\\.ps1)(\\.exe)?[\"']?([ \t][^;&|\n]*)?[ \t:]|cmd(\\.exe)?[\"']?[ \t]([^;&|\n]*[ \t])?//?[ck][ \t])[ \t]*"
    at = at "((sudo|doas|su|exec|eval|nohup|xargs|time|env|nice|timeout|watch|command|builtin|if|elif|while|until|then|do|else|!|\\.|start|start-process|saps|iex|invoke-expression)"
    at = at "([ \t]+(-[^ \t;&|]*([ \t]+[^- \t;&|][^ \t;&|]*)?|[0-9][^ \t;&|]*|[a-z_][a-z0-9_]*=[^ \t;&|]*))*[ \t]+|[a-z_][a-z0-9_]*=[^ \t;&|]*[ \t]+)*"
    at = at "(\"[^\"\n]*[/\\\\]|'[^'\n]*[/\\\\]|[\"']?([^ \t;&|()\"']*[/\\\\])?)"
}

{ request = request (NR > 1 ? "\n" : "") $0 }

END {
    sub(/^\357\273\277/, "", request)
    # The command starts like any line. Line continuations, a backslash in
    # sh or a backtick in PowerShell, join the lines they split.
    c = "\n" tolower(command(request))
    gsub(/[\\`]\r?\n/, " ", c)
    if (byname(c) || (stops(c) && searches(c))) {
        printf "%s", "{\"hookSpecificOutput\":{\"hookEventName\":\"PreToolUse\",\"permissionDecision\":\"deny\",\"permissionDecisionReason\":\""
        printf "%s", "Refused: this command stops or closes processes found by name, path, window or command line. "
        printf "%s", "Every Philoop worktree runs the same cargo, rustc, test and desktop programs, so they can belong to another agent or to the musician. "
        printf "%s", "Start builds and tests with tools/run.sh (tools/run.ps1 in PowerShell) and stop one by stopping the task that started it. "
        printf "%s\n", "Stop a single process you started by its ID. Ask the musician before closing any window.\"}}"
    }
}

# The text of tool_input.command, a string or a list of strings.
function command(s,    out) {
    if (!match(s, /"tool_input"[ \t\r\n]*:[ \t\r\n]*\{/)) return ""
    s = substr(s, RSTART + RLENGTH)
    if (!match(s, /"command"[ \t\r\n]*:[ \t\r\n]*/)) return ""
    s = substr(s, RSTART + RLENGTH)
    if (substr(s, 1, 1) == "\"") return string(s)
    if (substr(s, 1, 1) != "[") return ""
    s = substr(s, 2)
    out = ""
    while (1) {
        sub(/^[ \t\r\n,]*/, "", s)
        if (substr(s, 1, 1) != "\"") return out
        out = out (out == "" ? "" : " ") string(s)
        s = substr(s, used + 1)
    }
}

# Decode the JSON string at the start of s and set used to its length.
function string(s,    i, j, k, t, out, code) {
    i = 2
    while (1) {
        j = index(substr(s, i), "\"")
        if (!j) { used = length(s); t = substr(s, 2); break }
        j += i - 1
        # A quote after an odd number of backslashes is part of the string.
        for (k = j - 1; k > 1 && substr(s, k, 1) == "\\"; k--) ;
        if ((j - 1 - k) % 2 == 0) { used = j; t = substr(s, 2, j - 2); break }
        i = j + 1
    }
    gsub(/\\\\/, "\001", t)
    gsub(/\\"/, "\"", t)
    gsub(/\\\//, "/", t)
    gsub(/\\n/, "\n", t)
    gsub(/\\r/, "\r", t)
    gsub(/\\t/, "\t", t)
    out = ""
    while (match(t, /\\u[0-9a-fA-F][0-9a-fA-F][0-9a-fA-F][0-9a-fA-F]/)) {
        code = hex(substr(t, RSTART + 2, 4))
        out = out substr(t, 1, RSTART - 1) (code >= 32 && code < 127 ? sprintf("%c", code) : " ")
        t = substr(t, RSTART + RLENGTH)
    }
    # Restore escaped backslashes without gsub, whose rules for them differ,
    # or split, which in macOS's awk also splits at every newline.
    t = out t
    out = ""
    while (k = index(t, "\001")) {
        out = out substr(t, 1, k - 1) "\\"
        t = substr(t, k + 1)
    }
    return out t
}

function hex(h,    i, v) {
    v = 0
    for (i = 1; i <= 4; i++) v = v * 16 + index("0123456789abcdef", tolower(substr(h, i, 1))) - 1
    return v
}

# Commands that stop processes by name, path or filter on their own.
function byname(c,    name) {
    # PowerShell takes the start of a parameter's name when no other shares
    # it: -Name from -n and -ProcessName from -pr. After kill's -n only a name
    # counts, since bash's kill -n takes a signal number.
    name = "(na|nam|name|pr|pro|proc|proce|proces|process|processn|processna|processnam|processname)([ \t]+|:[ \t]*)[\"']?[^ \t\"'-]"
    return runs(c, "(pkill|killall)", "") ||
        runs(c, "taskkill", "(^|[ \t\"'])(//?|-)(im|fi)([^a-z0-9_-]|$)") ||
        runs(c, "tskill", "^[ \t]+[\"']?[^ \t\"'0-9]") ||
        runs(c, "fuser", "(^|[ \t])(-[a-z]*k|--kill([^a-z0-9_-]|$))") ||
        runs(c, "(stop-process|spps)", "(^|[ \t])-(n([ \t]+|:[ \t]*)[\"']?[^ \t\"'-]|" name ")") ||
        runs(c, "kill", "(^|[ \t])-(n([ \t]+|:[ \t]*)[\"']?[^0-9 \t\"'-]|" name ")") ||
        (c ~ /(^|[^a-z0-9_-])osascript([^a-z0-9_-]|$)/ && c ~ /(^|[^a-z0-9_-])(application|app)([^a-z0-9_-]|$)/ &&
            c ~ /(^|[^a-z0-9_-])quit([^a-z0-9_-]|$)/) ||
        wmic(c, "kill")
}

# Whether c runs the program w as a command, other than as a PowerShell
# -WhatIf dry run or with signal 0, which only asks whether a process
# exists, with the rest of its statement matching args.
function runs(c, w, args,    rest) {
    while (match(c, at w "(\\.exe)?[\"']?")) {
        rest = substr(c, RSTART + RLENGTH)
        c = rest
        # Part of a longer name.
        if (rest ~ /^[a-z0-9_.-]/) continue
        if (match(rest, /[;&|\n)}]/)) rest = substr(rest, 1, RSTART - 1)
        if (rest ~ /(^|[ \t])-(wh|wha|what|whati|whatif|wi)(:[ \t]*\$true)?([ \t"']|$)/) continue
        if (rest ~ /(^|[ \t])(-0|--signal[ \t=]+0)([ \t]|$)/) continue
        if (rest ~ args) return 1
    }
    return 0
}

# Ways to stop or close a process: commands, PowerShell's ForEach-Object
# with a method's name, and the methods themselves.
function stops(c) {
    return runs(c, "(stop-process|spps|taskkill|tskill|pkill|killall|kill|remove-ciminstance|rcim|remove-wmiobject|rwmi)", "") ||
        runs(c, "(invoke-cimmethod|invoke-wmimethod|iwmi)", "[^a-z0-9_-]terminate([^a-z0-9_-]|$)") ||
        runs(c, "(foreach-object|foreach|%)", "^[ \t]+(-m[a-z]*[ \t:]+)?[\"']?(kill|closemainwindow)([^a-z0-9_-]|$)") ||
        c ~ /\.(kill|closemainwindow|terminate)[ \t]*\(/ ||
        c ~ /\.foreach[ \t]*\([ \t]*["'](kill|closemainwindow)["']/ ||
        c ~ /(^|[^a-z0-9_-])call[ \t]+terminate([^a-z0-9_-]|$)/
}

# Ways to find processes other than by a known ID.
function searches(c) {
    if ((c ~ /(^|[^a-z0-9_-])(get-ciminstance|gcim|get-wmiobject|gwmi|invoke-cimmethod|invoke-wmimethod|iwmi)([^a-z0-9_-]|$)/ &&
            c ~ /win32_process/) ||
        wmic(c, "find") ||
        c ~ /(^|[^a-z0-9_-])(pgrep|pidof|lsof|fuser)([^a-z0-9_-]|$)/ ||
        c ~ /getprocesses(byname)?[ \t]*\(/)
        return 1
    # Get-Process, ps and tasklist list processes by name unless given an ID.
    # PowerShell's ps is Get-Process, and -PID is its other name for -Id.
    return finds(c, "(get-process|gps)", "(^|[ \t])-(id|pid)([^a-z0-9_-]|$)") ||
        finds(c, "ps(\\.exe)?", "(^|[ \t])(-[a-z]*p|--pid|-q)([ \t]*|=)[\"']?[0-9$]|^[ \t]+[0-9]+([ \t]|$)|(^|[ \t])-(id|pid)([ \t]|$)") ||
        finds(c, "tasklist(\\.exe)?", "(//?|-)fi[ \t]+[\"']?pid[ \t]+eq")
}

# Whether c runs the program w other than with an ID, when id matches the
# rest of that program's statement: up to the next separator, or the end of
# the group or block it sits in.
function finds(c, w, id,    before, rest) {
    while (match(c, w)) {
        before = RSTART > 1 ? substr(c, RSTART - 1, 1) : ""
        c = substr(c, RSTART + RLENGTH)
        if (before ~ /[a-z0-9_.$-]/ || substr(c, 1, 1) ~ /[a-z0-9_-]/) continue
        rest = c
        if (match(rest, /[;|&\n)}]/)) rest = substr(rest, 1, RSTART - 1)
        if (rest !~ id) return 1
    }
    return 0
}

# Whether a wmic statement in c kills processes (kind "kill") or lists them
# (kind "find"), other than one process chosen by its ID alone. A where
# clause can hold parentheses, so only separators end the statement.
function wmic(c, kind,    before, rest) {
    while (match(c, /wmic(\.exe)?/)) {
        before = RSTART > 1 ? substr(c, RSTART - 1, 1) : ""
        c = substr(c, RSTART + RLENGTH)
        if (before ~ /[a-z0-9_-]/ || substr(c, 1, 1) ~ /[a-z0-9_-]/) continue
        rest = c
        if (match(rest, /[;|&\n]/)) rest = substr(rest, 1, RSTART - 1)
        if (rest !~ /(^|[ \t])(process|path[ \t]+win32_process)([ \t]|$)/) continue
        if (rest ~ /[ \t]where[ \t]+["'(]*processid[ \t]*=[ \t]*["']?[0-9$][0-9a-z_$]*["')]*([ \t]|$)/ &&
            rest !~ /[ \t](or|and)[ \t]/) continue
        if (kind == "find" || rest ~ /[ \t](delete|call[ \t]+terminate)([^a-z0-9_-]|$)/) return 1
    }
    return 0
}
