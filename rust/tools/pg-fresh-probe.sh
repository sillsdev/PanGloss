#!/bin/sh
# RUSTC_WRAPPER for pg.ps1's fresh probe: rustc info queries pass through; a real compile is refused (exit 97) and recorded.
rustc="$1"; shift
for a in "$@"; do
  case "$a" in
    --emit=*|--emit|@*) echo "$*" >> "$PG_PROBE_MARK"; echo "pg-probe: compile needed" >&2; exit 97;;
  esac
done
exec "$rustc" "$@"
