#!/usr/bin/env bash
# The service contract's generated files, defined once.
#
#   gen-service-types.sh           regenerate docs/formats/pangloss-service.schema.json and cost-table.schema.json from the Rust types in
#                                  pg-service, then packages/service-types/index.d.ts from that schema
#   gen-service-types.sh --check   fail when index.d.ts is not what the checked-in schema generates, or a schema field is
#                                  written with skip_serializing_if but lacks serde(default)
#
# The schema half of the drift check is a Rust test (`pg-service`, schema_drift), so --check needs only Node.
# `ci-doc-gate.sh` runs --check on every pull request. The generator is pinned in packages/service-types.
set -euo pipefail
cd "$(dirname "$0")/../.."
schema=docs/formats/pangloss-service.schema.json
types=packages/service-types/index.d.ts

# A skipped-when-empty field of a schema type needs serde(default), or the schema lists it as required.
node rust/tools/check-skipped-fields-optional.mjs rust/crates

if [ "${1:-}" != "--check" ]; then
  (cd rust && cargo run --locked -q -p pg-service --example gen_schema --features pg-service/schema,pg-service/screen,pg-service/keyboard) >"$schema"
  (cd rust && cargo run --locked -q -p pg-service --example gen_schema --features pg-service/schema,pg-service/screen,pg-service/keyboard -- cost-table) >docs/formats/cost-table.schema.json
fi

(cd packages/service-types && npm ci --silent --no-audit --no-fund)
generated="$(mktemp)"
trap 'rm -f "$generated"' EXIT
packages/service-types/node_modules/.bin/json2ts --input "$schema" --output "$generated" --no-additionalProperties >/dev/null

if [ "${1:-}" = "--check" ]; then
  if ! cmp -s "$generated" "$types"; then
    echo "$types is stale: run 'bash rust/tools/gen-service-types.sh' and commit the result" >&2
    diff -u "$types" "$generated" >&2 || true
    exit 1
  fi
else
  cp "$generated" "$types"
fi
