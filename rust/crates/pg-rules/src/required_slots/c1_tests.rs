use super::*;
use crate::stratum::WordBudget;
use pg_fst::Segment;

struct Rng(u64);

impl Rng {
    fn next_u64(&mut self) -> u64 {
        self.0 = self.0.wrapping_mul(6364136223846793005).wrapping_add(1);
        self.0
    }

    fn range(&mut self, n: usize) -> usize {
        (self.next_u64() as usize) % n
    }

    fn bool(&mut self, num: usize, den: usize) -> bool {
        self.range(den) < num
    }
}

fn seg(lane: u64, optional: bool, iterative: bool) -> Segment {
    Segment {
        lanes: smallvec::smallvec![lane],
        optional,
        iterative,
        explicit_full: Vec::new(),
    }
}

fn with_unlimited_work<R>(f: impl FnOnce() -> R) -> (R, usize) {
    let budget = WordBudget::new(usize::MAX);
    let _scope = budget.enter();
    let out = f();
    (out, budget.work_steps())
}

#[test]
fn masked_matches_unmasked_embeds_and_all_present_across_lengths_and_stars() {
    let constraints: Vec<Vec<u64>> = (0..4).map(|k| vec![1u64 << k]).collect();
    let mut rng = Rng(0xC1_5EED_1884);

    for &len in &[0usize, 1, 2, 3, 7, 16, 63, 64] {
        for _ in 0..80 {
            let segs: Vec<Segment> = (0..len)
                .map(|_| {
                    // Use 1-bit or 2-bit masks so unifiable() has overlaps and misses.
                    let lane = match rng.range(6) {
                        0 => 0b0001,
                        1 => 0b0010,
                        2 => 0b0100,
                        3 => 0b1000,
                        4 => 0b0011,
                        _ => 0b1100,
                    };
                    let optional = rng.bool(1, 3);
                    let iterative = optional && rng.bool(1, 2);
                    seg(lane, optional, iterative)
                })
                .collect();

            let seq_len = 1 + rng.range(5);
            let sequence: Box<[ConstraintId]> = (0..seq_len)
                .map(|_| ConstraintId(rng.range(constraints.len()) as u32))
                .collect();
            let pre = rng.range(seq_len + 1);
            let post = rng.range(seq_len - pre + 1);
            let allomorph = AllomorphSummary {
                sequence,
                pre,
                post,
            };

            let mut walk = SlotWalk::start();
            if len > 0 && rng.bool(2, 3) {
                let lo = (rng.range(len + 2) as isize) - 1;
                let hi = match rng.range(4) {
                    0 => isize::MAX,
                    _ => rng.range(len + 2) as isize,
                };
                walk.narrow(lo, hi);
            }
            let rl = if rng.bool(1, 4) {
                UNBOUNDED
            } else {
                rng.range(len + 3)
            };
            let rr = if rng.bool(1, 4) {
                UNBOUNDED
            } else {
                rng.range(len + 3)
            };
            walk.advance(true, rl, rr);

            let (expected, exp_work) =
                with_unlimited_work(|| embeds(&allomorph, &segs, &walk, &constraints));
            let mut scratch = LookaheadScratch::new(segs.clone());
            assert!(scratch.index.is_some(), "len={len} should use masked index");
            let (actual, act_work) = with_unlimited_work(|| {
                embeds_masked(
                    &allomorph,
                    scratch.index.as_mut().unwrap(),
                    &segs,
                    &walk,
                    &constraints,
                )
            });
            assert!(
                act_work <= exp_work,
                "masked embeds must never spend more work than unmasked: act={act_work} exp={exp_work} len={len}"
            );

            match (expected, actual) {
                (Some(None), Some(None)) => {}
                (Some(Some(e)), Some(Some(a))) => {
                    assert_eq!(
                        (e.prefix_end, e.suffix_start),
                        (a.prefix_end, a.suffix_start),
                        "mismatch len={len} pre={pre} post={post} lo={} hi={} rl={rl} rr={rr} seq={:?}",
                        walk.lo(),
                        walk.hi(),
                        allomorph.sequence
                    );
                }
                _ => panic!("expected/actual differ for len={len} pre={pre} post={post}"),
            }

            let (exp_all, _) = with_unlimited_work(|| all_present(&allomorph, &segs, &constraints));
            let (act_all, _) = with_unlimited_work(|| {
                all_present_masked(
                    &allomorph,
                    scratch.index.as_mut().unwrap(),
                    &segs,
                    &constraints,
                )
            });
            assert_eq!(exp_all, act_all, "all_present mismatch len={len}");
        }
    }

    // len == 65 must fall back to the unmasked path.
    let segs65: Vec<Segment> = (0..65)
        .map(|i| seg(1u64 << (i % 4), false, false))
        .collect();
    let scratch65 = LookaheadScratch::new(segs65);
    assert!(
        scratch65.index.is_none(),
        "len=65 must use unmasked fallback"
    );
}

