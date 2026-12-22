#!/usr/bin/env bash
# The comment-hygiene and rustdoc gates, defined once. `rust-gates.yml` runs this on every pull
# request and on every release, so a merge cannot pass PR CI and then fail the release gate
# (v0.28.0: #420 added intra-doc links to private items; only the release ran rustdoc).
# Flags and feature set match what the release gate always used: default members, no features,
# `--no-deps --locked`, warnings denied. Run from anywhere; it changes to the `rust/` directory.
set -euo pipefail
cd "$(dirname "$0")/.."

# Local preland sets PANGLOSS_DOC_GATE_PROFILE to the profile its clippy runs built the dependencies with. CI leaves it unset.
profile=()
if [[ -n "${PANGLOSS_DOC_GATE_PROFILE:-}" ]]; then profile=(--profile "$PANGLOSS_DOC_GATE_PROFILE"); fi

cargo run --locked ${profile[@]+"${profile[@]}"} -p pg-comment-hygiene -- --repo-root .. --list
RUSTDOCFLAGS='-D warnings' cargo doc --no-deps --locked ${profile[@]+"${profile[@]}"}

# Stderr ratchet: a product file may switch off the workspace stderr lints only if it is listed in
# `tools/stderr-allowlist.txt`, and the list may shrink but not grow. Tests, examples and benches
# are exempt and not scanned.
bash tools/stderr-gate.sh

# Line-count ratchet (#975): product source over 1,500 lines and test files over 3,000 may only be listed in
# `tools/oversized-files.txt`, and the list only shrinks.
pwsh -NoProfile -File tools/oversized-gate.ps1

# The TypeScript types are generated from the checked-in service schema (a Rust test pins the schema to the types).
bash tools/gen-service-types.sh --check
