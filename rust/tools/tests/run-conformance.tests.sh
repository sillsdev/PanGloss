#!/usr/bin/env bash
# Tests rust/tools/run-conformance.sh's divergence checking (status.yaml reference-defect rows,
# fixture expect_crash: true metadata, and local known-conformance-divergences.txt exceptions)
# without building PanGloss or running the real C# driver: copies run-conformance.sh into a
# temporary repo layout with a stub dotnet, stub pangloss, and stub conformance suite.
set -euo pipefail

script_src="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)/run-conformance.sh"
tmp="$(mktemp -d)"
trap 'rm -rf "$tmp"' EXIT

repo="$tmp/repo"
mkdir -p \
  "$repo/rust/tools" \
  "$repo/rust/target/release" \
  "$repo/conformance/scripts" \
  "$repo/machine/src/SIL.Machine.Morphology.HermitCrab.Conformance" \
  "$tmp/bin"

cp "$script_src" "$repo/rust/tools/run-conformance.sh"
chmod +x "$repo/rust/tools/run-conformance.sh"
: > "$repo/conformance/PROTOCOL.md"
: > "$repo/machine/src/SIL.Machine.Morphology.HermitCrab.Conformance/SIL.Machine.Morphology.HermitCrab.Conformance.csproj"

cat > "$repo/conformance/scripts/compare_declined.py" <<'PY'
import sys
sys.exit(0)
PY

cat > "$repo/rust/target/release/pangloss" <<'SH'
#!/usr/bin/env bash
exit 0
SH
chmod +x "$repo/rust/target/release/pangloss"

cat > "$tmp/bin/dotnet" <<'SH'
#!/usr/bin/env bash
cat "$FAKE_DRIVER_OUTPUT"
exit "$FAKE_DRIVER_EXIT"
SH
chmod +x "$tmp/bin/dotnet"

passed=0
failed=0

run_case() {
  local name="$1"
  local want_exit="$2"
  local driver_exit="$3"
  local known="$4"
  local output="$5"
  local want_substr="${6:-}"
  local status_yaml="${7:-}"

  printf '%s\n' "$known" > "$repo/rust/tools/known-conformance-divergences.txt"
  if [ -n "$status_yaml" ]; then
    printf '%s\n' "$status_yaml" > "$repo/conformance/status.yaml"
  else
    rm -f "$repo/conformance/status.yaml"
  fi
  printf '%s\n' "$output" > "$tmp/driver.out"

  set +e
  got_out="$(PATH="$tmp/bin:$PATH" FAKE_DRIVER_EXIT="$driver_exit" FAKE_DRIVER_OUTPUT="$tmp/driver.out" \
    bash "$repo/rust/tools/run-conformance.sh" --skip-build 2>&1)"
  got_exit=$?
  set -e

  if [ "$got_exit" -ne "$want_exit" ]; then
    echo "FAIL: $name (exit $got_exit, wanted $want_exit)"
    echo "  output: $got_out"
    failed=$((failed + 1))
    return
  fi
  if [ -n "$want_substr" ] && [[ "$got_out" != *"$want_substr"* ]]; then
    echo "FAIL: $name (missing '$want_substr')"
    echo "  output: $got_out"
    failed=$((failed + 1))
    return
  fi
  echo "PASS: $name"
  passed=$((passed + 1))
}

run_case \
  "exact mismatch count passes" \
  0 1 \
  $'# comment\nedge-cases/a 2\n' \
  $'[PASS] edge-cases/ok (1ms) \n[FAIL] edge-cases/a (4ms) 2/10 word(s) mismatched: w1: bad; w2: bad'

run_case \
  "higher mismatch count fails as regression" \
  1 1 \
  $'edge-cases/a 2\n' \
  $'[FAIL] edge-cases/a (4ms) 3/10 word(s) mismatched: w1: bad; w2: bad; w3: bad' \
  "expected 2"

run_case \
  "lower mismatch count fails as stale" \
  1 1 \
  $'edge-cases/a 2\n' \
  $'[FAIL] edge-cases/a (4ms) 1/10 word(s) mismatched: w1: bad' \
  "expected 2"

