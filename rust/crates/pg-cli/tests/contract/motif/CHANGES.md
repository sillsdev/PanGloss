# Contract ledger

One line per regeneration: the reason, then the digest of the fixtures it produced.

- initial fixtures for every wired Motif surface (#541) (fixtures sha256 61755d942bdeaae3f109a901e29e801c93aeee98c153358d4ffd9e675f33c96c)
- drop retired serve ops health and shadowedAllomorphs from the describe pin (#544 removed them; Motif never read them) (fixtures sha256 4e253d5acf02224df0748188daef7df061ffb7df64ac4d6ac49399032b7b5788)
- add pangloss --version, facts with --stats/--stats-manifest and grammar-health --stored-analyses all to the pin (review of #580) (fixtures sha256 e0903f8ec4b7deef143710fb6588cef77c88fa1e7fa718c459e176a20f83ad46)
- facts schema 10 adds entry_ref (changes/unreleased/266-facts-entry-ref.md, #266) (fixtures sha256 b9bc49a41f66ef0f2b245dfc4c46fd69eb736f817121cf9cb5699e598c8334b4)
- changes/unreleased/607-entry-ref-ref-type.md: snapshot format version 2 (fixtures sha256 c9f893b47734c5cdaa6dd419477f39439f5eb93a9ce9cd2697449d37e781a00e)
- S6 shared parser: --guess/--always-enforce-final-templates take optional =bool, generate positionals, fst/cost flags (#540) (fixtures sha256 ad97354fc4cdcfb9926f21542a5a6987b931214aa68c6bdad86a98c268cab6df)
- S6 shared parser: --guess/--always-enforce-final-templates take optional =bool, generate positionals, fst/cost flags (changes/unreleased/540-shared-argument-parser.md, #540) (fixtures sha256 80dff10cce8f67a7b007b7164347b5a5351802c2dd97cca4ce47ae4ef2fc8d03)
