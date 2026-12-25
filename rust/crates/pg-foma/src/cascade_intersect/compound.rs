//! Block compounding (plan 2.4.6, W11 compounding half).
//!
//! A compounding subrule is **block** when its right-hand side is
//! `lead · block A · mid · block B · trail`, where `lead`, `mid` and `trail` are inserts (possibly
//! empty) and block A, block B are the head's parts and the non-head's parts, each copied whole,
//! once, in order and contiguously (A is the head and B the non-head, or the other way round). One
//! application then adds a non-head to a stem that is otherwise unchanged:
//!
//! - head first: `lead · stem · mid · NH · trail`: plain prefix `lead`, suffix block `mid · NH · trail`;
//! - non-head first: `lead · NH · mid · stem · trail`: prefix block `lead · NH · mid`, plain suffix `trail`.
//!
//! `NH` is an entry HermitCrab can take as the rule's non-head (`lex::non_head_sets`): an entry of the
//! stratum the rule sits in or an earlier one whose syntactic features unify with the rule's `NonHeadRequiredSyntacticFeatureStruct`,
//! two of the three tests of `AnalysisCompoundingRule.Apply`. Each is the rule's, so a subrule never narrows it.
//! What stays wide: the head side (the cascade has no category track), the non-head's own shape (any
//! segmentation of a root), the rule's `NonHeadProdRestrictionsMprFeatures` (narrowing by it would hide the words
//! a deleted exception feature gives back, which the Baseline cannot see) and the subrule's `required_mpr` /
//! `excluded_mpr` (a test of the head). Each side of an edit is screened on its own grammar. A query that follows a
//! syntactic feature a rule's non-head requirement names is refused (`mark.unfollowable.non-head-restriction`), for
//! the same reason. The entry is
//! tagged `nonhead(entry)`, which the read-out never pins. The rule's own tag is on the arc that
//! enters the block. Recursion is repetition inside the zone, bounded only by the word: the
//! `max_stem_count` count of plan S.2 is a bound on stack variants and belongs to the units layer;
//! an uncounted loop over-accepts and never loses a derivation.
//!
//! Anything else (a part not copied, copied twice or out of order, a `Modify`, an `InsertContext`,
//! an empty side) edits the stem and is refused by name.

use pg_grammar::model::{CompoundingSubruleDef, OutputAction, PartRef};

use super::zone::insert_tokens;

/// The shape of one block-compounding subrule, as token strings.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BlockShape {
    pub non_head_first: bool,
    pub lead: Vec<u32>,
    pub mid: Vec<u32>,
    pub trail: Vec<u32>,
}