run_case \
  "listed counted fixture passing fails as stale" \
  1 0 \
  $'edge-cases/a 2\n' \
  $'[PASS] edge-cases/a (4ms) ' \
  "expected 2"

run_case \
  "expect_crash bare entry passes on expected crash" \
  0 1 \
  $'edge-cases/crash\n' \
  $'[FAIL] edge-cases/crash (8ms) expected crash, engine produced output'

run_case \
  "expect_crash bare entry fails on word mismatch" \
  1 1 \
  $'edge-cases/crash\n' \
  $'[FAIL] edge-cases/crash (8ms) 1/3 word(s) mismatched: w1: bad' \
  "expected crash"

run_case \
  "per-variant mismatch counts are checked independently" \
  0 1 \
  $'edge-cases/v 2\nedge-cases/v [variant alt] 3\n' \
  $'[FAIL] edge-cases/v (4ms) 2/10 word(s) mismatched: x\n[FAIL] edge-cases/v [variant alt] (5ms) 3/10 word(s) mismatched: y'

run_case \
  "per-variant extra mismatch fails" \
  1 1 \
  $'edge-cases/v 2\nedge-cases/v [variant alt] 3\n' \
  $'[FAIL] edge-cases/v (4ms) 2/10 word(s) mismatched: x\n[FAIL] edge-cases/v [variant alt] (5ms) 4/10 word(s) mismatched: y' \
  "edge-cases/v [variant alt]"

run_case \
  "unlisted fixture fails" \
  1 1 \
  $'edge-cases/a 2\n' \
  $'[FAIL] edge-cases/other (4ms) 1/2 word(s) mismatched: x' \
  "edge-cases/other"

run_case \
  "malformed count in known file fails with exit 2" \
  2 1 \
  $'edge-cases/a notanumber\n' \
  $'[FAIL] edge-cases/a (4ms) 1/2 word(s) mismatched: x'

run_case \
  "unicode superscript count fails with exit 2" \
  2 1 \
  $'edge-cases/a ²\n' \
  $'[FAIL] edge-cases/a (4ms) 1/2 word(s) mismatched: x'

run_case \
  "leading-zero count fails with exit 2" \
  2 1 \
  $'edge-cases/a 02\n' \
  $'[FAIL] edge-cases/a (4ms) 2/4 word(s) mismatched: x'

# status.yaml reference-defect derivation
sample_status="$(cat <<'YAML'
exceptions:
  - case: edge-cases/rd
    word: "w1"
    kind: reference-defect
    ref: "sillsdev/machine#1"
    reason: "bug"
    intended: "A|w1"
  - case: edge-cases/rd
    word: "w2"
    kind: reference-defect
    ref: "sillsdev/machine#1"
    reason: "Won't fix: https://github.com/sillsdev/machine/issues/1#issuecomment-1"
    intended: "no parse"
  - case: edge-cases/rd
    word: "w3"
    variant: del-reapps-one
    kind: reference-defect
    ref: "sillsdev/machine#2"
    reason: "variant"
    intended: "B|w3"
  - case: edge-cases/pending
    kind: pending-upstream
    ref: "sillsdev/machine#3"
    reason: "not a reference-defect"
YAML
)"

run_case \
  "status.yaml exact count passes without known file entry" \
  0 1 \
  $'# empty\n' \
  $'[FAIL] edge-cases/rd (4ms) 2/5 word(s) mismatched: w1: bad; w2: bad' \
  "" \
  "$sample_status"

run_case \
  "status.yaml lower count (Won't fix or pending row) passes" \
  0 1 \
  $'# empty\n' \
  $'[FAIL] edge-cases/rd (4ms) 1/5 word(s) mismatched: w1: bad' \
  "" \
  "$sample_status"

run_case \
  "status.yaml passing run is allowed without stale error" \
  0 0 \
  $'# empty\n' \
  $'[PASS] edge-cases/rd (4ms) ' \
  "" \
  "$sample_status"

