#!/bin/sh
# Drives Oxel through gpui-kit's driver, read-only, with a cache of its own.
# Usage: OXEL_HOME=dir tools/shot.sh < commands   (see docs/gpui-notes.md for the commands)
set -eu
root=$(cd "$(dirname "$0")/.." && pwd)
bin=$(PRINT=1 "$root/tools/run.sh" --features driver)
case "$bin" in
    /*|[A-Za-z]:/*|[A-Za-z]:\\*) ;;
    *) bin="$root/$bin" ;;
esac
export OXEL_READ_ONLY=1 GPUI_KIT_DRIVER=stdin GPUI_KIT_DRIVER_SIZE="${SIZE:-1240x860}"
# A program in the background gets no input unless it is handed over.
exec 3<&0
"$bin" <&3 &
pid=$!
# The driver ends with `quit`. This is for when it doesn't get there.
(sleep "${LIMIT:-40}"; kill "$pid" 2>/dev/null) &
watchdog=$!
wait "$pid" || true
kill "$watchdog" 2>/dev/null || true
