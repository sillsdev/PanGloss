#!/usr/bin/env bash
# Fails when a product source file allows the stderr lints without a reviewed allow-list entry, when
# an entry no longer matches the file, or when an entry or its count grows against the merge base.
# Allow-list lines are `path<TAB>count<TAB>reason`; `#` lines are comments.
set -euo pipefail
cd "$(dirname "$0")/.."
list=tools/stderr-allowlist.txt
fail=0

entries() { grep -v '^#' | grep -v '^$' | cut -f1,2 | sort; }

# Actual: every product file with an allow attribute for the stderr lints, with its attribute count.
actual=$(grep -rcE 'allow\(.*clippy::(print_stderr|disallowed_methods)' crates --include='*.rs' \
    | grep -E '^crates/[^/]+/src/' | grep -v ':0$' | sed -E 's/:([0-9]+)$/\t\1/' | sort)
listed=$(entries < "$list")

if [ "$actual" != "$listed" ]; then
    echo "stderr gate: product files that allow the stderr lints differ from $list" >&2
    diff <(echo "$listed") <(echo "$actual") >&2 || true
    fail=1
fi

# Ratchet: neither a new path nor a larger count than the merge base.
base=$(git merge-base HEAD origin/main 2>/dev/null || true)
if [ -n "$base" ] && git cat-file -e "$base:rust/$list" 2>/dev/null; then
    old=$(git show "$base:rust/$list" | entries)
    while IFS=$'\t' read -r path count; do
        prev=$(echo "$old" | awk -F'\t' -v p="$path" '$1==p {print $2}')
        if [ -z "$prev" ] || [ "$count" -gt "$prev" ]; then
            echo "stderr gate: $path grew in $list; the list may only shrink" >&2
            fail=1
        fi
    done <<< "$listed"
fi
exit $fail