run_case \
  "status.yaml higher count fails as regression" \
  1 1 \
  $'# empty\n' \
  $'[FAIL] edge-cases/rd (4ms) 3/5 word(s) mismatched: w1; w2; w3' \
  "status.yaml has only 2 reference-defect row(s)" \
  "$sample_status"

run_case \
  "status.yaml variant row passes independently of base run" \
  0 1 \
  $'# empty\n' \
  $'[FAIL] edge-cases/rd [variant del-reapps-one] (4ms) 1/2 word(s) mismatched: w3' \
  "" \
  "$sample_status"

run_case \
  "status.yaml variant overflow fails as regression" \
  1 1 \
  $'# empty\n' \
  $'[FAIL] edge-cases/rd [variant del-reapps-one] (4ms) 2/2 word(s) mismatched: w3; w4' \
  "status.yaml has only 1 reference-defect row(s)" \
  "$sample_status"

run_case \
  "status.yaml pending-upstream row does not excuse failures" \
  1 1 \
  $'# empty\n' \
  $'[FAIL] edge-cases/pending (4ms) 1/2 word(s) mismatched: x' \
  "UNEXPECTED failure" \
  "$sample_status"

run_case \
  "status.yaml reference-defect does not excuse crash reason" \
  1 1 \
  $'# empty\n' \
  $'[FAIL] edge-cases/rd (4ms) expected crash, engine produced output' \
  "UNEXPECTED expect_crash" \
  "$sample_status"

# expect_crash: true fixture metadata
mkdir -p "$repo/conformance/edge-cases/meta-crash" "$repo/conformance/edge-cases/no-crash"
cat > "$repo/conformance/edge-cases/meta-crash/words.yaml" <<'YAML'
language: MetaCrash
expect_crash: true
words:
  - word: bubu
    expect_fail: true
YAML
cat > "$repo/conformance/edge-cases/no-crash/words.yaml" <<'YAML'
language: NoCrash
words:
  - word: bubu
    expect_fail: true
YAML

run_case \
  "expect_crash metadata passes without known file entry" \
  0 1 \
  $'# empty\n' \
  $'[FAIL] edge-cases/meta-crash (8ms) expected crash, engine produced output'

run_case \
  "expect_crash metadata does not excuse word mismatch" \
  1 1 \
  $'# empty\n' \
  $'[FAIL] edge-cases/meta-crash (8ms) 1/2 word(s) mismatched: bubu: bad' \
  "UNEXPECTED failure"

run_case \
  "expect_crash without metadata or known entry fails" \
  1 1 \
  $'# empty\n' \
  $'[FAIL] edge-cases/no-crash (8ms) expected crash, engine produced output' \
  "UNEXPECTED expect_crash"

# why-not sidecar grading (PROTOCOL.md section 11)
wn_case="$repo/conformance/edge-cases/wn"
mkdir -p "$wn_case"
: > "$wn_case/grammar.xml"
cat > "$repo/rust/target/release/pangloss" <<'SH'
#!/usr/bin/env bash
if [ "${1:-}" = "why-not" ]; then
  cat "$FAKE_WHYNOT_OUTPUT" > "$4"
fi
exit 0
SH
chmod +x "$repo/rust/target/release/pangloss"

run_whynot_case() {
  local name="$1"
  local want_exit="$2"
  local whynot_yaml="$3"
  local whynot_out="$4"
  local want_substr="${5:-}"

  printf '%s\n' "$whynot_yaml" > "$wn_case/whynot.yaml"
  printf '%s\n' "$whynot_out" > "$tmp/whynot.out"
  printf '%s\n' '# empty' > "$repo/rust/tools/known-conformance-divergences.txt"
  rm -f "$repo/conformance/status.yaml"
  : > "$tmp/driver.out"

  set +e
  got_out="$(PATH="$tmp/bin:$PATH" FAKE_DRIVER_EXIT=0 FAKE_DRIVER_OUTPUT="$tmp/driver.out" \
    FAKE_WHYNOT_OUTPUT="$tmp/whynot.out" bash "$repo/rust/tools/run-conformance.sh" --skip-build 2>&1)"
  got_exit=$?
  set -e

  if [ "$got_exit" -ne "$want_exit" ]; then
    echo "FAIL: $name (exit $got_exit, wanted $want_exit)"
    echo "  output: $got_out"
    failed=$((failed + 1))
    return
  fi
  if [ -n "$want_substr" ] && [[ "$got_out" != *"$want_substr"* ]]; then
    echo "FAIL: $name (missing '$want_substr')"
    echo "  output: $got_out"
    failed=$((failed + 1))
    return
  fi
  echo "PASS: $name"
  passed=$((passed + 1))
}

