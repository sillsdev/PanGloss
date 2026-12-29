#!/usr/bin/env bash
# The service contract's generated files, defined once.
#
#   gen-service-types.sh           regenerate docs/formats/pangloss-service.schema.json and cost-table.schema.json from the Rust types in
#                                  pg-service, then packages/service-types/index.d.ts from that schema
#   gen-service-types.sh --check   fail when index.d.ts is not what the checked-in schema generates, or a schema field is
#                                  written with skip_serializing_if but lacks serde(default)
#   gen-service-types.sh --ts-only regenerate only packages/service-types/index.d.ts from the checked-in schema
#   gen-service-types.sh --install-only  install packages/service-types deps only when missing or package-lock.json changed
#
# The schema half of the drift check is a Rust test (`pg-service`, schema_drift), so --check needs only Node.
# `ci-doc-gate.sh` runs --check on every pull request. The generator is pinned in packages/service-types.
set -euo pipefail
cd "$(dirname "$0")/../.." || exit 1
schema=docs/formats/pangloss-service.schema.json
types=packages/service-types/index.d.ts
mode="${1:-}"

case "$mode" in
  "" | --check | --ts-only | --install-only) ;;
  *)
    echo "usage: $0 [--check | --ts-only | --install-only]" >&2
    exit 2
    ;;
esac

ensure_service_types_deps() {
  local lock=packages/service-types/package-lock.json
  local stamp=packages/service-types/node_modules/.package-lock.sha256
  local lock_hash
  lock_hash="$(sha256sum "$lock" | awk '{print $1}')"
  if [ ! -x packages/service-types/node_modules/.bin/json2ts ] || [ "$(cat "$stamp" 2>/dev/null || true)" != "$lock_hash" ]; then
    (cd packages/service-types && npm ci --silent --no-audit --no-fund)
    printf '%s\n' "$lock_hash" >"$stamp"
  fi
}

if [ "$mode" = "--install-only" ]; then
  ensure_service_types_deps
  exit 0
fi

# A skipped-when-empty field of a schema type needs serde(default), or the schema lists it as required.
if [ "$mode" != "--ts-only" ]; then
  node rust/tools/check-skipped-fields-optional.mjs rust/crates
fi

if [ -z "$mode" ]; then
  (cd rust && PANGLOSS_WRITE_SCHEMA=1 cargo test --locked -q -p pg-service --lib checked_in)
fi

ensure_service_types_deps
generated="$(mktemp)"
trap 'rm -f "$generated"' EXIT
packages/service-types/node_modules/.bin/json2ts --input "$schema" --output "$generated" --no-additionalProperties >/dev/null

if [ "$mode" = "--check" ]; then
  if ! cmp -s "$generated" "$types"; then
    echo "$types is stale: run 'bash rust/tools/gen-service-types.sh' and commit the result" >&2
    diff -u "$types" "$generated" >&2 || true
    exit 1
  fi
else
  cp "$generated" "$types"
fi
