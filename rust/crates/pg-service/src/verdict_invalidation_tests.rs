//! Tests for incremental `VerdictCache` survival across `lexicon` ops (#1698).

use std::sync::Arc;
use std::thread;

use pg_lexicon::{
    EntryAuthority, EntryId, LexicalDate, LexiconDocument, SignatureId, SuppliedEntry,
    ValidationState,
};
use pg_parse::EngineConfig;
use serde_json::json;

use crate::verdict::Status;
use crate::{CallCtx, CancelToken, Session, WordVerdict};

const STAGE_XML: &str = include_str!("../tests/data/screen-template-stage-grammar.xml");
const TWO_ROOTS_XML: &str = include_str!("../tests/data/screen-guess-roots-grammar.xml");
const COMPOUND_XML: &str = include_str!(
    "../../pg-conformance-fixtures/tests/data/edge-cases/compound-first-member-after-optional-starts/grammar.xml"
);
const TOY_XML: &str = include_str!("../../../tools/fixtures/supplied-lexicon-host-smoke.xml");

const FAMILY_XML: &str = r#"<?xml version="1.0" encoding="utf-8"?>
<HermitCrabInput>
  <Language>
    <Name>FamilyTest</Name>
    <PartsOfSpeech><PartOfSpeech id="n"><Name>n</Name></PartOfSpeech></PartsOfSpeech>
    <CharacterDefinitionTable id="t">
      <Name>Main</Name>
      <SegmentDefinitions>
        <SegmentDefinition id="cA"><Representations><Representation>a</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="cT"><Representations><Representation>t</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="cK"><Representations><Representation>k</Representation></Representations></SegmentDefinition>
      </SegmentDefinitions>
    </CharacterDefinitionTable>
    <Families><Family id="f1"><Name>F1</Name></Family></Families>
    <Strata>
      <Stratum characterDefinitionTable="t">
        <Name>S</Name>
        <LexicalEntries>
          <LexicalEntry id="e1" partOfSpeech="n" family="f1">
            <Allomorphs><Allomorph id="a1"><PhoneticShape>ta</PhoneticShape></Allomorph></Allomorphs>
            <Gloss>ta</Gloss>
          </LexicalEntry>
          <LexicalEntry id="e_plain" partOfSpeech="n">
            <Allomorphs><Allomorph id="a_plain"><PhoneticShape>ka</PhoneticShape></Allomorph></Allomorphs>
            <Gloss>ka</Gloss>
          </LexicalEntry>
        </LexicalEntries>
      </Stratum>
    </Strata>
  </Language>
</HermitCrabInput>"#;

const MORPH_CO_XML: &str = r#"<?xml version="1.0" encoding="utf-8"?>
<HermitCrabInput>
  <Language>
    <Name>MorphCoTest</Name>
    <PartsOfSpeech><PartOfSpeech id="n"><Name>n</Name></PartOfSpeech></PartsOfSpeech>
    <CharacterDefinitionTable id="t">
      <Name>Main</Name>
      <SegmentDefinitions>
        <SegmentDefinition id="cA"><Representations><Representation>a</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="cT"><Representations><Representation>t</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="cK"><Representations><Representation>k</Representation></Representations></SegmentDefinition>
      </SegmentDefinitions>
    </CharacterDefinitionTable>
    <Strata>
      <Stratum characterDefinitionTable="t">
        <Name>S</Name>
        <LexicalEntries>
          <LexicalEntry id="e1" partOfSpeech="n">
            <Allomorphs><Allomorph id="a1"><PhoneticShape>ta</PhoneticShape></Allomorph></Allomorphs>
            <MorphemeId>M1</MorphemeId>
            <Gloss>ta</Gloss>
          </LexicalEntry>
          <LexicalEntry id="e2" partOfSpeech="n">
            <Allomorphs><Allomorph id="a2"><PhoneticShape>ka</PhoneticShape></Allomorph></Allomorphs>
            <MorphemeId>M2</MorphemeId>
            <Gloss>ka</Gloss>
          </LexicalEntry>
          <LexicalEntry id="e_plain" partOfSpeech="n">
            <Allomorphs><Allomorph id="a_plain"><PhoneticShape>ak</PhoneticShape></Allomorph></Allomorphs>
            <MorphemeId>Mp</MorphemeId>
            <Gloss>ak</Gloss>
          </LexicalEntry>
        </LexicalEntries>
      </Stratum>
    </Strata>
    <MorphemeCoOccurrenceRules>
      <MorphemeCoOccurrenceRule primaryMorpheme="e1" otherMorphemes="e2" type="require" adjacency="anywhere" />
    </MorphemeCoOccurrenceRules>
  </Language>
</HermitCrabInput>"#;

