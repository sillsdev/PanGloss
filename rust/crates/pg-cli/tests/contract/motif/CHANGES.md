# Contract ledger

One line per regeneration: the reason, then the digest of the fixtures it produced.

- initial fixtures for every wired Motif surface (#541) (fixtures sha256 61755d942bdeaae3f109a901e29e801c93aeee98c153358d4ffd9e675f33c96c)
- drop retired serve ops health and shadowedAllomorphs from the describe pin (#544 removed them; Motif never read them) (fixtures sha256 4e253d5acf02224df0748188daef7df061ffb7df64ac4d6ac49399032b7b5788)
- add pangloss --version, facts with --stats/--stats-manifest and grammar-health --stored-analyses all to the pin (review of #580) (fixtures sha256 e0903f8ec4b7deef143710fb6588cef77c88fa1e7fa718c459e176a20f83ad46)
- facts schema 10 adds entry_ref (changes/unreleased/266-facts-entry-ref.md, #266) (fixtures sha256 b9bc49a41f66ef0f2b245dfc4c46fd69eb736f817121cf9cb5699e598c8334b4)
- changes/unreleased/607-entry-ref-ref-type.md: snapshot format version 2 (fixtures sha256 c9f893b47734c5cdaa6dd419477f39439f5eb93a9ce9cd2697449d37e781a00e)
- S6 shared parser: --guess/--always-enforce-final-templates take optional =bool, generate positionals, fst/cost flags (changes/unreleased/540-shared-argument-parser.md, #540) (fixtures sha256 fc1b010847404dc1b235df61a0a66a549d92a0b11f4c7482d0ef868b6527e78e)
- S8 of #552: outputs become flags; schema + schemaVersion on every JSON document (changes/unreleased/540-outputs-become-flags.md, #540, #546) (fixtures sha256 a25ced518d6c29147ea5575d244b2b457bf657e9dbd3ab242cf9dfe9df42ce4b)
- parse-analysis id, phonology-examples --out and schemaVersion, facts context schema (fixtures sha256 f11a3928cf3b68801a402e6aab74f46e7c6904d63e1af824ec5dbb98eecd7056)
- serve 4: ready carries required diagnostics (changes/unreleased/642-serve-ready-diagnostics.md, #642) (fixtures sha256 10f55b822eb61508b1407643f3bb75a67faeda861e8f40d970fd02e53ec4d1bd)
- trace stop reasons: pangloss.diagnostic schemaVersion 3, route on paths, environment_unmet, cut reasons (changes/unreleased/836-trace-stop-reasons.md, #836) (fixtures sha256 21ea724c59b457a465162c5b97c44471a4acd026adad009d1e6146e856fbb2eb)
- trace stop compound_nonhead_not_root (changes/unreleased/867-compound-nonhead-not-root.md, #867) (fixtures sha256 8e11a3a523857de0b356ec9398b847c642c3abf838b4254a9bcfbca357bb85b1)
- trace stop compound_nonhead_not_root aggregated per subrule with a capture quota (changes/unreleased/867-compound-nonhead-not-root.md, #867) (fixtures sha256 30c923b6c0ee83002d4e01abe8b250b2c0ce4b493da8356128e42e4078916562)
- quarantine the old FST backend (rebased past #870): describe loses --prefilter and grammar-health --fst, --engine accepts only hc (changes/unreleased/869-quarantine-old-fst.md, #869) (fixtures sha256 9e9a8ac55989663bd1fd4cb06693d12ab31415397b4a346262a3034239aaa984)
- trace compounding failures reach the recorder (changes/unreleased/879-compound-recorder-events.md, #879) (fixtures sha256 2a7baa2a175420f3f0cbc5bcd310c9fe20de188da9ff99ffea5597fd070a4f0b)
- serve parse gains analyses and morphSpans request fields (changes/unreleased/895-serve-parse-analyses.md) (fixtures sha256 8a08da8d059c82e515f5d39be45d908f0d60ed274903d16263c1265dc81f658a)
- 1080 stems op: snapshot format 4 (changes/unreleased/1080-stems-op.md) (fixtures sha256 d465d75887ee94a91939faebdc822905381fb8afa16bb04949621b64a3eada5d)
- inventory answers stemClasses (additive, #1080) (fixtures sha256 90be68158ce67c4d200e3460be46039ca0f0b40623d7be3bd2974328dc5f2ec8)
- describe pin catches up with main (lexicon serve op, #1112); describe pinned exactly (#1119) (fixtures sha256 1e971b9b28fceda5a75f2ee7031d91cc5f8a478fba1751eb2682abf916fb6424)
- lexicon answer carries grammarFingerprint (changes/unreleased/1127-lexicon-grammar-fingerprint.md, #1127) (fixtures sha256 a44f6e0d3783050a8c0c37d86f45f5866b9183ca044bec3b89ba77f2c6b1db86)
- stems batch limits in the describe pin (changes/unreleased/1080-stems-op.md, #1084) (fixtures sha256 fd09be0722c9edc9098c502ddb26a154673bf2a50f8ffedcb8c8352f7abf5f7e)
