#!/usr/bin/env bash
# Rebuilds the exported XML, the self-check fixtures and the C# replay for the two defined variants.
# Usage: PANGLOSS=<pangloss binary> HC_CONFORMANCE=<dir holding hc-conformance.dll> ./regenerate.sh
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
python3 "$here/make-snapshots.py"
for name in kat kat-278; do
  fx="$here/fixtures/edge-cases/export-hc-xml-$name"; mkdir -p "$fx"
  rm -f "$fx/grammar.xml"
  "$PANGLOSS" export-hc-xml "$here/$name.json" --out "$fx/grammar.xml"
  cp "$fx/grammar.xml" "$here/$name.exported.xml" 2>/dev/null || true
  "$PANGLOSS" batch "$fx/grammar.xml" "$here/words.txt" "$fx/rust.tsv" >/dev/null
  python3 "$here/make-words-yaml.py" "$name" "$fx/rust.tsv" "$here/words.txt" > "$fx/words.yaml"
  rm -f "$fx/rust.tsv"
done
rm -f "$here"/*.exported.xml
dotnet "$HC_CONFORMANCE/hc-conformance.dll" --fixtures "$here/fixtures"
