#!/bin/sh
# Wraps a keyed pg.ps1 run and rejects exit 0 unless the inner run wrote a fresh per-run
# completion marker. PowerShell can exit 0 after SIGINT stops a script halfway, before
# pg.ps1 reaches its void check. Never creates or deletes STILE_RUN_VOID around the run:
# an inner stile run may void the outer run through that file.
if [ "$#" -lt 1 ]; then
  echo '[pg] pg-complete-run.sh: missing command' >&2
  exit 2
fi
dir=$(mktemp -d "${TMPDIR:-/tmp}/pg-complete.XXXXXX") || exit 1
cleanup() { rm -rf -- "$dir"; }
void_if_set() {
  if [ -n "${STILE_RUN_VOID:-}" ]; then
    : >> "$STILE_RUN_VOID" 2>/dev/null || true
  fi
}
on_signal() {
  sig_code="$1"
  cleanup
  void_if_set
  exit "$sig_code"
}
trap cleanup EXIT
trap 'on_signal 129' HUP
trap 'on_signal 130' INT
trap 'on_signal 143' TERM
marker="$dir/done"
PANGLOSS_PASS_COMPLETE_FILE="$marker" "$@"
status=$?
if [ ! -s "$marker" ]; then
  void_if_set
  if [ "$status" -eq 0 ]; then
    echo '[pg] inner command exited 0 without writing completion marker; treating as interrupted (exit 130)' >&2
    exit 130
  fi
fi
exit "$status"
