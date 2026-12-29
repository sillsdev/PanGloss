#!/usr/bin/env bash
# Idempotent local repository setup for PanGloss.
# Configures tracked git hooks, installs cached service-types deps, and checks required tools.
set -uo pipefail
cd "$(dirname "$0")/../.." || exit 1

repo_root="$(pwd)"
status=0
rows=()
add_row() { rows+=("$(printf '  %-16s %-8s %s' "$1" "$2" "$3")"); }

# 1. Tracked git hooks (respect explicit local opt-outs including empty string)
if hooks_cur="$(git config --local --get core.hooksPath 2>/dev/null)"; then
  if [ "$hooks_cur" = ".githooks" ]; then
    add_row "core.hooksPath" "ok" ".githooks"
  elif [ -z "$hooks_cur" ]; then
    add_row "core.hooksPath" "warn" "explicitly opted out (empty string)"
  else
    add_row "core.hooksPath" "warn" "already set to '$hooks_cur' (expected .githooks)"
  fi
else
  rc=$?
  if [ "$rc" -eq 1 ]; then
    if git config core.hooksPath .githooks; then
      add_row "core.hooksPath" "set" ".githooks"
    else
      add_row "core.hooksPath" "FAIL" "could not set git config core.hooksPath .githooks"
      status=1
    fi
  else
    add_row "core.hooksPath" "FAIL" "git config --local --get core.hooksPath failed (exit $rc)"
    status=1
  fi
fi

# 2. Required local tools
check_tool() {
  local name="$1"
  if command -v "$name" >/dev/null 2>&1; then
    local ver
    ver="$("$name" --version 2>/dev/null | head -n 1 || true)"
    add_row "$name" "ok" "${ver:-$(command -v "$name")}"
    return 0
  else
    add_row "$name" "MISSING" "install $name and ensure it is on PATH"
    status=1
    return 1
  fi
}

has_sha256sum=0
check_tool cargo || true
check_tool rustfmt || true
check_tool pwsh || true
check_tool sha256sum && has_sha256sum=1 || true
has_node=0
has_npm=0
check_tool node && has_node=1 || true
check_tool npm && has_npm=1 || true

# 3. Cached service-types npm deps (reuses gen-service-types.sh stamp check)
if [ "$has_node" -eq 1 ] && [ "$has_npm" -eq 1 ] && [ "$has_sha256sum" -eq 1 ]; then
  if bash rust/tools/gen-service-types.sh --install-only; then
    add_row "service-types" "ok" "packages/service-types/node_modules ready"
  else
    add_row "service-types" "FAIL" "gen-service-types.sh --install-only failed"
    status=1
  fi
else
  add_row "service-types" "skip" "node/npm/sha256sum missing"
fi

echo "PanGloss setup summary ($repo_root):"
for r in "${rows[@]}"; do
  echo "$r"
done
if [ "$status" -eq 0 ]; then
  echo "Ready. Hooks: .githooks/pre-commit. Build/check: pwsh -NoProfile -File rust/tools/pg.ps1 -Mode check"
else
  echo "Setup incomplete: resolve MISSING/FAIL items above and re-run bash rust/tools/setup.sh" >&2
fi
exit "$status"
