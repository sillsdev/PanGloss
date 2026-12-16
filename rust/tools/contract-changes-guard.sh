#!/usr/bin/env bash
# A change to a Motif contract fixture must add a contract-changes/*.md file that names it, so the reason stays on record.
# Compares HEAD with its merge base with origin/main (a PR's base, or the merge queue's base); BASE overrides the base ref.
# Run from anywhere inside the repository.
set -euo pipefail
dir=rust/crates/pg-cli/tests/contract/motif
base=$(git merge-base HEAD "${BASE:-origin/main}")
changed=$(git diff --name-only --diff-filter=AMD "$base" HEAD -- "$dir" | grep -E "^$dir/[^/]+\.json$" || true)
[ -z "$changed" ] && { echo "no contract fixture changed"; exit 0; }
added=$(git diff --name-only --diff-filter=A "$base" HEAD -- "$dir/contract-changes" | grep -E '\.md$' || true)
missing=0
for f in $changed; do
  name=$(basename "$f")
  found=0
  for a in $added; do
    if grep -qF "$name" "$a"; then found=1; break; fi
  done
  if [ "$found" = 0 ]; then
    echo "::error::$f changed but no added $dir/contract-changes/*.md names $name"
    missing=1
  fi
done
if [ "$missing" = 1 ]; then
  echo "Regenerate through the command, which writes the record: MOTIF_CONTRACT_REGENERATE=\"<reason>\" pwsh -NoProfile -File rust/tools/pg.ps1 -Mode test -Package pg-cli -TestTarget motif_contract --features pg-cli/foma-tools"
  exit 1
fi
echo "every changed contract fixture is named by an added contract-changes record"