const ALLOMORPH_CO_XML: &str = r#"<?xml version="1.0" encoding="utf-8"?>
<HermitCrabInput>
  <Language>
    <Name>AlloCoTest</Name>
    <PartsOfSpeech><PartOfSpeech id="n"><Name>n</Name></PartOfSpeech></PartsOfSpeech>
    <CharacterDefinitionTable id="t">
      <Name>Main</Name>
      <SegmentDefinitions>
        <SegmentDefinition id="cA"><Representations><Representation>a</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="cT"><Representations><Representation>t</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="cK"><Representations><Representation>k</Representation></Representations></SegmentDefinition>
      </SegmentDefinitions>
    </CharacterDefinitionTable>
    <Strata>
      <Stratum characterDefinitionTable="t">
        <Name>S</Name>
        <LexicalEntries>
          <LexicalEntry id="e1" partOfSpeech="n">
            <Allomorphs><Allomorph id="a1"><PhoneticShape>ta</PhoneticShape></Allomorph></Allomorphs>
            <Gloss>ta</Gloss>
          </LexicalEntry>
          <LexicalEntry id="e2" partOfSpeech="n">
            <Allomorphs><Allomorph id="a2"><PhoneticShape>ka</PhoneticShape></Allomorph></Allomorphs>
            <Gloss>ka</Gloss>
          </LexicalEntry>
          <LexicalEntry id="e_plain" partOfSpeech="n">
            <Allomorphs><Allomorph id="a_plain"><PhoneticShape>ak</PhoneticShape></Allomorph></Allomorphs>
            <Gloss>ak</Gloss>
          </LexicalEntry>
        </LexicalEntries>
      </Stratum>
    </Strata>
    <AllomorphCoOccurrenceRules>
      <AllomorphCoOccurrenceRule primaryAllomorph="a1" otherAllomorphs="a2" type="require" adjacency="anywhere" />
    </AllomorphCoOccurrenceRules>
  </Language>
</HermitCrabInput>"#;

const MULTI_TABLE_XML: &str = r#"<?xml version="1.0" encoding="utf-8"?>
<HermitCrabInput>
  <Language>
    <Name>MultiTable</Name>
    <PartsOfSpeech><PartOfSpeech id="n"><Name>n</Name></PartOfSpeech></PartsOfSpeech>
    <CharacterDefinitionTable id="t1">
      <Name>T1</Name>
      <SegmentDefinitions>
        <SegmentDefinition id="cA"><Representations><Representation>a</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="cT"><Representations><Representation>t</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="cK"><Representations><Representation>k</Representation></Representations></SegmentDefinition>
      </SegmentDefinitions>
    </CharacterDefinitionTable>
    <CharacterDefinitionTable id="t2">
      <Name>T2</Name>
      <SegmentDefinitions>
        <SegmentDefinition id="cA2"><Representations><Representation>a</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="cT2"><Representations><Representation>t</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="cK2"><Representations><Representation>k</Representation></Representations></SegmentDefinition>
      </SegmentDefinitions>
    </CharacterDefinitionTable>
    <Strata>
      <Stratum characterDefinitionTable="t1">
        <Name>S1</Name>
        <LexicalEntries>
          <LexicalEntry id="e1" partOfSpeech="n">
            <Allomorphs><Allomorph id="a1"><PhoneticShape>ta</PhoneticShape></Allomorph></Allomorphs>
            <Gloss>ta</Gloss>
          </LexicalEntry>
        </LexicalEntries>
      </Stratum>
      <Stratum characterDefinitionTable="t2">
        <Name>S2</Name>
      </Stratum>
    </Strata>
  </Language>
</HermitCrabInput>"#;

const TWO_CLASS_XML: &str = r#"<?xml version="1.0" encoding="utf-8"?>
<HermitCrabInput>
  <Language>
    <Name>TwoClass</Name>
    <PartsOfSpeech>
      <PartOfSpeech id="n"><Name>n</Name></PartOfSpeech>
      <PartOfSpeech id="v"><Name>v</Name></PartOfSpeech>
    </PartsOfSpeech>
    <CharacterDefinitionTable id="t">
      <Name>Main</Name>
      <SegmentDefinitions>
        <SegmentDefinition id="cA"><Representations><Representation>a</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="cT"><Representations><Representation>t</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="cK"><Representations><Representation>k</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="cS"><Representations><Representation>s</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="cM"><Representations><Representation>m</Representation></Representations></SegmentDefinition>
      </SegmentDefinitions>
    </CharacterDefinitionTable>
    <Strata>
      <Stratum characterDefinitionTable="t">
        <Name>S</Name>
        <LexicalEntries>
          <LexicalEntry id="e1" partOfSpeech="n">
            <Allomorphs><Allomorph id="a1"><PhoneticShape>ta</PhoneticShape></Allomorph></Allomorphs>
            <Gloss>n-ta</Gloss>
          </LexicalEntry>
          <LexicalEntry id="e2" partOfSpeech="v">
            <Allomorphs><Allomorph id="a2"><PhoneticShape>ka</PhoneticShape></Allomorph></Allomorphs>
            <Gloss>v-ka</Gloss>
          </LexicalEntry>
        </LexicalEntries>
      </Stratum>
    </Strata>
  </Language>
</HermitCrabInput>"#;

fn open(xml: &str) -> Session {
    Session::open_hc_xml(xml, EngineConfig::cli().with_guess(Some(false))).unwrap()
}

fn check(session: &Session, word: &str) -> Arc<WordVerdict> {
    session.check_word(
        word,
        &CallCtx {
            cancel: &CancelToken::new(),
            marks: None,
        },
    )
}

fn send_lexicon(session: &Session, doc: &LexiconDocument) -> serde_json::Value {
    let mut doc = doc.clone();
    if doc.gloss_language.is_none() {
        for entry in &mut doc.entries {
            entry.gloss.clear();
        }
    }
    let cancel = CancelToken::new();
    let ctx = CallCtx {
        cancel: &cancel,
        marks: None,
    };
    let req = json!({
        "op": "lexicon",
        "id": "lex",
        "document": doc,
    });
    let resp = crate::handle_line(session, &req.to_string(), &ctx);
    let val = serde_json::to_value(&resp).unwrap();
    assert_eq!(val["type"], "result", "{val}");
    val
}

