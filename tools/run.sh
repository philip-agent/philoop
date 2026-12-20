#!/bin/sh
# Run one build or test command line for an agent: tools/run.sh "<command line>".
# On Windows, Git Bash runs the line inside run.ps1's job, which ends every
# process the line starts when the run ends, is stopped or loses its caller.
# Elsewhere the line runs at lower priority. Stop a run by stopping the task
# that started it, never by process name: every worktree runs the same cargo,
# rustc and test programs. Plain sh starts this script, so Git Bash adds no
# helper of its own between it and its caller.
[ "$#" -eq 1 ] || { echo 'Usage: tools/run.sh "<command line>"' >&2; exit 2; }
case $0 in */*) here=${0%/*} ;; *) here=. ;; esac
if [ -e /proc/self/winpid ]; then
    # Git Bash, even when started without Git's programs on PATH.
    case ":$PATH:" in *:/usr/bin:*) ;; *) PATH=/usr/bin:$PATH; export PATH ;; esac
    # Stopping a task can end only its outermost shell, and Windows doesn't
    # know Git Bash's own parents. Hand run.ps1 the Windows IDs of the shell
    # that started this script and of any shells or wrappers around it, read
    # with builtins before they can go. One that has already exited means
    # the task was stopped.
    watch= parent=$PPID
    while [ "${parent:-0}" -gt 1 ]; do
        if ! read -r winpid 2>/dev/null < "/proc/$parent/winpid"; then
            echo 'tools/run.sh: the shell that started it has already exited.' >&2
            exit 1
        fi
        watch=$watch${watch:+,}$winpid
        exe=
        read -r exe 2>/dev/null < "/proc/$parent/exename" # no final newline
        case ${exe##*/} in
        bash | sh | env | timeout | nice) read -r parent 2>/dev/null < "/proc/$parent/ppid" || parent=0 ;;
        *) break ;;
        esac
    done
    # Pass the line through untouched rather than as Windows paths, and as
    # -Line:value so a line like -v can't read as a parameter. run.ps1 puts
    # back the caller's own settings for that before running the line.
    PHILOOP_RUN_MSYS2_ARG_CONV_EXCL=${MSYS2_ARG_CONV_EXCL+set:$MSYS2_ARG_CONV_EXCL}
    PHILOOP_RUN_MSYS_NO_PATHCONV=${MSYS_NO_PATHCONV+set:$MSYS_NO_PATHCONV}
    export PHILOOP_RUN_MSYS2_ARG_CONV_EXCL="${PHILOOP_RUN_MSYS2_ARG_CONV_EXCL:-unset}" \
        PHILOOP_RUN_MSYS_NO_PATHCONV="${PHILOOP_RUN_MSYS_NO_PATHCONV:-unset}"
    MSYS2_ARG_CONV_EXCL='*' MSYS_NO_PATHCONV=1 exec powershell.exe -NoProfile -NonInteractive \
        -ExecutionPolicy Bypass -File "$(cygpath -w "$here/run.ps1")" \
        -Bash "$(cygpath -w /usr/bin/bash)" -Watch "${watch:-0}" "-Line:$1"
fi
exec nice -n 10 bash -c -- "$1"
