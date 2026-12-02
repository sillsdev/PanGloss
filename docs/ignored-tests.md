# Ignored tests

Every `#[ignore]` (or `#[cfg_attr(..., ignore)]`) must have a reason string that says `runner: <command>`, or cites a broken-test issue `sillsdev/PanGloss#N`. The source guard `rust/crates/pg-cli/tests/ignored_tests_name_a_runner.rs` (in `source_guards`, run by CI and preland) fails otherwise. A `pg.ps1` runner must name a real `-Mode`. A test with no runner is deleted, not ignored. The reason strings are the inventory; list them with `git grep -n 'runner:' -- rust/crates`.

The real-language corpora (`samples/data/*-hc.xml`, `*-words.txt`, `*.fwdata`) are private and gitignored, so no CI job has them and none runs the corpus-gated tests. They run locally with `rust/tools/pg.ps1 -Mode corpus-test -Package <crate> [-Filter <test>]`, which refuses to start when a declared corpus (`rust/tools/corpus-manifest.json`) is missing and runs `--run-ignored all`. `rust/tools/typology-speedup.sh` runs `full_corpus_report`. `rust/.config/nextest.toml` excludes nothing by default.
