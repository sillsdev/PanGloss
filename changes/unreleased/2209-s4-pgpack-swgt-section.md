---
semantics: false
breaking: false
---
- Added optional unsigned container v2 `SWGT` (`TAG_SWGT`) speller-weights section (256 KiB cap, uncompressed, excluded from `MNFT` fingerprint and Ed25519 signature, covered by outer SHA-256 and `max_total_unpacked_bytes`), `replace_speller_weights_section_v2`, and `LoadedPackBundle::speller_weights_payload` propagation (#2209).
