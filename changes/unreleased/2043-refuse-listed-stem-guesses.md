---
breaking: true
---
- Add opt-in `ParseOptions::refuse_listed_stem_guesses` (off by default) to drop guessed roots whose case-sensitive NFD surface form matches a listed or overlay-supplied stem allomorph, and report each refusal in the new `ParseOutcome::refused_listed_stem_guesses` field (#2043). Clients constructing `ParseOutcome` literals must initialize `refused_listed_stem_guesses`.
