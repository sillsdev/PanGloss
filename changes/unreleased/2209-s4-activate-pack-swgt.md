---
semantics: false
breaking: false
---

Activate pack-embedded `SWGT` speller weights per grammar slot in `suggest` when a request supplies no explicit weights override, include per-slot `SWGT` identities and live-document flags in `SuggestCache` keying, make `Session::set_speller_weights_of` fail on duplicate or out-of-range slots, and tighten `pack_payload`'s `Session::open_pack` test (#2209).