fn make_entry(id: u128, stem: &str, gloss: &str, sig: &SignatureId) -> SuppliedEntry {
    make_entry_with_date(id, stem, gloss, sig, "2026-01-01 00:00:00.000")
}

fn make_entry_with_date(
    id: u128,
    stem: &str,
    gloss: &str,
    sig: &SignatureId,
    date: &str,
) -> SuppliedEntry {
    let entry_id = EntryId::from_bytes(id.to_be_bytes());
    let d = LexicalDate::parse(date).unwrap();
    SuppliedEntry {
        id: entry_id,
        stem: stem.to_string(),
        gloss: gloss.to_string(),
        signatures: vec![sig.clone()],
        date_created: d.clone(),
        date_modified: d,
        authority: EntryAuthority::Supplied,
        state: ValidationState::Active,
    }
}

fn add_sig_if_missing(doc: &mut LexiconDocument, session: &Session, sig: &SignatureId) {
    if !doc.signatures.iter().any(|s| &s.id == sig) {
        let info = session
            .lexicon()
            .unwrap()
            .catalog()
            .resolved(sig)
            .unwrap()
            .signature
            .clone();
        doc.signatures.push(info);
    }
}

fn empty_doc(session: &Session) -> LexiconDocument {
    let mut doc = session.lexicon().unwrap().export_document();
    doc.entries.clear();
    doc.signatures.clear();
    doc
}

fn cache_len(session: &Session) -> usize {
    session.overlay.verdicts.lock().unwrap().len()
}

fn cache_rev(session: &Session) -> Option<pg_lexicon::Revision> {
    session
        .overlay
        .verdicts
        .lock()
        .unwrap()
        .revision_of(0)
        .cloned()
}

fn verdict_readings_eq(a: &WordVerdict, b: &WordVerdict) -> bool {
    a.status == b.status
        && a.analyses == b.analyses
        && a.structured == b.structured
        && a.invalid_shape == b.invalid_shape
        && a.guessed == b.guessed
}

fn verdict_core_eq(a: &WordVerdict, b: &WordVerdict) -> bool {
    verdict_readings_eq(a, b) && a.revision == b.revision
}

fn sig_matching(session: &Session, predicate: impl Fn(&str) -> bool) -> SignatureId {
    let lex = session.lexicon().unwrap();
    lex.catalog()
        .signatures()
        .iter()
        .find(|s| predicate(&format!("{s:?}")))
        .unwrap()
        .id
        .clone()
}

fn first_sig(session: &Session) -> SignatureId {
    session.lexicon().unwrap().catalog().signatures()[0]
        .id
        .clone()
}

fn stage_words() -> Vec<String> {
    let mut words = Vec::new();
    for stem in ["ta", "sat", "mas", "tata", "kak", "sam", "taka", "asa"] {
        for s0 in ["", "k"] {
            for s1 in ["", "s"] {
                for s2 in ["", "m"] {
                    words.push(format!("{stem}{s0}{s1}{s2}"));
                }
            }
        }
    }
    words.push("zz".into()); // invalid shape
    words
}

// Core survival and all six soundness traps.

#[test]
fn pure_add_and_remove_preserve_unrelated_entries_and_restamp_revision() {
    let session = open(STAGE_XML);
    session.build_screens();
    let sig = first_sig(&session);
    let words = stage_words();
    for w in &words {
        check(&session, w);
    }
    let old_ta = check(&session, "ta");
    let old_zz = check(&session, "zz");
    assert_eq!(old_ta.status, Status::Accepted);
    assert!(old_zz.invalid_shape);

    // Add "sat": words using "ta" or unrelated "mas"/"kak"/"zz" survive; "sat*" words drop.
    let mut doc = empty_doc(&session);
    add_sig_if_missing(&mut doc, &session, &sig);
    doc.entries.push(make_entry(1, "sat", "g-sat", &sig));
    send_lexicon(&session, &doc);

    let new_rev = session.lexicon().unwrap().snapshot().revision().clone();
    assert_eq!(cache_rev(&session).as_ref(), Some(&new_rev));
    // Trap 4: surviving Slot::Full has re-stamped revision and is a distinct Arc from the old holder.
    let new_ta = check(&session, "ta");
    assert_eq!(new_ta.revision, new_rev);
    assert!(!Arc::ptr_eq(&old_ta, &new_ta));
    assert_eq!(old_ta.structured, new_ta.structured);
    assert_eq!(old_ta.revision.number() + 1, new_rev.number());

    // InvalidShape survives Replace.
    assert!(check(&session, "zz").invalid_shape);
    // Newly valid word is now accepted.
    assert_eq!(check(&session, "sat").status, Status::Accepted);
    assert_eq!(check(&session, "satksm").status, Status::Accepted);
    // "kak" was a Slot::NotWord and stays NotWord (misspelled).
    assert_eq!(check(&session, "kak").status, Status::Misspelled);

    // Verify survival rate is high (> 80% on this small vocabulary).
    let before_remove = cache_len(&session);
    let mut doc2 = empty_doc(&session);
    add_sig_if_missing(&mut doc2, &session, &sig);
    doc2.entries.push(make_entry(2, "mas", "g-mas", &sig));
    doc2.entries.push(make_entry(1, "sat", "g-sat", &sig));
    send_lexicon(&session, &doc2);
    let after_add_mas = cache_len(&session);
    let survived_pct = (after_add_mas as f64) * 100.0 / (before_remove as f64);
    assert!(
        survived_pct > 70.0,
        "expected >70% survival on adding unrelated root 'mas', got {survived_pct:.1}% ({after_add_mas}/{before_remove})"
    );

    // Pure remove of "sat" keeps unrelated "ta", "mas", "kak", "zz" without requiring Screen.
    let mut doc3 = empty_doc(&session);
    add_sig_if_missing(&mut doc3, &session, &sig);
    doc3.entries.push(make_entry(2, "mas", "g-mas", &sig));
    send_lexicon(&session, &doc3);
    assert_eq!(check(&session, "sat").status, Status::Misspelled);
    assert_eq!(check(&session, "mas").status, Status::Accepted);
    assert_eq!(check(&session, "ta").status, Status::Accepted);
}

