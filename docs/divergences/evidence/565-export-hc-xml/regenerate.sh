#!/usr/bin/env bash
# Re-exports the two test snapshots over the committed grammar.xml files and replays the C# generate observer.
# Usage: PANGLOSS=<pangloss binary> ./regenerate.sh   (needs dotnet; HintPath in 278-generate-batch/observer.csproj names the pinned driver)
set -euo pipefail
ev=$(cd "$(dirname "$0")/.." && pwd)
for pair in "071/kat-snapshot.json:071/kat-grammar.xml" "278-generate-batch/snapshot.json:278-generate-batch/grammar.xml"; do
  rm -f "$ev/${pair#*:}"
  "$PANGLOSS" export-hc-xml "$ev/${pair%%:*}" --out "$ev/${pair#*:}"
done
work=$(mktemp -d)
cp "$ev/278-generate-batch/observer.cs" "$ev/278-generate-batch/observer.csproj" "$work/"
(cd "$work" && dotnet build -c Release -o out >/dev/null && dotnet out/observer.dll "$ev/278-generate-batch/grammar.xml" > "$ev/278-generate-batch/hc-generate.tsv")
rm -rf "$work"
git -C "$ev" diff --stat -- 278-generate-batch/hc-generate.tsv
