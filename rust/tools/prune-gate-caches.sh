#!/usr/bin/env bash
# Delete Actions caches nothing can restore, to keep the repository under its 10 GB budget (eviction otherwise
# drops main's live sets first). Needs `gh` logged in with repo access; DRY_RUN=1 lists without deleting.
#   - every cache on a tag ref (readable only by that tag; release.yml no longer saves them);
#   - every cache on a pull-request or merge-queue ref (readable only by that ref);
#   - on main, every rust-cache set (`v0-rust-*`) except the newest per key prefix: the trailing hash is the
#     Cargo.lock/toolchain digest, so an older hash is a set the current lockfile no longer matches.
# Run when `gh api repos/sillsdev/PanGloss/actions/cache/usage` nears 10 GB; cache-warm.yml refills main's sets.
set -euo pipefail
repo="${REPO:-sillsdev/PanGloss}"
gh cache list -R "$repo" --limit 500 --json id,key,ref,createdAt,sizeInBytes | python3 -I -c '
import json, re, sys
caches = json.load(sys.stdin)
newest = {}
for c in caches:
    if c["ref"] == "refs/heads/main" and c["key"].startswith("v0-rust-"):
        prefix = re.sub(r"-[0-9a-f]{8}$", "", c["key"])
        if prefix not in newest or c["createdAt"] > newest[prefix]["createdAt"]:
            newest[prefix] = c
for c in caches:
    if c["ref"] != "refs/heads/main":
        stale = True
    elif c["key"].startswith("v0-rust-"):
        stale = newest[re.sub(r"-[0-9a-f]{8}$", "", c["key"])]["id"] != c["id"]
    else:
        stale = False
    if stale:
        print(c["id"], c["sizeInBytes"], c["ref"], c["key"])
' | while read -r id size ref key; do
  echo "delete $id ($((size / 1048576)) MB) $ref $key"
  [ "${DRY_RUN:-0}" = 1 ] || gh cache delete "$id" -R "$repo"
done