/// `Ok` for a block subrule; `Err` says what edits the stem.
pub fn classify_subrule(sub: &CompoundingSubruleDef) -> Result<BlockShape, String> {
    let (head_n, nh_n) = (sub.head_lhs.len(), sub.non_head_lhs.len());
    if head_n == 0 || nh_n == 0 {
        return Err("a side of the input has no part, so the output drops a stem".into());
    }
    #[derive(Clone, Copy, PartialEq)]
    enum Side {
        Head,
        NonHead,
    }
    let mut first: Option<Side> = None;
    let (mut lead, mut mid, mut trail) = (Vec::new(), Vec::new(), Vec::new());
    // How many parts of each side were copied so far (parts must come as 0, 1, 2, ...).
    let (mut head_done, mut nh_done) = (0usize, 0usize);
    // 0 = lead, 1 = in the first block, 2 = mid, 3 = in the second block, 4 = trail
    let mut phase = 0;
    for action in &sub.rhs {
        match action {
            OutputAction::InsertSegments { shape, .. } => {
                let t = insert_tokens(shape);
                match phase {
                    0 => lead.extend(t),
                    1 | 2 => {
                        phase = 2;
                        mid.extend(t);
                    }
                    _ => {
                        phase = 4;
                        trail.extend(t);
                    }
                }
            }
            OutputAction::Copy(PartRef::Head(k)) | OutputAction::Copy(PartRef::NonHead(k)) => {
                let side = if matches!(action, OutputAction::Copy(PartRef::Head(_))) {
                    Side::Head
                } else {
                    Side::NonHead
                };
                let (done, n) = match side {
                    Side::Head => (&mut head_done, head_n),
                    Side::NonHead => (&mut nh_done, nh_n),
                };
                match (phase, first) {
                    (0, _) => {
                        first = Some(side);
                        phase = 1;
                    }
                    (1, Some(f)) if f == side => {}
                    (1, Some(f)) if f != side => phase = 3,
                    (2, Some(f)) if f != side => phase = 3,
                    (3, Some(f)) if f != side => {}
                    _ => return Err("a part is copied outside its block".into()),
                }
                if *k as usize != *done || *done >= n {
                    return Err("parts are not copied once and in order".into());
                }
                *done += 1;
            }
            _ => return Err("the output copies a part of the wrong kind or modifies it".into()),
        }
    }
    if head_done != head_n || nh_done != nh_n {
        return Err("a part of the input is not copied".into());
    }
    let non_head_first = first == Some(Side::NonHead);
    Ok(BlockShape {
        non_head_first,
        lead,
        mid,
        trail,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use pg_grammar::model::{CompoundingRuleDef, Grammar, MorphRuleDef};

    /// Classifies a one-subrule grammar whose output is `spec` (`H`, `N`, anything else inserted).
    fn classify_spec(spec: &str, heads: usize, nhs: usize) -> Result<BlockShape, String> {
        let seq = |p: &str, n: usize| -> String {
            (0..n)
                .map(|i| {
                    format!(
                        "<PhoneticSequence id=\"{p}{i}\"><OptionalSegmentSequence min=\"1\" max=\"-1\">\
<SimpleContext naturalClass=\"ncAny\" /></OptionalSegmentSequence></PhoneticSequence>"
                    )
                })
                .collect()
        };
        let (mut h, mut n) = (0, 0);
        let out: String = spec
            .chars()
            .map(|c| match c {
                'H' => {
                    h += 1;
                    format!("<CopyFromInput index=\"h{}\" />", h - 1)
                }
                'N' => {
                    n += 1;
                    format!("<CopyFromInput index=\"n{}\" />", n - 1)
                }
                'D' => "<CopyFromInput index=\"h0\" />".to_string(),
                t => format!("<InsertSegments><PhoneticShape>{t}</PhoneticShape></InsertSegments>"),
            })
            .collect();
        let xml = format!(
            "<?xml version=\"1.0\" encoding=\"utf-8\"?><HermitCrabInput><Language><Name>u</Name>\
<PartsOfSpeech><PartOfSpeech id=\"posV\"><Name>v</Name></PartOfSpeech></PartsOfSpeech>\
<PhonologicalFeatureSystem><SymbolicFeature id=\"f0\"><Name>f0</Name><Symbols><Symbol id=\"f0P\">+</Symbol>\
<Symbol id=\"f0M\">-</Symbol></Symbols></SymbolicFeature></PhonologicalFeatureSystem>\
<CharacterDefinitionTable id=\"t1\"><Name>t1</Name><SegmentDefinitions><SegmentDefinition id=\"c0\">\
<Representations><Representation>a</Representation></Representations>\
<FeatureValue feature=\"f0\" symbolValues=\"f0P\" /></SegmentDefinition><SegmentDefinition id=\"c1\">\
<Representations><Representation>i</Representation></Representations><FeatureValue feature=\"f0\" symbolValues=\"f0M\" />\
</SegmentDefinition></SegmentDefinitions><BoundaryDefinitions><BoundaryDefinition id=\"bnd\"><Representations>\
<Representation>+</Representation></Representations></BoundaryDefinition></BoundaryDefinitions>\
</CharacterDefinitionTable><NaturalClasses><FeatureNaturalClass id=\"ncAny\"><Name>Any</Name></FeatureNaturalClass>\
</NaturalClasses><PhonologicalRuleDefinitions></PhonologicalRuleDefinitions><Strata>\
<Stratum characterDefinitionTable=\"t1\" morphologicalRules=\"cr0\"><Name>S</Name><MorphologicalRuleDefinitions>\
<CompoundingRule id=\"cr0\" blockable=\"false\" headPartsOfSpeech=\"posV\" nonHeadPartsOfSpeech=\"posV\"><Name>cr0</Name>\
<CompoundingSubrules><CompoundingSubrule><HeadMorphologicalInput>{}</HeadMorphologicalInput>\
<NonHeadMorphologicalInput>{}</NonHeadMorphologicalInput><MorphologicalOutput>{out}</MorphologicalOutput>\
</CompoundingSubrule></CompoundingSubrules></CompoundingRule></MorphologicalRuleDefinitions><LexicalEntries>\
<LexicalEntry id=\"e0\" partOfSpeech=\"posV\"><Allomorphs><Allomorph id=\"e0a0\"><PhoneticShape>a</PhoneticShape>\
</Allomorph></Allomorphs><MorphemeId>Re0</MorphemeId></LexicalEntry></LexicalEntries></Stratum></Strata>\
</Language></HermitCrabInput>",
            seq("h", heads),
            seq("n", nhs)
        );
        let g: Grammar = pg_grammar::load(&xml).unwrap_or_else(|e| panic!("{e}\n{xml}"));
        let Some(MorphRuleDef::Compounding(CompoundingRuleDef { subrules, .. })) = g.mrules.first()
        else {
            return Err("the loader dropped the rule".into());
        };
        subrules.first().map_or_else(
            || Err("the loader dropped the subrule".into()),
            classify_subrule,
        )
    }

    fn ok(spec: &str, heads: usize, nhs: usize) -> BlockShape {
        classify_spec(spec, heads, nhs).unwrap_or_else(|e| panic!("{spec}: {e}"))
    }

    #[test]
    fn adjacent_blocks_with_nothing_between_are_block_compounding() {
        let hn = ok("HN", 1, 1);
        assert!(!hn.non_head_first && hn.mid.is_empty());
        let nh = ok("NH", 1, 1);
        assert!(nh.non_head_first && nh.mid.is_empty());
    }

    #[test]
    fn inserts_around_and_between_the_blocks_land_in_lead_mid_and_trail() {
        let s = ok("iHiNa", 1, 1);
        assert_eq!((s.lead.len(), s.mid.len(), s.trail.len()), (1, 1, 1));
        assert!(!s.non_head_first);
        let s = ok("N+H", 1, 1);
        assert!(s.non_head_first && s.mid.len() == 1 && s.lead.is_empty());
        let s = ok("HH+N", 2, 1);
        assert!(!s.non_head_first && s.mid.len() == 1);
        let s = ok("N+HH", 2, 1);
        assert!(s.non_head_first);
    }

    #[test]
    fn a_block_split_by_an_insert_or_a_part_repeated_or_missing_is_stem_editing() {
        assert!(classify_spec("H+HN", 2, 1).is_err());
        assert!(classify_spec("HNH", 2, 1).is_err());
        assert!(classify_spec("HN", 2, 1).is_err());
        assert!(classify_spec("DHN", 1, 1).is_err());
        assert!(classify_spec("N", 1, 1).is_err());
        assert!(classify_spec("HN", 0, 1).is_err());
    }
}
