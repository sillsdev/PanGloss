# The screen's template stage

With `screen --template-stage on` (default off), a screen over a second cascade, which replaces the plain screen when the stage binds, that reads each suffix-only template as a pass
instead of a pool of affixes. It removes `yes` answers for words HermitCrab rejects (ADR 0017: extra accepts cost
precision, never correctness) and never adds one. Slice 1 of the precision work (#1083) bounded passes by a layer
count; this stage is unbounded, and its cascade answers every word in one run (see "One run per word").

## What it models

HermitCrab feeds a template's output only to ordinary rules (`SynthesisStratumRule.ApplyTemplates`), so one
Unordered stratum derives `rules* pass? (rules+ pass?)*`. A pass is one template: its slots in ascending order, each
slot at most once, one rule of the slot. When every slot allomorph is an edge suffix, a pass is one contiguous run at
the right edge and one layer encodes the suffix side as `pool* (pass pool+)* pass?` (`zone/pass.rs`). `S` is "a pass
may start", `R` is "a pass just ended, a pool token must come first".

- **Prefix switch.** A pool prefix token on the left sends the suffix side to the plain pool: the ordinary rule that
  separates two passes may stand on the other side of the stem and leave no suffix token.
- **Feature structures** (`pass_model.rs`). The states are the stem's syntactic feature structures projected onto the
  features some requirement names, closed under the pool rules, the template openings (`required_syn_fs`) and each
  pass's slot steps. A later stratum starts from the closure of the earlier strata's rules. The model has one state
  when the closure passes `MODEL_STATE_CAP`, counted in `Accounting::flat_pass_zones` (a grammar with families is
  refused by the cascade build before any zone exists).
- **Fallback to the pool.** A stratum keeps the plain pool zone when any slot rule is interior, compounding,
  reduplicating, non-head, or writes a prefix, or the stratum has an interior pool rule (zone copies would reset the feature state). The stage then builds nothing for that stratum, and
  `template_stage_applies` is false when no stratum qualifies (no stage cascade is built).
- **Vacuous strata are skipped.** Before any automaton is built, the rule-symbol automaton of a stratum's pass zone
  (pool moves, template chains, the feature-structure states) is checked for universality by subset construction
  (`stage_is_vacuous`, cap 20,000 subsets, over the cap it counts as binding). Both zones carry the same arcs per rule,
  so a universal automaton means the pass zone accepts everything the pooled zone does: the stage rejects nothing there,
  the stratum is built as the pooled zone (`Accounting::vacuous_pass_strata`), and a grammar with no binding stratum
  builds no stage cascade (`template_stage_need`: `build.templateStage` `none (vacuous)`).
- **Short templates are skipped (cost rule).** A grammar whose qualifying templates all have fewer than three slots
  (`MIN_STAGE_SLOTS`) builds no stage cascade (`StageNeed::Short`, `build.templateStage` `none (short templates)`; checked before vacuity, so no rule alternatives are built for it). The
  stage's start-up cost is about the same for any template (WSL, diagnostic, not an instruction count: tam +0.38 s and +2.6 G instructions, sme
  +1.25 s and +9.1 G), but its rejections grow with template length: sme (one 2-slot and seven 1-slot templates)
  gained 0 of 278 false `yes` for +1.25 s, tam (templates of up to 15 slots) went 857 to 374 and cost 2.72 s against
  3.37 s over 1000 words (-19%, break-even about 380 words). The rule gives up, for such grammars, only the stage's
  rejection of a repeated slot, a swapped pair in a 2-slot template, two passes with no ordinary rule between, and a
  template opening on a stem that fails its requirement. It is a cost heuristic, not a soundness argument: the screen
  answers stay sound either way, and a plain `no` is never changed.
- **Bookkeeping.** A pass zone must contain the identity from its start state (built-in self-test). A slot rule has no
  arc only when the model proves every template listing it can never open (`Accounting::model_closed_rules`, derived
  from the model, not from the arcs); any other slot rule without an arc is a build error.

- **Budget.** The stage's cascade builds on the same `BuildMeter` (`pg-cascade`) as the plain one, so the screen's byte and step limits cover both; phonology net construction uses `pg-foma::meter::Meter`, which returns `Err(AdmissionRefusal)` immediately and drops partial `Fsm`s on budget refusal ([ADR 0026](../adr/0026-cascade-runtime-compiler-seam.md)). A build that runs out on the stage is refused with its budget code and the plain screen answers alone.

## When it is built

`screen --template-stage` asks for it by name. `batch --screen-first` and the `screen` op decide with one rule, `StageChoice::ForWords`:
build it for 800 words or more (`STAGE_PAYS_WORDS`). Measured on the tam grammar in instructions (one thread, 3,000 random words): the stage
adds 16.8 G to the build, and the share of parse steps saved goes from 18.1% to 38.3%, so it is repaid after 799 words; at 3,000 words
the run costs 224.8 G against 271.1 G with the plain screen and 319.1 G with none.
A stored stage in `--cache-dir` does not change the rule: on tam a warm run still pays 16.0 G for the stage against 17.6 G cold, because
the layers are reduced and the co-reach table is built again after they are read.
The op reuses the session's plain cascade for the second screen, so only the stage is built then. It builds in the background: the plain screen
answers long requests until it is ready, and for the rest of the session when the build fails. Whether the grammar has a stage at all is decided
in that build, so no request pays for the check. A session that got a long request holds both screens, and each build has the full byte limit.

## Required slots (off)

`TemplateStage::required_slots` makes a non-empty pass fill every non-optional slot (HermitCrab `ApplySlots` returns
without output at an unfilled required slot); an empty pass is always allowed. It is a build option that defaults to
off. A reviewer must clear, with C# replays, before it can default on:

1. **Partial roots and partial words.** `SynthesisAffixTemplatesRule` opens no template for a partial root and passes
   a partial word through when an applicable template yields nothing. Confirm no HermitCrab derivation puts a
   partly filled pass on the surface for such a word, including a root made partial by a partial rule
   (`Word.IsPartial`) and a guessed root with an empty feature structure (`Morpher.cs:617`).
2. **Compounding.** A head's pass beside a compounding rule: the non-head's own affixes, a compound between two
   passes, and a template whose slot rule is also a stratum rule. Confirm the pass's contiguity holds when a non-head
   block sits on the suffix side.
3. **Family stem swap.** `ChooseInflectionalStem` replaces the root before the slots run: confirm the swapped stem
   fills the same slots, so a required slot the swap makes unfillable cannot hide a derivation.
4. **Realizational and final flags.** The `RealizationalFeatureStruct` unifiability gate and `IsFinal` /
   `IsLastAppliedRuleFinal` are not modelled: confirm they only remove derivations.
5. **Phonology.** Deletion or epenthesis that leaves a required slot's allomorph with no surface material still takes
   the slot's arc in the zone (it sits before the phonology layers); confirm for deletion-with-partial-rules grammars.

Evidence needed: the mode-3 rows of every lane (0 `no` on HC-accepted), a partial-root and a compound fixture pair run
on C#, and the conformance gate with the option on.
- **One run per word.** The stage cascade differs from the plain one only in its pass zones, so the service reads the screen over it alone: its `no` is the plain `no` or a narrowed `yes`, and a word it passes is one the plain cascade passes (WSL, tam rows identical to the two-screen order: 937 `no`). Running the plain screen first and the stage after every `yes` cost 1.50x the instructions per word on Windows; the plain cascade is still built for queries.