run_whynot_case \
  "whynot asserted row passes on deep subset match and pending row is skipped" \
  0 \
  $'rows:\n  - word: kap\n    status: asserted\n    expect:\n      - { morpheme: ROOT, allomorph: aRestricted }\n    result: rejected\n    failure:\n      kind: stem_name\n      hc_reason: RequiredStemName\n      stem_name: snP1\n      morphs:\n        - { morpheme: ROOT, allomorph: aRestricted }\n  - word: tada\n    status: pending\n    expect:\n      - { morpheme: TA, allomorph: subTa }\n    result: rejected\n    failure:\n      kind: adhoc_prohibition\n      hc_reason: AllomorphCoOccurrenceRules\n      morphs:\n        - { morpheme: TA, allomorph: subTa }\n        - { morpheme: DA, allomorph: aDa }' \
  $'{"word":"kap","expect":[{"morpheme":"ROOT","allomorph":"aRestricted"}],"result":"rejected","failure":{"kind":"stem_name","hc_reason":"RequiredStemName","stem_name":"snP1","plain":"extra","morphs":[{"morpheme":"ROOT","allomorph":"aRestricted","entry_guid":"g"}]}}' \
  "why-not: 1 passed, 0 failed, 1 pending"

run_whynot_case \
  "whynot feature_clash matches features as a set and environment ignores omitted index" \
  0 \
  $'rows:\n  - word: wamwi\n    status: asserted\n    expect:\n      - { morpheme: WAM, allomorph: aWam }\n      - { morpheme: FA, allomorph: subFa }\n    result: rejected\n    failure:\n      kind: feature_clash\n      hc_reason: RequiredSyntacticFeatureStruct\n      features:\n        - { path: head/featNum, required: pl, actual: sg }\n        - { path: head/featPers, required: "1", actual: "(unspecified)" }\n      morphs:\n        - { morpheme: FA, allomorph: subFa }\n  - word: axa\n    status: asserted\n    expect:\n      - { morpheme: ORD, allomorph: aKit }\n    result: rejected\n    failure:\n      kind: environment_unmet\n      hc_reason: Environments\n      environment: { allomorph_id: aKit }' \
  $'{"word":"wamwi","expect":[{"morpheme":"WAM","allomorph":"aWam"},{"morpheme":"FA","allomorph":"subFa"}],"result":"rejected","failure":{"kind":"feature_clash","hc_reason":"RequiredSyntacticFeatureStruct","features":[{"path":"head/featPers","required":"1","actual":"(unspecified)"},{"path":"head/featNum","required":"pl","actual":"sg"}],"morphs":[{"morpheme":"FA","allomorph":"subFa"}]}}\n{"word":"axa","expect":[{"morpheme":"ORD","allomorph":"aKit"}],"result":"rejected","failure":{"kind":"environment_unmet","hc_reason":"Environments","environment":{"allomorph_id":"aKit","index":2}}}' \
  "why-not: 2 passed, 0 failed, 0 pending"

run_whynot_case \
  "whynot unknown result fails distinctly" \
  1 \
  $'rows:\n  - word: kap\n    status: asserted\n    expect:\n      - { morpheme: ROOT, allomorph: aRestricted }\n    result: rejected\n    failure:\n      kind: stem_name\n      hc_reason: RequiredStemName' \
  $'{"word":"kap","expect":[{"morpheme":"ROOT","allomorph":"aRestricted"}],"result":"unknown","stop":{"reason":"unclassified_failure","note":"boom"}}' \
  "UNKNOWN edge-cases/wn kap: unclassified_failure"

