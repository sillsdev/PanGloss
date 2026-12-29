# quantified-alpha-split-class-tie

**Classification: BUG PIN (PanGloss issue #1873)**

## What it tests

A segment natural class `{d t}` with a member on each side of the 63rd character definition, in an
environment with an optional segment and an alpha variable, where analysis has restored a deleted `t`
beside a written `d`. C# HermitCrab takes the variable from the nearer consonant and gives no parse for
`adub`. PanGloss before the fix tried the class one identity word at a time, took it from the farther
one and returned `ADOB|adub`.

## Results

C# `hc-conformance` self-check at sillsdev/machine f444ec0d, 2026-12-28: all six rows. Without the
deletion rule `adub` parses, `ADOB|adub`. PanGloss at bbc29c36f differs on `adub` only; with the fix
it matches all six.

Forward synthesis of `adob` does give `adub`. Whether C# missing it is a reference defect is open;
the row follows C#.

Oracle: founding-oracle

upstream: https://github.com/sillsdev/fieldworks-parser-conformance/pull/323