#[test]
fn masked_matches_unmasked_at_star_boundaries() {
    let constraints = vec![vec![0b01u64], vec![0b10u64]];
    let allo = AllomorphSummary {
        sequence: Box::new([ConstraintId(0), ConstraintId(0)]),
        pre: 1,
        post: 1,
    };
    // Star at walk.lo()+1, walk.hi()-1, and len-1, plus forward_end reusable by post.
    let segs = vec![
        seg(0b10, false, false),
        seg(0b01, true, true),
        seg(0b10, false, false),
        seg(0b01, true, true),
    ];
    for (lo, hi) in [(-1, isize::MAX), (0, 2), (0, 4), (2, 4)] {
        let mut walk = SlotWalk::start();
        walk.narrow(lo, hi);
        walk.advance(true, 2, 2);
        let (exp, _) = with_unlimited_work(|| embeds(&allo, &segs, &walk, &constraints));
        let mut scratch = LookaheadScratch::new(segs.clone());
        let (act, _) = with_unlimited_work(|| {
            embeds_masked(
                &allo,
                scratch.index.as_mut().unwrap(),
                &segs,
                &walk,
                &constraints,
            )
        });
        assert_eq!(
            exp.map(|o| o.map(|e| (e.prefix_end, e.suffix_start))),
            act.map(|o| o.map(|e| (e.prefix_end, e.suffix_start))),
            "star boundary lo={lo} hi={hi}"
        );
    }
}

#[test]
fn narrow_early_stops_on_full_window_and_trailing_star() {
    let constraints = vec![vec![0b001u64], vec![0b010u64], vec![0b100u64]];
    let slot_id = SlotSummaryId(0);

    // Case 1: pre == 0 && post == 0 allomorph widens maximally and stops before later allomorphs.
    let tables = RequiredSlotTables {
        constraints: constraints.clone(),
        slots: vec![SlotSummary {
            impure: false,
            suppliable: false,
            budget: 0,
            table: None,
            supply: Box::new([]),
            unordered: false,
            may_always_unapply: false,
            reach_left: 0,
            reach_right: 0,
            allomorphs: vec![
                AllomorphSummary {
                    sequence: Box::new([ConstraintId(0)]),
                    pre: 0,
                    post: 0,
                },
                AllomorphSummary {
                    sequence: Box::new([ConstraintId(1), ConstraintId(2)]),
                    pre: 1,
                    post: 1,
                },
            ],
        }],
        templates: vec![Box::new([slot_id])],
        template_cover: vec![TemplateCover::default()],
    };
    let segs = vec![
        seg(0b001, false, false),
        seg(0b010, false, false),
        seg(0b100, false, false),
    ];
    let mut scratch = LookaheadScratch::new(segs);
    let mut walk = SlotWalk::start();
    let (refused, work) = with_unlimited_work(|| {
        tables.cannot_unapply(TemplateId(0), 0, slot_id, true, &mut scratch, &mut walk)
    });
    assert!(!refused);
    assert_eq!((walk.lo(), walk.hi()), (-1, 3));
    // Only ConstraintId(0) was tested, stopping at the first match (ord 0).
    assert_eq!(work, 1);
    assert_eq!(scratch.index.as_ref().unwrap().mask_count(), 1);

    // Case 2: suffix allomorph matching trailing star yields suffix_start == segs.len() and stops early.
    let tables2 = RequiredSlotTables {
        constraints,
        slots: vec![SlotSummary {
            impure: false,
            suppliable: false,
            budget: 0,
            table: None,
            supply: Box::new([]),
            unordered: false,
            may_always_unapply: false,
            reach_left: 0,
            reach_right: 1,
            allomorphs: vec![
                AllomorphSummary {
                    sequence: Box::new([ConstraintId(0)]),
                    pre: 0,
                    post: 1,
                },
                AllomorphSummary {
                    sequence: Box::new([ConstraintId(1)]),
                    pre: 1,
                    post: 0,
                },
            ],
        }],
        templates: vec![Box::new([slot_id])],
        template_cover: vec![TemplateCover::default()],
    };
    let segs2 = vec![seg(0b010, false, false), seg(0b001, true, true)];
    let mut scratch2 = LookaheadScratch::new(segs2);
    let mut walk2 = SlotWalk::start();
    let (refused2, work2) = with_unlimited_work(|| {
        tables2.cannot_unapply(TemplateId(0), 0, slot_id, true, &mut scratch2, &mut walk2)
    });
    assert!(!refused2);
    assert_eq!((walk2.lo(), walk2.hi()), (-1, 2));
    assert_eq!(work2, 1);
    assert_eq!(scratch2.index.as_ref().unwrap().mask_count(), 1);
}