#[test]
fn trap1_non_head_admits_any_checks_all_new_active_roots() {
    let session = open(COMPOUND_XML);
    session.build_screens();
    let lex = session.lexicon().unwrap();
    let mpr_sig = sig_matching(&session, |s| s.contains("mprOk") || s.contains("ok"));
    let plain_sig = lex
        .catalog()
        .signatures()
        .iter()
        .find(|s| s.id != mpr_sig)
        .unwrap()
        .id
        .clone();

    // Seed an existing supplied root WITH mprOk (admitted as compounding non-head).
    let mut doc = empty_doc(&session);
    add_sig_if_missing(&mut doc, &session, &mpr_sig);
    doc.entries.push(make_entry(1, "ba", "old-nh", &mpr_sig));
    send_lexicon(&session, &doc);
    let _ = check(&session, "kanta");
    let _ = check(&session, "bap");
    let _ = check(&session, "pba");
    assert!(cache_len(&session) > 0);

    // Now add a NEW supplied root WITHOUT mprOk (head-only). Checking `added` alone would miss `ba`!
    let mut doc2 = empty_doc(&session);
    add_sig_if_missing(&mut doc2, &session, &mpr_sig);
    add_sig_if_missing(&mut doc2, &session, &plain_sig);
    doc2.entries.push(make_entry(1, "ba", "old-nh", &mpr_sig));
    doc2.entries
        .push(make_entry(2, "pa", "new-head", &plain_sig));
    send_lexicon(&session, &doc2);

    // Must have bailed out to full cache clear so new compounds like "bapa" are never stale.
    assert_eq!(
        cache_len(&session),
        0,
        "expected bail-out on non_head_admits_any(new_active)"
    );
    assert_eq!(check(&session, "bapa").status, Status::Accepted);
}

#[test]
fn trap2_removing_compound_non_head_drops_cached_word_via_morpheme_roots() {
    let session = open(COMPOUND_XML);
    let mpr_sig = sig_matching(&session, |s| s.contains("mprOk") || s.contains("ok"));

    // Add supplied root "ba" with mprOk; "bakan" is compound (non-head supplied "ba" + head official "kan").
    let mut doc = empty_doc(&session);
    add_sig_if_missing(&mut doc, &session, &mpr_sig);
    doc.entries.push(make_entry(10, "ba", "nonhead", &mpr_sig));
    send_lexicon(&session, &doc);

    let bakan = check(&session, "bakan");
    assert_eq!(bakan.status, Status::Accepted);
    let has_nonhead_root = bakan.structured.iter().any(|a| {
        a.morpheme_roots
            .iter()
            .flatten()
            .any(|r| r.entry_id == EntryId::from_bytes(10u128.to_be_bytes()).as_str())
    });
    assert!(
        has_nonhead_root,
        "expected 'ba' in morpheme_roots: {:?}",
        bakan.structured
    );

    // Remove "ba": even if provenance is Grammar (head = official "kan"), `bakan` MUST be dropped!
    let mut doc2 = empty_doc(&session);
    doc2.entries.clear();
    doc2.signatures.clear();
    send_lexicon(&session, &doc2);

    let after = check(&session, "bakan");
    assert_eq!(
        after.status,
        Status::Misspelled,
        "stale compound survived removal!"
    );
}

#[test]
fn trap3_gloss_edit_in_place_bails_out_and_updates_gloss() {
    let session = open(STAGE_XML);
    session.build_screens();
    let sig = first_sig(&session);

    let mut doc = empty_doc(&session);
    doc.gloss_language = Some("en".into());
    add_sig_if_missing(&mut doc, &session, &sig);
    doc.entries.push(make_entry(1, "sat", "old-gloss", &sig));
    send_lexicon(&session, &doc);

    let before = check(&session, "sat");
    assert_eq!(before.status, Status::Accepted);
    assert_eq!(
        before.structured[0].supplied_root.as_ref().unwrap().gloss,
        "old-gloss"
    );
    let _ = check(&session, "ta");

    // Edit gloss only (active_content_hash does NOT change!).
    let mut doc2 = empty_doc(&session);
    doc2.gloss_language = Some("en".into());
    add_sig_if_missing(&mut doc2, &session, &sig);
    doc2.entries.push(make_entry(1, "sat", "new-gloss", &sig));
    send_lexicon(&session, &doc2);

    assert_eq!(cache_len(&session), 0, "gloss edit must bail out");
    let after = check(&session, "sat");
    assert_eq!(after.status, Status::Accepted);
    assert_eq!(
        after.structured[0].supplied_root.as_ref().unwrap().gloss,
        "new-gloss"
    );
}

