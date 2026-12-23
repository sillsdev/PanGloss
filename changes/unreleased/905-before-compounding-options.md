---
semantics: true
breaking: true
---

- The compound rule options `inflectBeforeCompounding` (FieldWorks LT-22721) and `deriveBeforeCompounding` (our proposal, sillsdev/machine#676) now work (HC XML attributes; snapshot `parserParameters.compoundRuleBeforeCompounding`; both off by default). With one on, the rule's non-head may carry up to two affixes (non-final template slots, or derivational rules), confirmed by forward synthesis; hitting the two-affix bound reports the usual "search capped". The cascade backend refuses such a grammar by rule and option name, and `pangloss screen` answers `undecided` for every word of it, never `no`, so each word needs a full parse. The warning `grammar.compound-rule.before-compounding-not-honoured` is gone: a client that matches that code removes it. A grammar that sets neither option parses as before (#905, divergence 143). **Cost:** with an option on, every word of that grammar costs more work, 1.8x to 2.9x for inflect and about 5x for derive on a large grammar, and a long word can reach the per-word work cap (#934).