#[test]
fn slot_verdict_upgrades_pass_any_to_pass_and_distinguishes_unordered_summary_when_walk_ordered() {
    let constraints = vec![vec![0b01u64], vec![0b10u64]];
    let slot_id = SlotSummaryId(0);
    let tables = RequiredSlotTables {
        constraints: constraints.clone(),
        slots: vec![SlotSummary {
            impure: false,
            suppliable: false,
            budget: 0,
            table: None,
            supply: Box::new([]),
            unordered: false,
            may_always_unapply: false,
            reach_left: 1,
            reach_right: 0,
            allomorphs: vec![AllomorphSummary {
                sequence: Box::new([ConstraintId(0)]),
                pre: 1,
                post: 0,
            }],
        }],
        templates: vec![Box::new([slot_id])],
        template_cover: vec![TemplateCover::default()],
    };
    let segs = vec![seg(0b01, false, false), seg(0b10, false, false)];
    let mut scratch = LookaheadScratch::new(segs);

    // First query with has_earlier_slot = false caches PassAny.
    let mut w1 = SlotWalk::start();
    let (r1, _) = with_unlimited_work(|| {
        tables.cannot_unapply(TemplateId(0), 0, slot_id, false, &mut scratch, &mut w1)
    });
    assert!(!r1);
    assert_eq!((w1.lo(), w1.hi()), (-1, isize::MAX));

    // Second query with has_earlier_slot = true must upgrade to Pass { lo, hi } and narrow walk.
    let mut w2 = SlotWalk::start();
    let (r2, _) = with_unlimited_work(|| {
        tables.cannot_unapply(TemplateId(0), 0, slot_id, true, &mut scratch, &mut w2)
    });
    assert!(!r2);
    assert_eq!((w2.lo(), w2.hi()), (0, 2));

    // Third query with narrow = true hits cached Pass { lo: 0, hi: 2 } with zero work.
    let mut w3 = SlotWalk::start();
    let (r3, work3) = with_unlimited_work(|| {
        tables.cannot_unapply(TemplateId(0), 0, slot_id, true, &mut scratch, &mut w3)
    });
    assert!(!r3);
    assert_eq!(work3, 0);
    assert_eq!((w3.lo(), w3.hi()), (0, 2));

    // An unordered slot summary queried while walk.is_ordered() == true must still key on walk bounds.
    let unordered_tables = RequiredSlotTables {
        constraints,
        slots: vec![SlotSummary {
            impure: false,
            suppliable: false,
            budget: 0,
            table: None,
            supply: Box::new([]),
            unordered: true,
            may_always_unapply: false,
            reach_left: 0,
            reach_right: 0,
            allomorphs: vec![AllomorphSummary {
                sequence: Box::new([ConstraintId(0)]),
                pre: 1,
                post: 0,
            }],
        }],
        templates: vec![Box::new([slot_id])],
        template_cover: vec![TemplateCover::default()],
    };
    let mut uscratch =
        LookaheadScratch::new(vec![seg(0b10, false, false), seg(0b01, false, false)]);
    let mut uw1 = SlotWalk::start();
    uw1.advance(true, 1, 0);
    uw1.narrow(0, 2);
    let (ur1, _) = with_unlimited_work(|| {
        unordered_tables.cannot_unapply(TemplateId(0), 0, slot_id, true, &mut uscratch, &mut uw1)
    });
    assert!(!ur1);

    let mut uw2 = SlotWalk::start();
    uw2.advance(true, 1, 0);
    uw2.narrow(-1, 1);
    let (ur2, _) = with_unlimited_work(|| {
        unordered_tables.cannot_unapply(TemplateId(0), 0, slot_id, true, &mut uscratch, &mut uw2)
    });
    assert!(
        ur2,
        "must not reuse ordered verdict from a different window"
    );
}

