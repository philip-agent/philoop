#!/bin/sh
# Open the built desktop for the musician from a copy under
# target/dev-window: tools/dev-window.sh [-PhiloopHome DIR]. Later builds can
# then replace target/release while the window keeps its own matching
# helpers, and the window stays open when the agent's task or session ends.
# On Windows this runs dev-window.ps1.
set -eu
case $0 in */*) here=${0%/*} ;; *) here=. ;; esac
if [ -e /proc/self/winpid ]; then
    # Git Bash, even when started without Git's programs on PATH.
    exec powershell.exe -NoProfile -NonInteractive -ExecutionPolicy Bypass \
        -File "$(/usr/bin/cygpath -w "$here/dev-window.ps1")" "$@"
fi
home=
if [ "$#" -gt 0 ]; then
    [ "$#" -eq 2 ] && [ "$1" = -PhiloopHome ] && [ -n "$2" ] || { echo 'Usage: tools/dev-window.sh [-PhiloopHome DIR]' >&2; exit 2; }
    # Relative to where this runs, never to the copy the window runs from.
    case $2 in /*) home=$2 ;; *) home=$PWD/$2 ;; esac
fi
repo=$(cd "$here/.." && pwd -P)
# Cargo's target folder and the workspace's programs, as dev-window.ps1 reads them.
metadata=$(cd "$repo" && cargo metadata --no-deps --locked --format-version 1)
target=$(printf '%s\n' "$metadata" | sed -n 's/.*"target_directory":"\([^"]*\)".*/\1/p')
programs=$(printf '%s\n' "$metadata" | grep -o '{[^{}]*"kind":\["bin"\][^{}]*}' | sed 's/.*"name":"\([^"]*\)".*/\1/')
[ -n "$target" ] && [ -n "$programs" ] || { echo 'cargo metadata named no target folder or programs.' >&2; exit 1; }
# Cargo builds for a target it's given in a folder named after that target.
release=$target/release
if [ -n "${CARGO_BUILD_TARGET-}" ]; then
    triple=${CARGO_BUILD_TARGET##*/}
    release=$target/${triple%.json}/release
fi
for program in $programs; do
    if [ ! -x "$release/$program" ]; then
        echo "Missing $release/$program. Build first with cargo build --workspace --release --locked." >&2
        exit 1
    fi
done
target=$(cd "$target" && pwd -P)
dev=$target/dev-window
# Copies live only in a folder of their own, never through a link to one.
if [ -L "$dev" ]; then echo "$dev is a link. Make it a folder of its own." >&2; exit 1; fi
# Each copy lists the files a launch put in it, and only those are deleted.
list=.dev-window
nl='
'

# The plain names a copy lists.
names() {
    while IFS= read -r name; do
        case $name in '' | .* | *[!A-Za-z0-9_.-]*) ;; *) printf '%s\n' "$name" ;; esac
    done < "$1/$list"
}

# Whether a listed file in the folder may be in use. Keep the folder unless
# that can be ruled out.
running() {
    folder=$1
    set --
    for name in $(names "$folder"); do
        [ -f "$folder/$name" ] && [ ! -L "$folder/$name" ] || continue
        # Linux won't open a running program for writing, even for a process
        # in another container that /proc can't show. A copy it can't write
        # for another reason, such as a read-only one, stays too. Elsewhere,
        # as on macOS, lsof decides.
        if [ -d /proc/self ]; then
            (: >> "$folder/$name") 2>/dev/null || return 0
        fi
        set -- "$@" "$folder/$name"
    done
    [ "$#" -gt 0 ] || return 1
    if [ -d /proc/self ]; then
        for exe in /proc/[0-9]*/exe; do
            case $(readlink "$exe" 2>/dev/null) in "$folder"/*) return 0 ;; esac
        done
        return 1
    fi
    command -v lsof >/dev/null 2>&1 || return 0
    # lsof fails when any file it was asked about isn't open, but it also
    # lists this script, which this shell holds open, unless it can't look.
    found=$(lsof -F n -- "$control" "$@" 2>/dev/null)
    case $nl$found$nl in *"${nl}n$control$nl"*) ;; *) return 0 ;; esac
    case $nl$found in *"${nl}n$folder/"*) return 0 ;; esac
    return 1
}

# Delete earlier copies that nothing runs from, never a folder or a list
# through a link. One written in the last minute may belong to another
# launch that hasn't started its window yet. A copy that holds files of its
# own keeps them and stays.
control=$repo/tools/dev-window.sh
exec 3< "$control"
for old in "$dev"/*/; do
    old=${old%/}
    [ -d "$old" ] && [ ! -L "$old" ] && [ -f "$old/$list" ] && [ ! -L "$old/$list" ] || continue
    recent=$(find "$old" -maxdepth 0 -mmin -1) || continue
    [ -z "$recent" ] || continue
    if running "$old"; then continue; fi
    for name in $(names "$old"); do [ -L "$old/$name" ] || rm -f -- "$old/$name"; done
    rm -f -- "$old/$list"
    rmdir -- "$old" 2>/dev/null || echo "Kept $old, which holds files no launch copied." >&2
done
exec 3<&-
mkdir -p "$dev"
copy=$(mktemp -d "$dev/$(date +%Y%m%d-%H%M%S)-XXXXXX")
# The list comes first, so a copy cut short can still be deleted later.
printf '%s\n' $programs window.log > "$copy/$list"
for program in $programs; do cp -p "$release/$program" "$copy/"; done
if [ -z "$home" ]; then
    # Beside Philoop's own home.
    case "$(uname -s)" in
    Darwin) home="$HOME/Library/Application Support/Philoop-${repo##*/}" ;;
    *) home="$HOME/.local/share/Philoop-${repo##*/}" ;;
    esac
fi
# The window plays and compiles with its own helpers, even where the caller
# points Philoop at others, such as the ones a rebuild replaces.
if [ -x "$copy/philoop-output" ]; then PHILOOP_OUTPUT=$copy/philoop-output; export PHILOOP_OUTPUT; fi
if [ -x "$copy/philoop-python" ]; then PHILOOP_PYTHON_COMPILER=$copy/philoop-python; export PHILOOP_PYTHON_COMPILER; fi
# A process group of its own keeps the window out of the agent's task.
cd "$copy"
PHILOOP_HOME=$home bash -c 'set -m; nohup "$1" </dev/null >"$2" 2>&1 &' _ "$copy/philoop" "$copy/window.log"
echo "Opening $copy/philoop with PHILOOP_HOME=$home. Its output goes to $copy/window.log."