run_whynot_case \
  "whynot wrong hc_reason fails" \
  1 \
  $'rows:\n  - word: wamwi\n    status: asserted\n    expect:\n      - { morpheme: WAM, allomorph: aWam }\n    result: rejected\n    failure:\n      kind: feature_clash\n      hc_reason: RequiredSyntacticFeatureStruct\n      features:\n        - { path: head/featNum, required: pl, actual: sg }' \
  $'{"word":"wamwi","expect":[{"morpheme":"WAM","allomorph":"aWam"}],"result":"rejected","failure":{"kind":"feature_clash","hc_reason":"LexicalLookupFeatures","features":[{"path":"head/featNum","required":"pl","actual":"sg"}]}}' \
  "FAIL edge-cases/wn wamwi: failure mismatch"

run_whynot_case \
  "whynot rejects mismatch on extra asserted failure key" \
  1 \
  $'rows:\n  - word: kap\n    status: asserted\n    expect:\n      - { morpheme: ROOT, allomorph: aRestricted }\n    result: rejected\n    failure:\n      kind: stem_name\n      hc_reason: RequiredStemName\n      object: { type: stem_name, id: snP1 }' \
  $'{"word":"kap","expect":[{"morpheme":"ROOT","allomorph":"aRestricted"}],"result":"rejected","failure":{"kind":"stem_name","hc_reason":"RequiredStemName","object":{"type":"stem_name","id":"snOther"}}}' \
  "FAIL edge-cases/wn kap: failure mismatch"

run_whynot_case \
  "whynot preserves # inside words and handles YAML document markers and quoted keys" \
  0 \
  $'---\nrows:\n  - "word": a#b\n    status: asserted\n    expect:\n      - { morpheme: ROOT, allomorph: a1 }\n    result: rejected\n    failure:\n      kind: stem_name\n      hc_reason: BoundRoot' \
  $'{"word":"a#b","expect":[{"morpheme":"ROOT","allomorph":"a1"}],"result":"rejected","failure":{"kind":"stem_name","hc_reason":"BoundRoot"}}' \
  "why-not: 1 passed, 0 failed, 0 pending"

run_whynot_case \
  "whynot handles empty rows cleanly" \
  0 \
  $'---\nrows:\n' \
  "" \
  "why-not: 0 passed, 0 failed, 0 pending"

run_whynot_case \
  "whynot rejects unknown status with exit 2" \
  2 \
  $'rows:\n  - word: kap\n    status: asserteed\n    expect:\n      - { morpheme: ROOT, allomorph: a1 }\n    result: accepted' \
  "" \
  "invalid status"

run_whynot_case \
  "whynot rejects rejected row missing failure with exit 2" \
  2 \
  $'rows:\n  - word: kap\n    status: asserted\n    expect:\n      - { morpheme: ROOT, allomorph: a1 }\n    result: rejected' \
  "" \
  "without failure or failure_any_of"

run_whynot_case \
  "whynot rejects invalid JSONL with exit 2" \
  2 \
  $'rows:\n  - word: kap\n    status: asserted\n    expect:\n      - { morpheme: ROOT, allomorph: a1 }\n    result: accepted' \
  $'not-json' \
  "invalid JSONL"

run_whynot_case \
  "whynot rejects duplicate output row with exit 2" \
  2 \
  $'rows:\n  - word: kap\n    status: asserted\n    expect:\n      - { morpheme: ROOT, allomorph: a1 }\n    result: accepted' \
  $'{"word":"kap","expect":[{"morpheme":"ROOT","allomorph":"a1"}],"result":"accepted"}\n{"word":"kap","expect":[{"morpheme":"ROOT","allomorph":"a1"}],"result":"accepted"}' \
  "duplicate why-not output row"

echo "run-conformance tests: $passed passed, $failed failed"
[ "$failed" -eq 0 ]