#[test]
fn work_budget_exhaustion_is_never_cached_on_masked_or_fallback_paths() {
    let tables = RequiredSlotTables {
        constraints: vec![vec![0b01u64]],
        slots: vec![SlotSummary {
            impure: false,
            suppliable: false,
            budget: 0,
            table: None,
            supply: Box::new([]),
            unordered: false,
            may_always_unapply: false,
            reach_left: 0,
            reach_right: 0,
            allomorphs: vec![AllomorphSummary {
                sequence: Box::new([ConstraintId(0)]),
                pre: 0,
                post: 0,
            }],
        }],
        templates: vec![Box::new([SlotSummaryId(0)])],
        template_cover: vec![TemplateCover::default()],
    };

    for len in [5usize, 65] {
        let segs: Vec<Segment> = (0..len).map(|_| seg(0b10, false, false)).collect();
        let mut scratch = LookaheadScratch::new(segs);
        let mut walk = SlotWalk::start();
        {
            let tiny = WordBudget::new(2);
            let _scope = tiny.enter();
            assert!(
                !tables.cannot_unapply(
                    TemplateId(0),
                    0,
                    SlotSummaryId(0),
                    false,
                    &mut scratch,
                    &mut walk
                ),
                "budget exhaustion must return false conservatively (len={len})"
            );
        }
        assert!(
            scratch.verdicts.is_empty(),
            "exhaustion must not cache verdict (len={len})"
        );
        if let Some(index) = &scratch.index {
            assert!(
                index.mask_count() == 0,
                "exhaustion must not store partial mask (len={len})"
            );
        }

        let (refused, _) = with_unlimited_work(|| {
            tables.cannot_unapply(
                TemplateId(0),
                0,
                SlotSummaryId(0),
                false,
                &mut scratch,
                &mut walk,
            )
        });
        assert!(
            refused,
            "subsequent full-budget query must fail (len={len})"
        );
    }
}