#[test]
fn trap4_document_stats_works_after_incremental_survival_without_revision_churn() {
    let session = open(STAGE_XML);
    session.build_screens();
    let sig = first_sig(&session);
    let _ = check(&session, "ta");
    let _ = check(&session, "tak");

    let mut doc = empty_doc(&session);
    add_sig_if_missing(&mut doc, &session, &sig);
    doc.entries.push(make_entry(1, "sat", "new", &sig));
    send_lexicon(&session, &doc);

    let runs_before = session.overlay.parse_runs();
    let cancel = CancelToken::new();
    let ctx = CallCtx {
        cancel: &cancel,
        marks: None,
    };
    let stats_req = json!({
        "op": "documentStats",
        "id": "ds",
        "documentId": "doc1",
        "replace": "ta tak sat"
    });
    let resp = crate::handle_line(&session, &stats_req.to_string(), &ctx);
    let val = serde_json::to_value(&resp).unwrap();
    assert_eq!(val["type"], "result", "{val}");
    // Only "sat" had to be parsed; surviving "ta" and "tak" hit the cache with re-stamped revision.
    let runs_after = session.overlay.parse_runs();
    assert!(
        runs_after - runs_before <= 1,
        "expected <= 1 parse run (only 'sat'), got {} -> {}",
        runs_before,
        runs_after
    );
    // All surviving cached entries carry the new revision.
    let new_rev = session.lexicon().unwrap().snapshot().revision().clone();
    assert_eq!(check(&session, "ta").revision, new_rev);
    assert_eq!(check(&session, "tak").revision, new_rev);
}

#[test]
fn trap5_pure_add_on_idle_screen_does_not_build_screen() {
    let session = open(STAGE_XML);
    assert!(session.screen_builds().built().is_none());
    let _ = check(&session, "ta");
    assert_eq!(cache_len(&session), 1);

    let sig = first_sig(&session);
    let mut doc = empty_doc(&session);
    add_sig_if_missing(&mut doc, &session, &sig);
    doc.entries.push(make_entry(1, "sat", "g", &sig));
    send_lexicon(&session, &doc);

    assert!(
        session.screen_builds().built().is_none(),
        "lexicon add must NOT synchronously build the screen on Phase::Idle"
    );
    assert_eq!(
        cache_len(&session),
        0,
        "unbuilt screen must bail out to full clear"
    );
}

#[test]
fn trap6_stopped_entries_dropped_and_fresh_signature_mapping_survives() {
    let session = open(TWO_CLASS_XML);
    session.build_screens();
    let lex = session.lexicon().unwrap();
    let sig_a = lex.catalog().signatures()[0].id.clone();
    let sig_b = lex.catalog().signatures()[1].id.clone();

    let _ = check(&session, "ta");
    let _ = check(&session, "ka");
    // Insert a synthetic stopped entry into cache at rev 0.
    let rev0 = lex.snapshot().revision().clone();
    let mut stopped = (*check(&session, "ta")).clone();
    stopped.status = Status::Incomplete;
    stopped.capped = true;
    stopped.revision = rev0;
    session
        .overlay
        .verdicts
        .lock()
        .unwrap()
        .insert_for(0, "stopped_word", Arc::new(stopped));
    assert_eq!(cache_len(&session), 3);

    // Add entry using sig_a (adds a fresh SignatureId to mappings).
    let mut doc = empty_doc(&session);
    add_sig_if_missing(&mut doc, &session, &sig_a);
    doc.entries.push(make_entry(1, "sat", "g1", &sig_a));
    send_lexicon(&session, &doc);
    let rev1 = session.lexicon().unwrap().snapshot().revision().clone();
    assert_eq!(cache_rev(&session).as_ref(), Some(&rev1));
    assert!(
        session
            .overlay
            .verdicts
            .lock()
            .unwrap()
            .get_for(0, &rev1, "stopped_word")
            .is_none(),
        "stopped entry must be dropped on active diff"
    );
    assert!(
        session
            .overlay
            .verdicts
            .lock()
            .unwrap()
            .get_for(0, &rev1, "ta")
            .is_some(),
        "fresh SignatureId in mappings must not bail out"
    );

    // Add entry using sig_b (second fresh SignatureId).
    let mut doc2 = empty_doc(&session);
    add_sig_if_missing(&mut doc2, &session, &sig_a);
    add_sig_if_missing(&mut doc2, &session, &sig_b);
    doc2.entries.push(make_entry(1, "sat", "g1", &sig_a));
    doc2.entries.push(make_entry(2, "sam", "g2", &sig_b));
    send_lexicon(&session, &doc2);
    let rev2 = session.lexicon().unwrap().snapshot().revision().clone();
    assert!(
        session
            .overlay
            .verdicts
            .lock()
            .unwrap()
            .get_for(0, &rev2, "ta")
            .is_some(),
        "second fresh SignatureId must not bail out"
    );
}

