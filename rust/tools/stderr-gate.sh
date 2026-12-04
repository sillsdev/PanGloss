#!/usr/bin/env bash
# Fails when product code switches off the stderr lints without a reviewed allow-list entry, when an
# entry no longer matches the source, when an entry or its count grows against the merge base, when
# the merge base cannot be found, or when the workspace lint configuration stops denying stderr
# writes. The count is of exemption attributes, not of write sites. Allow-list lines are
# `path<TAB>count<TAB>reason`; `#` lines are comments.
set -euo pipefail
cd "$(dirname "$0")/.."
list=tools/stderr-allowlist.txt
fail=0
err() { echo "stderr gate: $*" >&2; fail=1; }

entries() { grep -v '^#' | grep -v '^$' | cut -f1,2 | sort; }

# Every allow/expect/warn attribute (inner, outer or inside cfg_attr), however rustfmt wrapped it,
# whose arguments name a stderr lint or a lint group that contains one.
count_exemptions() {
    perl -0777 -ne '
        my $n = 0;
        while (/(?:#\s*!?\s*\[\s*|cfg_attr\s*\((?:[^()]|\([^()]*\))*?,\s*)(?:allow|expect|warn)\s*\(((?:[^()]|\([^()]*\))*)\)/g) {
            $n++ if $1 =~ /print_stderr|disallowed_methods|dbg_macro|clippy::(?:restriction|all|pedantic|nursery|style|complexity|perf|suspicious|correctness)\b|\bwarnings\b/;
        }
        print "$ARGV\t$n\n" if $n;' "$1"
}
actual=$(find crates -path '*/src/*' -name '*.rs' -print0 | while IFS= read -r -d '' f; do count_exemptions "$f"; done | sort)
listed=$(entries < "$list")

if [ "$actual" != "$listed" ]; then
    err "product files that exempt the stderr lints differ from $list (< listed, > actual)"
    diff <(echo "$listed") <(echo "$actual") >&2 || true
fi

# The deny must stay in the lint configuration, and every crate must inherit it.
grep -qE '^print_stderr *= *"deny"' Cargo.toml || err "Cargo.toml no longer denies clippy::print_stderr"
grep -qE '^disallowed_methods *= *"deny"' Cargo.toml || err "Cargo.toml no longer denies clippy::disallowed_methods"
grep -qE '^dbg_macro *= *"deny"' Cargo.toml || err "Cargo.toml no longer denies clippy::dbg_macro"
grep -q 'std::io::stderr' clippy.toml || err "clippy.toml no longer disallows std::io::stderr"
for c in crates/*/Cargo.toml; do
    awk '/^\[lints\]/{f=1;next} /^\[/{f=0} f&&/^workspace *= *true/{ok=1} END{exit !ok}' "$c" \
        || err "$c does not inherit [workspace.lints]"
done

# Ratchet: neither a new path nor a larger count than the merge base. A missing base is a failure.
git rev-parse --verify -q origin/main >/dev/null || git fetch -q origin main 2>/dev/null || true
git rev-parse --verify -q origin/main >/dev/null || { err "origin/main is not available, so the ratchet cannot run"; exit 1; }
base=$(git merge-base HEAD origin/main) || { err "no merge base with origin/main"; exit 1; }
if git cat-file -e "$base:rust/$list" 2>/dev/null; then
    old=$(git show "$base:rust/$list" | entries)
    while IFS=$'\t' read -r path count; do
        [ -n "$path" ] || continue
        prev=$(echo "$old" | awk -F'\t' -v p="$path" '$1==p {print $2}')
        # A file renamed or split off since the merge base inherits its old entry, so a pure move is not growth.
        if [ -z "$prev" ]; then
            from=$(git diff -M -C --name-status --diff-filter=RC "$base" HEAD | awk -F'\t' -v p="rust/$path" '$3==p {print $2}' | sed 's#^rust/##')
            [ -z "$from" ] || prev=$(echo "$old" | awk -F'\t' -v p="$from" '$1==p {print $2}')
        fi
        if [ -z "$prev" ] || [ "$count" -gt "$prev" ]; then
            err "$path grew in $list; the list may only shrink"
        fi
    done <<< "$listed"
fi
exit $fail
