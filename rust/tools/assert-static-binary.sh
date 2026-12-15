#!/usr/bin/env bash
# Fails unless an ELF binary is fully static: no PT_INTERP interpreter and no DT_NEEDED entries.
# Usage: assert-static-binary.sh <binary>...    assert-static-binary.sh --self-test (needs gcc and musl-gcc)
set -euo pipefail

assert_static() {
  local bin=$1 interp needed
  [ -f "$bin" ] || { echo "::error::assert-static: missing binary $bin"; return 1; }
  interp=$(readelf -l "$bin" | grep -F 'Requesting program interpreter' || true)
  needed=$(readelf -d "$bin" 2>/dev/null | grep -F '(NEEDED)' || true)
  if [ -n "$interp" ] || [ -n "$needed" ]; then
    echo "::error::$bin is dynamically linked (interpreter and NEEDED entries below)"
    printf '%s\n%s\n' "$interp" "$needed"
    file "$bin" || true
    return 1
  fi
  echo "static: $bin"
}

if [ "${1:-}" = "--self-test" ]; then
  dir=$(mktemp -d)
  trap 'rm -rf "$dir"' EXIT
  echo 'int main(void){return 0;}' > "$dir/t.c"
  musl-gcc -static -o "$dir/static" "$dir/t.c"
  gcc -o "$dir/dynamic" "$dir/t.c"
  assert_static "$dir/static"
  if assert_static "$dir/dynamic" >/dev/null; then
    echo "::error::assert-static accepted a dynamic binary"
    exit 1
  fi
  exit 0
fi

[ "$#" -gt 0 ] || { echo "usage: $0 <binary>... | --self-test" >&2; exit 2; }
status=0
for bin in "$@"; do assert_static "$bin" || status=1; done
exit "$status"