#[test]
fn pure_remove_works_without_built_screen() {
    let session = open(STAGE_XML);
    let sig = first_sig(&session);
    let mut doc = empty_doc(&session);
    add_sig_if_missing(&mut doc, &session, &sig);
    doc.entries.push(make_entry(1, "sat", "g", &sig));
    send_lexicon(&session, &doc);
    assert!(session.screen_builds().built().is_none());

    let _ = check(&session, "ta");
    let _ = check(&session, "sat");
    assert_eq!(cache_len(&session), 2);

    let mut doc2 = empty_doc(&session);
    doc2.entries.clear();
    doc2.signatures.clear();
    send_lexicon(&session, &doc2);

    assert!(session.screen_builds().built().is_none());
    let rev = session.lexicon().unwrap().snapshot().revision().clone();
    assert_eq!(cache_rev(&session).as_ref(), Some(&rev));
    assert!(session
        .overlay
        .verdicts
        .lock()
        .unwrap()
        .get_for(0, &rev, "ta")
        .is_some());
    assert!(session
        .overlay
        .verdicts
        .lock()
        .unwrap()
        .get_for(0, &rev, "sat")
        .is_none());
}

#[test]
fn inactive_and_date_only_changes_keep_all_entries_without_screen() {
    let session = open(STAGE_XML);
    let sig = first_sig(&session);
    let mut doc = empty_doc(&session);
    add_sig_if_missing(&mut doc, &session, &sig);
    doc.entries.push(make_entry_with_date(
        1,
        "sat",
        "g",
        &sig,
        "2026-01-01 00:00:00.000",
    ));
    send_lexicon(&session, &doc);
    let _ = check(&session, "ta");
    let _ = check(&session, "sat");
    let _ = check(&session, "zz");
    assert_eq!(cache_len(&session), 3);

    // Date-only change + adding an inactive entry (invalid shape "zz").
    let mut doc2 = empty_doc(&session);
    add_sig_if_missing(&mut doc2, &session, &sig);
    doc2.entries.push(make_entry_with_date(
        1,
        "sat",
        "g",
        &sig,
        "2026-02-02 00:00:00.000",
    ));
    doc2.entries.push(make_entry(2, "zz", "bad", &sig));
    send_lexicon(&session, &doc2);

    assert!(session.screen_builds().built().is_none());
    assert_eq!(cache_len(&session), 3);
    let rev = session.lexicon().unwrap().snapshot().revision().clone();
    assert_eq!(cache_rev(&session).as_ref(), Some(&rev));
}

#[test]
fn bail_outs_fire_for_families_co_occurrence_gloss_language_override_and_multi_table() {
    // 1. Families
    let s = open(FAMILY_XML);
    s.build_screens();
    let _ = check(&s, "ta");
    let sig = first_sig(&s);
    let mut d = empty_doc(&s);
    add_sig_if_missing(&mut d, &s, &sig);
    d.entries.push(make_entry(1, "ka", "g", &sig));
    send_lexicon(&s, &d);
    assert_eq!(cache_len(&s), 0, "families must bail out");

    // 2. Morpheme co-occurrence
    let s = open(MORPH_CO_XML);
    s.build_screens();
    let _ = check(&s, "ta");
    let sig = first_sig(&s);
    let mut d = empty_doc(&s);
    add_sig_if_missing(&mut d, &s, &sig);
    d.entries.push(make_entry(1, "ata", "g", &sig));
    send_lexicon(&s, &d);
    assert_eq!(cache_len(&s), 0, "morpheme co_occurrence must bail out");

    // 3. Allomorph co-occurrence
    let s = open(ALLOMORPH_CO_XML);
    s.build_screens();
    let _ = check(&s, "ta");
    let sig = first_sig(&s);
    let mut d = empty_doc(&s);
    add_sig_if_missing(&mut d, &s, &sig);
    d.entries.push(make_entry(1, "ata", "g", &sig));
    send_lexicon(&s, &d);
    assert_eq!(cache_len(&s), 0, "allomorph co_occurrence must bail out");

    // 4. Multiple char tables
    let s = open(MULTI_TABLE_XML);
    s.build_screens();
    let _ = check(&s, "ta");
    let sig = first_sig(&s);
    let mut d = empty_doc(&s);
    add_sig_if_missing(&mut d, &s, &sig);
    d.entries.push(make_entry(1, "ka", "g", &sig));
    send_lexicon(&s, &d);
    assert_eq!(cache_len(&s), 0, "multi char_tables must bail out");

    // 5. gloss_language change
    let s = open(STAGE_XML);
    s.build_screens();
    let _ = check(&s, "ta");
    let mut d = empty_doc(&s);
    d.gloss_language = Some("en".into());
    send_lexicon(&s, &d);
    assert_eq!(cache_len(&s), 0, "gloss_language change must bail out");

    // 6. Override add/remove
    let official_id = "00000000-0000-0000-0000-000000000000";
    let ov_xml = TOY_XML.replace("id=\"eHouse\"", &format!("id=\"{official_id}\""));
    let s = open(&ov_xml);
    s.build_screens();
    let _ = check(&s, "milu");
    let sig = first_sig(&s);
    let mut d = empty_doc(&s);
    add_sig_if_missing(&mut d, &s, &sig);
    let mut ov = make_entry(0, "milu", "override", &sig);
    ov.id = EntryId::from_bytes([0; 16]);
    ov.authority = EntryAuthority::SuppliedOverride {
        official_entry_id: official_id.into(),
        note: None,
    };
    d.entries.push(ov);
    send_lexicon(&s, &d);
    assert_eq!(cache_len(&s), 0, "override add must bail out");
}

