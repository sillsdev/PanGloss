---
breaking: true
---
- Compiled screens now build a Tier-1 bisimulation-reduced epsilon-free `SurfaceNfa` (up to 16 MiB) for plain yes/no and edit-distance survivor screening on the base stack, falling back cleanly to Tier-2 symbolic screening when over budget or when supplied roots/overlays are active (#2115). Screen codec version advances from 3 to 4 with an optional trailing `SurfaceNfa` payload, so `--cache-dir` `.pgsr` entries rebuild once and older engines refuse newly written v4 `SCRN` sections.
