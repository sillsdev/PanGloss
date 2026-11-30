# Retired conformance cases

Frozen copies (grammar.xml plus words.yaml) of suite cases that the suite later merged into a sibling case (`conformance/docs/renames.tsv`), taken from suite commit `babd5f4`. Tests whose pinned numbers, JSON receipts or per-case grammars belong to the pre-merge case read them through `pg_conformance_fixtures::require_retired_fixture`; they are never discovered, so no sweep or scoreboard counts them. A copy is deleted when its test is rewritten against the surviving case.