fn dedup_grammar() -> Grammar {
    let xml = r#"<HermitCrabInput><Language><Name>C1Dedup</Name>
      <PartsOfSpeech><PartOfSpeech id="posV"><Name>V</Name></PartOfSpeech></PartsOfSpeech>
      <CharacterDefinitionTable id="t1"><Name>Main</Name><SegmentDefinitions>
        <SegmentDefinition id="cA"><Representations><Representation>a</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="cB"><Representations><Representation>b</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="cC"><Representations><Representation>c</Representation></Representations></SegmentDefinition>
      </SegmentDefinitions></CharacterDefinitionTable>
      <NaturalClasses>
        <SegmentNaturalClass id="ncAny"><Name>Any</Name>
          <Segment segment="cA" /><Segment segment="cB" /><Segment segment="cC" />
        </SegmentNaturalClass>
        <SegmentNaturalClass id="ncA"><Name>A</Name><Segment segment="cA" /></SegmentNaturalClass>
      </NaturalClasses>
      <Strata><Stratum characterDefinitionTable="t1" morphologicalRuleOrder="unordered"><Name>S</Name>
        <MorphologicalRuleDefinitions>
          <MorphologicalRule id="mrDup"><Name>dup</Name><MorphemeId>D</MorphemeId>
            <MorphologicalSubrules>
              <MorphologicalSubrule id="s1">
                <MorphologicalInput><PhoneticSequence id="x"><OptionalSegmentSequence min="1" max="-1"><SimpleContext naturalClass="ncAny" /></OptionalSegmentSequence></PhoneticSequence></MorphologicalInput>
                <MorphologicalOutput><CopyFromInput index="x" /><InsertSegments><PhoneticShape>b</PhoneticShape></InsertSegments></MorphologicalOutput>
                <RequiredEnvironment><LeftContext><SimpleContext naturalClass="ncA" /></LeftContext></RequiredEnvironment>
              </MorphologicalSubrule>
              <MorphologicalSubrule id="s2">
                <MorphologicalInput><PhoneticSequence id="x"><OptionalSegmentSequence min="1" max="-1"><SimpleContext naturalClass="ncAny" /></OptionalSegmentSequence></PhoneticSequence></MorphologicalInput>
                <MorphologicalOutput><CopyFromInput index="x" /><InsertSegments><PhoneticShape>b</PhoneticShape></InsertSegments></MorphologicalOutput>
                <RequiredEnvironment><LeftContext><SimpleContext naturalClass="ncAny" /></LeftContext></RequiredEnvironment>
              </MorphologicalSubrule>
            </MorphologicalSubrules>
          </MorphologicalRule>
          <MorphologicalRule id="mrInfix"><Name>infix</Name><MorphemeId>I</MorphemeId>
            <MorphologicalSubrules>
              <MorphologicalSubrule id="i1">
                <MorphologicalInput><PhoneticSequence id="x"><OptionalSegmentSequence min="1" max="-1"><SimpleContext naturalClass="ncAny" /></OptionalSegmentSequence></PhoneticSequence></MorphologicalInput>
                <MorphologicalOutput><CopyFromInput index="x" /><InsertSegments><PhoneticShape>bc</PhoneticShape></InsertSegments></MorphologicalOutput>
              </MorphologicalSubrule>
              <MorphologicalSubrule id="i2">
                <MorphologicalInput>
                  <PhoneticSequence id="x"><SimpleContext naturalClass="ncAny" /></PhoneticSequence>
                  <PhoneticSequence id="y"><OptionalSegmentSequence min="1" max="-1"><SimpleContext naturalClass="ncAny" /></OptionalSegmentSequence></PhoneticSequence>
                </MorphologicalInput>
                <MorphologicalOutput><CopyFromInput index="x" /><InsertSegments><PhoneticShape>c</PhoneticShape></InsertSegments><CopyFromInput index="y" /></MorphologicalOutput>
              </MorphologicalSubrule>
            </MorphologicalSubrules>
          </MorphologicalRule>
        </MorphologicalRuleDefinitions>
        <AffixTemplates>
          <AffixTemplate><Name>T1</Name>
            <Slot morphologicalRules="mrDup"><Name>d</Name></Slot>
            <Slot morphologicalRules="mrInfix" optional="true"><Name>i</Name></Slot>
          </AffixTemplate>
          <AffixTemplate><Name>T2</Name>
            <Slot morphologicalRules="mrDup" optional="true"><Name>d_opt</Name></Slot>
            <Slot morphologicalRules="mrInfix"><Name>i_req</Name></Slot>
          </AffixTemplate>
        </AffixTemplates>
        <LexicalEntries><LexicalEntry id="eV" partOfSpeech="posV"><MorphemeId>V</MorphemeId>
          <Allomorphs><Allomorph id="aV"><PhoneticShape>a</PhoneticShape></Allomorph></Allomorphs>
        </LexicalEntry></LexicalEntries>
      </Stratum></Strata></Language></HermitCrabInput>"#;
    pg_grammar::load(xml).expect("dedup grammar loads")
}

#[test]
fn tables_deduplicate_env_splits_sort_infix_first_and_share_slots_ignoring_optional() {
    let g = dedup_grammar();
    let cache = RuleCache::build(&g);
    let tables = cache.template_tables();

    let t0 = tables.template_slots(TemplateId(0));
    let t1 = tables.template_slots(TemplateId(1));
    assert_eq!(
        t0[0], t1[0],
        "same slot.rules shares SlotSummaryId across req/opt"
    );
    assert_eq!(
        t0[1], t1[1],
        "same slot.rules shares SlotSummaryId across opt/req"
    );
    assert_eq!(tables.slots.len(), 2);

    let dup_slot = &tables.slots[t0[0].0 as usize];
    assert_eq!(
        dup_slot.allomorphs.len(),
        1,
        "identical env-split allomorphs collapse to 1"
    );

    let infix_slot = &tables.slots[t0[1].0 as usize];
    assert_eq!(infix_slot.allomorphs.len(), 2);
    assert_eq!(
        (infix_slot.allomorphs[0].pre, infix_slot.allomorphs[0].post),
        (0, 0),
        "infix (pre == 0 && post == 0) is ordered first"
    );
}
