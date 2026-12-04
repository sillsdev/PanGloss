# Duplicate environments free-fluctuate

Pins PanGloss #848: `env_set_equal` compared allomorph environment lists as a multiset, while Machine keeps
`Allomorph._environments` in a `HashSet` and compares with `SetEquals` (`Allomorph.cs:14,102`). An allomorph that
lists a structurally equal environment twice (two FieldWorks environments of the same shape) therefore
free-fluctuates with a sibling that lists it once; PanGloss blocked the sibling (`kots` had no parse).

C# verdict: `kots` parses as DUP+SSFX, `pols` (environment sets differ) has no parse. Replayed with `hc-conformance`
self-check at the machine pin (cache `002bef18`). Source of the bug: the Rust port.

FieldWorks-producible: two environments with the same structure attached to one allomorph.
upstream: https://github.com/sillsdev/fieldworks-parser-conformance/pull/123

Oracle: founding-oracle
