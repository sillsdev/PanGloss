---
breaking: true
semantics: false
---
- Rename `predict` request field `preferredShells` to `preferredFrames` (and schema type `PreferredShell` to `PreferredFrame`) with no legacy alias, and fix `constrain` `order: "surface"` when a prefix chain precedes a required suffix slot so it returns `valid: true, canEnd: false` with the required suffix slots in `nextSlots` (#1545). Clients calling `predict` must rename `preferredShells` to `preferredFrames`.