#[test]
fn differential_random_sequence_matches_full_clear_on_stage_and_two_roots() {
    for (name, xml, stems) in [
        (
            "stage",
            STAGE_XML,
            &["sat", "mas", "tata", "asa", "taka", "sam"][..],
        ),
        ("two_roots", TWO_ROOTS_XML, &["tak", "ata", "kak"][..]),
    ] {
        let inc = open(xml);
        inc.build_screens();
        let fresh = open(xml);
        fresh.build_screens();
        let sig = first_sig(&inc);
        let words: Vec<String> = if name == "stage" {
            stage_words()
        } else {
            vec!["kat", "tak", "ata", "kak", "tat", "ZZ"]
                .into_iter()
                .map(String::from)
                .collect()
        };

        // Seed gloss_language once so subsequent in-place gloss edits keep the same gloss_language.
        let mut init_doc = empty_doc(&inc);
        init_doc.gloss_language = Some("en".into());
        send_lexicon(&inc, &init_doc);
        send_lexicon(&fresh, &init_doc);

        // Warm both caches.
        for w in &words {
            assert!(verdict_core_eq(&check(&inc, w), &check(&fresh, w)));
        }

        let mut active: Vec<(u128, String, String)> = Vec::new();
        let mut next_id = 100u128;
        let mut rng = 0x9e37_79b9_7f4a_7c15u64;
        let mut next_rand = || {
            rng ^= rng << 13;
            rng ^= rng >> 7;
            rng ^= rng << 17;
            rng
        };

        let mut pure_ops = 0usize;
        let mut survived_total = 0usize;
        let mut before_total = 0usize;

        for step in 0..60 {
            let op = next_rand() % 5;
            let mut is_pure = false;
            match op {
                // Add
                0 | 1 => {
                    let stem = stems[(next_rand() as usize) % stems.len()].to_string();
                    active.push((next_id, stem, format!("g{step}")));
                    next_id += 1;
                    is_pure = true;
                }
                // Remove
                2 if !active.is_empty() => {
                    let idx = (next_rand() as usize) % active.len();
                    active.remove(idx);
                    is_pure = true;
                }
                // In-place gloss edit
                3 if !active.is_empty() => {
                    let idx = (next_rand() as usize) % active.len();
                    active[idx].2 = format!("edited-{step}");
                }
                // Mixed +1/-1
                _ if !active.is_empty() => {
                    let idx = (next_rand() as usize) % active.len();
                    active.remove(idx);
                    let stem = stems[(next_rand() as usize) % stems.len()].to_string();
                    active.push((next_id, stem, format!("m{step}")));
                    next_id += 1;
                    is_pure = true;
                }
                _ => {
                    let stem = stems[(next_rand() as usize) % stems.len()].to_string();
                    active.push((next_id, stem, format!("g{step}")));
                    next_id += 1;
                    is_pure = true;
                }
            }

            let mut doc = empty_doc(&inc);
            doc.entries.clear();
            doc.signatures.clear();
            if !active.is_empty() {
                add_sig_if_missing(&mut doc, &inc, &sig);
            }
            for (id, stem, gloss) in &active {
                doc.entries.push(make_entry(*id, stem, gloss, &sig));
            }
            // Add an inactive entry every 4th step to exercise no-op diffs.
            if step % 4 == 0 {
                add_sig_if_missing(&mut doc, &inc, &sig);
                doc.entries.push(make_entry(9999, "zz", "inactive", &sig));
            }

            let before = cache_len(&inc);
            send_lexicon(&inc, &doc);
            let after = cache_len(&inc);
            if is_pure && before > 0 {
                pure_ops += 1;
                before_total += before;
                survived_total += after;
            }

            // Full clear reference session.
            send_lexicon(&fresh, &doc);
            fresh.overlay.verdicts.lock().unwrap().clear_slot(0);

            for w in &words {
                let got = check(&inc, w);
                let expected = check(&fresh, w);
                assert!(
                    verdict_core_eq(&got, &expected),
                    "fixture={name} step={step} word={w:?}\n  got:      {got:?}\n  expected: {expected:?}"
                );
            }
        }

        assert!(pure_ops > 10);
        let rate = (survived_total as f64) * 100.0 / (before_total as f64);
        assert!(
            rate > 25.0,
            "fixture={name}: expected non-trivial survival rate across random ops, got {rate:.1}%"
        );
    }
}

#[test]
fn case_policy_written_and_lower_keys_screened_independently() {
    let session = open(TWO_ROOTS_XML);
    session.build_screens();
    let sig = first_sig(&session);
    // Warm both exact casing keys.
    let _ = check(&session, "kat");
    let _ = check(&session, "Kat");
    let _ = check(&session, "tak");
    assert_eq!(cache_len(&session), 3);

    let mut doc = empty_doc(&session);
    add_sig_if_missing(&mut doc, &session, &sig);
    doc.entries.push(make_entry(1, "tak", "g", &sig));
    send_lexicon(&session, &doc);

    let rev = session.lexicon().unwrap().snapshot().revision().clone();
    let mut cache = session.overlay.verdicts.lock().unwrap();
    assert!(
        cache.get_for(0, &rev, "kat").is_some(),
        "unrelated 'kat' survives"
    );
    assert!(
        cache.get_for(0, &rev, "Kat").is_some(),
        "unrelated 'Kat' survives"
    );
    assert!(cache.get_for(0, &rev, "tak").is_none(), "added 'tak' drops");
}

