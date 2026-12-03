#!/usr/bin/env bash
# The pg-cli feature set the queue's conformance grades versus the one that ships.
#
# `build + test` grades the `pangloss` binary nextest built, and cargo unifies features across everything one
# build covers, so dev-dependency features of other crates reach that binary (pg-ffi turns on pg-parse's
# `test-panic-hook`, for one). The shipped binary is `cargo build --release -p pg-cli`. This prints the workspace
# package features the nextest-style build adds inside pg-cli's closure and fails unless they are exactly
# EXPECTED_EXTRAS: a new difference must be looked at, not graded silently. The release and nightly conformance
# runs build the shipped feature set.
#
# Usage: rust/tools/ci-feature-diff.sh   (from anywhere; reads rust/Cargo.lock offline-capable via cargo tree)
set -euo pipefail

# Each is inert in a normal run: a sentinel word that panics only in pg-ffi's abort-safety test, and test helpers.
EXPECTED_EXTRAS='pg-grammar feature "test-support"
pg-parse feature "test-panic-hook"'

cd "$(dirname "${BASH_SOURCE[0]}")/.."
norm() { grep -E '^pg-[a-z0-9-]+ feature "' | sed -E 's/ \((command-line|\*)\)//g' | sort -u; }
shipped=$(cargo tree --locked -e normal,build,features --prefix none --format '{p} {f}' -p pg-cli | norm)
unified=$(cargo tree --locked -e normal,build,dev,features --prefix none --format '{p} {f}' | norm)
closure=$(sed -E 's/ feature .*//' <<< "$shipped" | sort -u)
extras=$(comm -13 <(sort -u <<< "$shipped") <(sort -u <<< "$unified") | while IFS= read -r line; do
  grep -qxF "${line%% *}" <<< "$closure" && echo "$line"
done | sort -u || true)
echo "features the unified build adds inside pg-cli's closure:"
echo "${extras:-<none>}"
if [[ "$extras" != "$(sort -u <<< "$EXPECTED_EXTRAS")" ]]; then
  echo "::error::the nextest-built pangloss differs from the shipped feature set in a way ci-feature-diff.sh does not expect. Review the extras above; if they are inert, add them to EXPECTED_EXTRAS." >&2
  exit 1
fi
