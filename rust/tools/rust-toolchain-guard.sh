#!/usr/bin/env bash
# The Rust version lives in one place, rust/rust-toolchain.toml (`channel`). This guard fails when that stops being true:
# the channel is not an exact x.y.z, a second rust-toolchain file exists, a workflow installs Rust without going through
# .github/actions/rust-toolchain (so it would float or pin its own version), or the workspace rust-version (MSRV)
# is newer than the pinned compiler. Run from anywhere; see docs/development/rust-toolchain.md.
set -euo pipefail
root=$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)
fail=0
err() { echo "rust-toolchain-guard: $*" >&2; fail=1; }

channel=$(sed -n 's/^channel[[:space:]]*=[[:space:]]*"\([^"]*\)".*/\1/p' "$root/rust/rust-toolchain.toml")
[[ "$channel" =~ ^[0-9]+\.[0-9]+\.[0-9]+$ ]] || err "rust/rust-toolchain.toml channel must be an exact x.y.z, found '${channel}'"

for f in rust-toolchain rust-toolchain.toml rust/rust-toolchain; do
  [ -e "$root/$f" ] && err "$f would override rust/rust-toolchain.toml; delete it"
done

if hits=$(grep -rnE 'dtolnay/rust-toolchain|rustup (toolchain install|default|update)' "$root/.github" | grep -v '^[^:]*actions/rust-toolchain/action.yml:'); then
  err "install Rust through ./.github/actions/rust-toolchain, not directly:"$'\n'"$hits"
fi

msrv=$(sed -n 's/^rust-version[[:space:]]*=[[:space:]]*"\([^"]*\)".*/\1/p' "$root/rust/Cargo.toml" | head -n1)
if [ -n "$msrv" ] && [ -n "$channel" ]; then
  lowest=$(printf '%s\n%s\n' "${msrv}.0" "$channel" | sort -V | head -n1)
  [ "$lowest" = "${msrv}.0" ] || err "workspace rust-version ${msrv} is newer than the pinned toolchain ${channel}"
fi

[ "$fail" = 0 ] && echo "rust-toolchain-guard: ok (toolchain ${channel}, rust-version ${msrv})"
exit "$fail"