#[test]
fn concurrent_check_and_lexicon_apply_never_deadlock_or_corrupt_revisions() {
    let session = Arc::new(open(STAGE_XML));
    session.build_screens();
    let sig = first_sig(&session);
    let words = Arc::new(stage_words());

    let mut handles = Vec::new();
    for t in 0..4 {
        let s = Arc::clone(&session);
        let w = Arc::clone(&words);
        handles.push(thread::spawn(move || {
            for i in 0..80 {
                let word = &w[(i + t * 7) % w.len()];
                let v = check(&s, word);
                if word == "ta" {
                    assert_eq!(v.status, Status::Accepted);
                }
            }
        }));
    }

    let s_writer = Arc::clone(&session);
    handles.push(thread::spawn(move || {
        for i in 0..25 {
            let mut doc = empty_doc(&s_writer);
            doc.entries.clear();
            doc.signatures.clear();
            if i % 2 == 0 {
                add_sig_if_missing(&mut doc, &s_writer, &sig);
                doc.entries.push(make_entry(1, "sat", "g", &sig));
            }
            if i % 3 == 0 {
                add_sig_if_missing(&mut doc, &s_writer, &sig);
                doc.entries.push(make_entry(2, "mas", "g", &sig));
            }
            send_lexicon(&s_writer, &doc);
        }
    }));

    for h in handles {
        h.join().unwrap();
    }

    let final_rev = session.lexicon().unwrap().snapshot().revision().clone();
    assert_eq!(check(&session, "ta").revision, final_rev);
    let final_doc = session.lexicon().unwrap().export_document();
    let fresh = open(STAGE_XML);
    fresh.build_screens();
    send_lexicon(&fresh, &final_doc);
    for w in words.iter() {
        let got = check(&session, w);
        let expected = check(&fresh, w);
        assert_eq!(got.revision, final_rev);
        assert!(
            verdict_readings_eq(&got, &expected),
            "word={w:?}\n  got:      {got:?}\n  expected: {expected:?}"
        );
    }
}

#[test]
fn direct_lexicon_add_bypasses_hook_and_still_clears_via_revision_mismatch() {
    let session = open(STAGE_XML);
    session.build_screens();
    let old_ta = check(&session, "ta");
    let sig = first_sig(&session);
    session
        .lexicon()
        .unwrap()
        .add(pg_lexicon::AddRequest {
            stem: "sat".into(),
            gloss: String::new(),
            signatures: vec![sig],
            expected_revision: None,
        })
        .unwrap();
    // Cache still holds old_rev until next read/insert clears it.
    assert_eq!(cache_rev(&session).as_ref(), Some(&old_ta.revision));
    let new_ta = check(&session, "ta");
    assert_ne!(old_ta.revision, new_ta.revision);
    assert_eq!(cache_rev(&session).as_ref(), Some(&new_ta.revision));
    assert_eq!(check(&session, "sat").status, Status::Accepted);
}

#[test]
fn measure_survival_rate_on_multi_root_stage_grammar() {
    let stems = [
        "sat", "mas", "tata", "asa", "taka", "sam", "tas", "kam", "mat", "sata",
    ];
    let session = open(STAGE_XML);
    session.build_screens();
    let sig = first_sig(&session);

    // Pre-warm with words from 20 stems + inflections (20 * 8 = 160+ words).
    let mut all_words = Vec::new();
    for s in [
        "ta", "at", "sa", "ma", "ka", "ak", "as", "am", "taa", "asa", "ama", "aka", "tat", "sas",
        "mam", "kak", "tam", "sam", "mat", "kat",
    ] {
        for s0 in ["", "k"] {
            for s1 in ["", "s"] {
                for s2 in ["", "m"] {
                    all_words.push(format!("{s}{s0}{s1}{s2}"));
                }
            }
        }
    }
    for s in stems {
        for s0 in ["", "k"] {
            for s1 in ["", "s"] {
                for s2 in ["", "m"] {
                    all_words.push(format!("{s}{s0}{s1}{s2}"));
                }
            }
        }
    }
    all_words.sort();
    all_words.dedup();
    for w in &all_words {
        let _ = check(&session, w);
    }
    let total = cache_len(&session);
    assert_eq!(total, all_words.len());

    // Single root add ("tata"): only words matching tata[k][s][m] (8 words) should drop.
    let mut doc = empty_doc(&session);
    add_sig_if_missing(&mut doc, &session, &sig);
    doc.entries.push(make_entry(1, "tata", "g", &sig));
    send_lexicon(&session, &doc);
    let after_add = cache_len(&session);
    let add_survival = (after_add as f64) * 100.0 / (total as f64);
    assert!(
        add_survival > 90.0,
        "expected >90% survival on single root add ({after_add}/{total} = {add_survival:.2}%)"
    );

    // Pure removal of an unused root ("mas"): 100% survival of remaining entries.
    let mut doc2 = empty_doc(&session);
    add_sig_if_missing(&mut doc2, &session, &sig);
    doc2.entries.push(make_entry(1, "tata", "g", &sig));
    doc2.entries.push(make_entry(2, "mas", "g", &sig));
    send_lexicon(&session, &doc2);
    let before_remove = cache_len(&session);
    let mut doc3 = empty_doc(&session);
    add_sig_if_missing(&mut doc3, &session, &sig);
    doc3.entries.push(make_entry(1, "tata", "g", &sig));
    send_lexicon(&session, &doc3);
    let after_remove = cache_len(&session);
    assert_eq!(
        before_remove, after_remove,
        "removing unreferenced root keeps 100%"
    );
    eprintln!(
        "multi-root stage survival: add tata {after_add}/{total} ({add_survival:.2}%), remove unreferenced mas {after_remove}/{before_remove} (100.00%)"
    );
}
