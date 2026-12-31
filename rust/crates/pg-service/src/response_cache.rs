//! Session-scoped caches for `templates` and finished `parse { traceDetails: true }` replies storing pre-serialized `Arc<RawValue>` JSON bytes with exact byte accounting.

use std::mem::size_of;
use std::sync::Arc;

use pg_lexicon::Revision;
use pg_parse::{StopReasons, WordAnalysis};
use serde_json::value::RawValue;

use crate::ops::parse::{
    Document, ParseParts, ParseStatus, ParseTiming, RefusedListedStemGuessWire,
};
use crate::resource_profile::ResourceProfile;
#[cfg(test)]
use crate::second_chance_cache::CacheStats;
use crate::second_chance_cache::{CacheLimits, SecondChanceCache};
use crate::UnsegmentableAt;

/// Most `templates` answers retained per workspace.
pub const TEMPLATES_MAX_ENTRIES: usize = 32;
/// Most estimated bytes retained by cached `templates` answers per workspace.
pub const TEMPLATES_MAX_BYTES: usize = 16 * 1024 * 1024;

/// Most finished `parse { traceDetails: true }` replies retained per workspace.
pub const TRACE_DETAILS_MAX_ENTRIES: usize = 256;
/// Most estimated bytes retained by cached `parse { traceDetails: true }` replies per workspace.
pub const TRACE_DETAILS_MAX_BYTES: usize = 8 * 1024 * 1024;

const ENTRY_OVERHEAD: usize = 128;

/// Every input that can change a `templates` answer within a session.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(crate) struct TemplatesKey {
    pub(crate) slot_idx: usize,
    pub(crate) slot_revision: Revision,
    pub(crate) pos: Option<String>,
    pub(crate) include_derivation: bool,
}

/// Bounded workspace cache of pre-serialized `templates` JSON keyed by `(slot_idx, slot_revision, pos, include_derivation)`.
pub(crate) struct TemplatesCache {
    cache: SecondChanceCache<TemplatesKey, Arc<RawValue>>,
}

impl Default for TemplatesCache {
    fn default() -> Self {
        Self::with_limits(ResourceProfile::Balanced.templates_cache_limits())
    }
}

impl TemplatesCache {
    pub(crate) fn with_limits(limits: CacheLimits) -> Self {
        Self {
            cache: SecondChanceCache::new(limits),
        }
    }

    pub(crate) fn set_limits(&mut self, limits: CacheLimits) {
        self.cache.set_limits(limits);
    }

    #[cfg(test)]
    pub(crate) fn limits(&self) -> CacheLimits {
        self.cache.limits()
    }

    pub(crate) fn get(&mut self, key: &TemplatesKey) -> Option<Arc<RawValue>> {
        self.cache.get(key).map(Arc::clone)
    }

    /// Stores `raw`, dropping any cached entries for the same grammar slot from an older revision.
    pub(crate) fn insert(&mut self, key: TemplatesKey, raw: Arc<RawValue>) -> bool {
        let slot = key.slot_idx;
        let rev = key.slot_revision.number();
        self.cache.retain(|existing, _| {
            existing.slot_idx != slot || existing.slot_revision.number() >= rev
        });
        let bytes = weigh_templates(&key, &raw);
        self.cache.insert(key, raw, bytes)
    }

    #[cfg(test)]
    pub(crate) fn stats(&self) -> CacheStats {
        self.cache.stats()
    }

    #[cfg(test)]
    pub(crate) fn len(&self) -> usize {
        self.cache.len()
    }

    #[cfg(test)]
    pub(crate) fn bytes(&self) -> usize {
        self.cache.bytes()
    }
}

fn opt_str_bytes(s: &Option<String>) -> usize {
    s.as_ref().map_or(0, String::len)
}

fn weigh_templates(key: &TemplatesKey, raw: &RawValue) -> usize {
    ENTRY_OVERHEAD + opt_str_bytes(&key.pos) + raw.get().len()
}

/// Every input that can change a single-form `parse { traceDetails: true }` reply within a session.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(crate) struct TraceDetailsKey {
    pub(crate) slot_idx: usize,
    pub(crate) slot_revision: Revision,
    pub(crate) word: String,
    pub(crate) morph_occurrences: bool,
    pub(crate) rule_costs: Option<usize>,
}

/// Cached payload for a finished single-form `parse { traceDetails: true }` reply.
#[derive(Debug, Clone)]
pub(crate) struct CachedTraceDetails {
    pub(crate) status: ParseStatus,
    pub(crate) work_steps: usize,
    pub(crate) guessed: bool,
    pub(crate) refused_listed_stem_guesses: Vec<RefusedListedStemGuessWire>,
    pub(crate) document: Arc<RawValue>,
    pub(crate) structured: Vec<WordAnalysis>,
    pub(crate) stops: StopReasons,
    pub(crate) unsegmentable_at: Option<UnsegmentableAt>,
}

impl CachedTraceDetails {
    pub(crate) fn is_cacheable(&self) -> bool {
        !self.stops.capped
            && !self.stops.capture_capped
            && !self.stops.word_mem_capped
            && !self.stops.timed_out
            && matches!(self.status, ParseStatus::Ok | ParseStatus::Skipped)
    }

    pub(crate) fn to_parts(&self, timing: Option<ParseTiming>) -> ParseParts {
        ParseParts {
            status: self.status,
            work_steps: self.work_steps,
            guessed: self.guessed,
            refused_listed_stem_guesses: self.refused_listed_stem_guesses.clone(),
            head: String::new(),
            document: Document::DetailsRaw(Arc::clone(&self.document)),
            rule_costs: None,
            readings: None,
            translation: None,
            structured: self.structured.clone(),
            stops: self.stops,
            unsegmentable_at: self.unsegmentable_at,
            form: None,
            timing,
        }
    }
}

/// Bounded workspace cache of finished `parse { traceDetails: true }` replies.
pub(crate) struct TraceDetailsCache {
    cache: SecondChanceCache<TraceDetailsKey, Arc<CachedTraceDetails>>,
}

impl Default for TraceDetailsCache {
    fn default() -> Self {
        Self::with_limits(ResourceProfile::Balanced.trace_details_cache_limits())
    }
}

impl TraceDetailsCache {
    pub(crate) fn with_limits(limits: CacheLimits) -> Self {
        Self {
            cache: SecondChanceCache::new(limits),
        }
    }

    pub(crate) fn set_limits(&mut self, limits: CacheLimits) {
        self.cache.set_limits(limits);
    }

    #[cfg(test)]
    pub(crate) fn limits(&self) -> CacheLimits {
        self.cache.limits()
    }

    pub(crate) fn get(&mut self, key: &TraceDetailsKey) -> Option<Arc<CachedTraceDetails>> {
        self.cache.get(key).map(Arc::clone)
    }

    /// Stores a finished reply, dropping older revisions for the same grammar slot; ignores stopped or cancelled replies.
    pub(crate) fn insert(&mut self, key: TraceDetailsKey, entry: Arc<CachedTraceDetails>) -> bool {
        if !entry.is_cacheable() {
            return false;
        }
        let slot = key.slot_idx;
        let rev = key.slot_revision.number();
        self.cache.retain(|existing, _| {
            existing.slot_idx != slot || existing.slot_revision.number() >= rev
        });
        let bytes = weigh_trace_details(&key, &entry);
        self.cache.insert(key, entry, bytes)
    }

    #[cfg(test)]
    pub(crate) fn stats(&self) -> CacheStats {
        self.cache.stats()
    }

    #[cfg(test)]
    pub(crate) fn len(&self) -> usize {
        self.cache.len()
    }

    #[cfg(test)]
    pub(crate) fn bytes(&self) -> usize {
        self.cache.bytes()
    }
}

fn refused_guess_bytes(refused: &[RefusedListedStemGuessWire], capacity: usize) -> usize {
    capacity * size_of::<RefusedListedStemGuessWire>()
        + refused
            .iter()
            .map(|r| {
                r.guess.len()
                    + match &r.matched {
                        crate::ops::parse::MatchedListedStemWire::Grammar {
                            entry_id,
                            allomorph_id,
                        } => entry_id.len() + allomorph_id.len(),
                        crate::ops::parse::MatchedListedStemWire::Supplied {
                            entry_id,
                            realization_id,
                        } => entry_id.len() + realization_id.len(),
                    }
            })
            .sum::<usize>()
}

fn weigh_trace_details(key: &TraceDetailsKey, value: &CachedTraceDetails) -> usize {
    let structured: usize = value
        .structured
        .iter()
        .map(crate::verdict_cache::analysis_bytes)
        .sum();
    ENTRY_OVERHEAD
        + key.word.len()
        + value.document.get().len()
        + value.structured.capacity() * size_of::<WordAnalysis>()
        + structured
        + refused_guess_bytes(
            &value.refused_listed_stem_guesses,
            value.refused_listed_stem_guesses.capacity(),
        )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{CallCtx, CancelToken, Request, Session};
    use pg_lexicon::AddRequest;
    use pg_parse::EngineConfig;
    use serde_json::{json, Value};

    const TOY_XML: &str = include_str!("../../../tools/fixtures/supplied-lexicon-host-smoke.xml");

    const COMBINING_XML: &str = r#"<?xml version="1.0" encoding="utf-8"?>
<HermitCrabInput>
  <Language>
    <Name>ResponseCacheNfdProbe</Name>
    <PartsOfSpeech><PartOfSpeech id="posN"><Name>n</Name></PartOfSpeech></PartsOfSpeech>
    <CharacterDefinitionTable id="t1">
      <Name>Main</Name>
      <SegmentDefinitions>
        <SegmentDefinition id="cEacute"><Representations><Representation>e&#x0301;</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="cA"><Representations><Representation>a</Representation></Representations></SegmentDefinition>
      </SegmentDefinitions>
    </CharacterDefinitionTable>
    <Strata>
      <Stratum characterDefinitionTable="t1">
        <Name>S</Name>
        <LexicalEntries>
          <LexicalEntry id="eOne" partOfSpeech="posN">
            <Allomorphs><Allomorph id="aOne"><PhoneticShape>e&#x0301;a</PhoneticShape></Allomorph></Allomorphs>
            <Gloss>one</Gloss>
          </LexicalEntry>
        </LexicalEntries>
      </Stratum>
    </Strata>
  </Language>
</HermitCrabInput>
"#;

    const CASE_XML: &str = r#"<?xml version="1.0" encoding="utf-8"?>
<HermitCrabInput>
  <Language>
    <Name>ResponseCacheCaseProbe</Name>
    <PartsOfSpeech><PartOfSpeech id="posN"><Name>n</Name></PartOfSpeech></PartsOfSpeech>
    <CharacterDefinitionTable id="t1">
      <Name>Main</Name>
      <SegmentDefinitions>
        <SegmentDefinition id="cA"><Representations><Representation>a</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="cB"><Representations><Representation>b</Representation></Representations></SegmentDefinition>
      </SegmentDefinitions>
    </CharacterDefinitionTable>
    <Strata>
      <Stratum characterDefinitionTable="t1">
        <Name>S</Name>
        <LexicalEntries>
          <LexicalEntry id="eAb" partOfSpeech="posN">
            <Allomorphs><Allomorph id="aAb"><PhoneticShape>ab</PhoneticShape></Allomorph></Allomorphs>
            <Gloss>ab</Gloss>
          </LexicalEntry>
        </LexicalEntries>
      </Stratum>
    </Strata>
  </Language>
</HermitCrabInput>
"#;

    fn call(session: &Session, body: Value) -> (String, Value) {
        let req = Request::from_value(body).expect("valid request");
        let cancel = CancelToken::new();
        let resp = crate::handle(
            session,
            req,
            &CallCtx {
                cancel: &cancel,
                marks: None,
            },
        );
        let text = serde_json::to_string(&resp).expect("serialize response");
        let mut streamed = Vec::new();
        resp.write_json(&mut streamed).expect("write_json response");
        assert_eq!(
            String::from_utf8(streamed).expect("utf8"),
            text,
            "write_json must match serde_json::to_string byte-for-byte"
        );
        let value = serde_json::from_str(&text).expect("parse response JSON");
        let via_to_value = serde_json::to_value(&resp).expect("to_value response");
        assert_eq!(via_to_value, value, "to_value must match parsed JSON");
        (text, value)
    }

    fn templates_stats(session: &Session) -> CacheStats {
        session
            .overlay
            .templates
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .stats()
    }

    fn trace_stats(session: &Session) -> CacheStats {
        session
            .overlay
            .trace_details
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .stats()
    }

    fn add_supplied_root(session: &Session, stem: &str) {
        let lex = session.lexicon().expect("lexicon overlay available");
        let sig = lex.catalog().signatures()[0].id.clone();
        lex.add(AddRequest {
            stem: stem.into(),
            gloss: String::new(),
            signatures: vec![sig],
            expected_revision: None,
        })
        .expect("add supplied root");
    }

    #[test]
    fn templates_cache_hits_separates_include_derivation_and_invalidates_on_overlay_edit() {
        let session = Session::open_hc_xml(TOY_XML, EngineConfig::cli()).expect("open");

        let (t1, v1) = call(&session, json!({"id": "t1", "op": "templates"}));
        assert_eq!(templates_stats(&session).misses, 1);
        assert_eq!(templates_stats(&session).insertions, 1);
        assert_eq!(templates_stats(&session).hits, 0);

        let (t2, v2) = call(&session, json!({"id": "t1", "op": "templates"}));
        assert_eq!(
            t1, t2,
            "templates cache hit must be byte-for-byte identical"
        );
        assert_eq!(v1, v2);
        assert_eq!(templates_stats(&session).hits, 1);
        assert_eq!(templates_stats(&session).insertions, 1);

        // includeDerivation: false shares the default key; true gets its own entry.
        let (t3, _) = call(
            &session,
            json!({"id": "t1", "op": "templates", "includeDerivation": false}),
        );
        assert_eq!(t1, t3);
        assert_eq!(templates_stats(&session).hits, 2);

        let (d1, vd1) = call(
            &session,
            json!({"id": "d1", "op": "templates", "includeDerivation": true}),
        );
        assert!(vd1.get("strata").is_some());
        assert!(v1.get("strata").is_none());
        assert_eq!(templates_stats(&session).misses, 2);
        assert_eq!(templates_stats(&session).insertions, 2);

        let (d2, _) = call(
            &session,
            json!({"id": "d1", "op": "templates", "includeDerivation": true}),
        );
        assert_eq!(d1, d2);
        assert_eq!(templates_stats(&session).hits, 3);

        // Overlay edit bumps slot revision and invalidates prior entries for the slot.
        add_supplied_root(&session, "ka");
        let (t4, _) = call(&session, json!({"id": "t1", "op": "templates"}));
        assert_eq!(t1, t4);
        assert_eq!(templates_stats(&session).misses, 3);
        assert_eq!(templates_stats(&session).invalidations, 2);
        assert_eq!(
            session
                .overlay
                .templates
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .len(),
            1
        );
    }

    #[test]
    fn templates_cache_never_caches_unknown_pos_errors() {
        let session = Session::open_hc_xml(TOY_XML, EngineConfig::cli()).expect("open");
        let (_, err) = call(
            &session,
            json!({"id": "e1", "op": "templates", "pos": "NO_SUCH_POS"}),
        );
        assert_eq!(err["code"], "bad_request");
        assert_eq!(templates_stats(&session).insertions, 0);
    }

    fn raw_json(s: &str) -> Arc<RawValue> {
        Arc::from(RawValue::from_string(s.to_string()).expect("valid raw json"))
    }

    fn tmpl_raw(name: &str) -> Arc<RawValue> {
        raw_json(&json!({"templates": [{"name": name, "final": true, "slots": []}]}).to_string())
    }

    fn trace_raw(doc: &str) -> Arc<CachedTraceDetails> {
        Arc::new(CachedTraceDetails {
            status: ParseStatus::Ok,
            work_steps: 1,
            guessed: false,
            refused_listed_stem_guesses: Vec::new(),
            document: raw_json(doc),
            structured: Vec::new(),
            stops: StopReasons::default(),
            unsegmentable_at: None,
        })
    }

    #[test]
    fn templates_cache_enforces_entry_and_byte_limits() {
        let rev0 = Revision::initial();
        let key = |pos: &str| TemplatesKey {
            slot_idx: 0,
            slot_revision: rev0.clone(),
            pos: Some(pos.to_string()),
            include_derivation: false,
        };

        let mut cache = TemplatesCache::with_limits(CacheLimits::new(3, 1024 * 1024));
        for i in 0..5 {
            assert!(cache.insert(key(&format!("p{i}")), tmpl_raw("t")));
        }
        assert_eq!(cache.len(), 3);
        assert!(cache.stats().evictions >= 2);

        let mut byte_cache = TemplatesCache::with_limits(CacheLimits::new(32, 600));
        let payload = "x".repeat(220);
        assert!(byte_cache.insert(key("a"), tmpl_raw(&payload)));
        assert!(byte_cache.insert(key("b"), tmpl_raw(&payload)));
        assert!(byte_cache.bytes() <= 600);
        assert_eq!(byte_cache.len(), 1);
    }

    #[test]
    fn trace_details_cache_hits_and_distinguishes_options_and_invalidates() {
        let session = Session::open_hc_xml(TOY_XML, EngineConfig::cli()).expect("open");

        let (r1, v1) = call(
            &session,
            json!({"id": "p1", "op": "parse", "word": "a", "traceDetails": true}),
        );
        assert_eq!(trace_stats(&session).misses, 1);
        assert_eq!(trace_stats(&session).insertions, 1);

        let (r2, v2) = call(
            &session,
            json!({"id": "p1", "op": "parse", "word": "a", "traceDetails": true}),
        );
        assert_eq!(
            r1, r2,
            "traceDetails cache hit must be byte-for-byte identical"
        );
        assert_eq!(v1, v2);
        assert_eq!(trace_stats(&session).hits, 1);

        // morphOccurrences: true gets a distinct entry.
        let (o1, _) = call(
            &session,
            json!({
                "id": "p1",
                "op": "parse",
                "word": "a",
                "traceDetails": true,
                "morphOccurrences": true
            }),
        );
        assert_eq!(trace_stats(&session).misses, 2);
        assert_eq!(trace_stats(&session).insertions, 2);
        let (o2, _) = call(
            &session,
            json!({
                "id": "p1",
                "op": "parse",
                "word": "a",
                "traceDetails": true,
                "morphOccurrences": true
            }),
        );
        assert_eq!(o1, o2);
        assert_eq!(trace_stats(&session).hits, 2);

        // ruleCosts: true (default 8) vs 16 vs false are separate entries.
        let (_, vc) = call(
            &session,
            json!({
                "id": "p1",
                "op": "parse",
                "word": "a",
                "traceDetails": true,
                "ruleCosts": true
            }),
        );
        assert!(vc["result"].get("ruleCosts").is_some());
        assert!(v1["result"].get("ruleCosts").is_none());
        assert_eq!(trace_stats(&session).misses, 3);
        let (_, vc16) = call(
            &session,
            json!({
                "id": "p1",
                "op": "parse",
                "word": "a",
                "traceDetails": true,
                "ruleCosts": 16
            }),
        );
        assert_eq!(vc16["result"]["ruleCosts"]["topN"], 16);
        assert_eq!(trace_stats(&session).misses, 4);

        // Overlay edit invalidates cached traceDetails for that slot.
        add_supplied_root(&session, "ka");
        let _ = call(
            &session,
            json!({"id": "p1", "op": "parse", "word": "a", "traceDetails": true}),
        );
        assert_eq!(trace_stats(&session).misses, 5);
        assert_eq!(trace_stats(&session).invalidations, 4);
    }

    #[test]
    fn trace_details_cache_distinguishes_case_nfc_nfd_and_case_policy() {
        let nfd_session = Session::open_hc_xml(COMBINING_XML, EngineConfig::cli()).expect("open");
        let nfc = "\u{00e9}a";
        let nfd = "e\u{0301}a";
        assert_ne!(nfc, nfd);

        let (rnfc, _) = call(
            &nfd_session,
            json!({"id": "n1", "op": "parse", "word": nfc, "traceDetails": true}),
        );
        let (rnfd, _) = call(
            &nfd_session,
            json!({"id": "n1", "op": "parse", "word": nfd, "traceDetails": true}),
        );
        assert_ne!(rnfc, rnfd);
        assert_eq!(trace_stats(&nfd_session).misses, 2);
        assert_eq!(trace_stats(&nfd_session).insertions, 2);

        let case_session = Session::open_hc_xml(CASE_XML, EngineConfig::cli()).expect("open");
        let (_, exact_upper) = call(
            &case_session,
            json!({
                "id": "c1",
                "op": "parse",
                "word": "Ab",
                "traceDetails": true,
                "casePolicy": "exact"
            }),
        );
        assert_eq!(exact_upper["form"], "written");
        assert_eq!(exact_upper["result"]["result"]["analyses"], json!([]));

        let (_, wtl_upper) = call(
            &case_session,
            json!({
                "id": "c2",
                "op": "parse",
                "word": "Ab",
                "traceDetails": true,
                "casePolicy": "written-then-lower"
            }),
        );
        assert_eq!(wtl_upper["form"], "lowercase");
        assert_eq!(
            wtl_upper["result"]["result"]["analyses"]
                .as_array()
                .map(Vec::len),
            Some(1)
        );
        // "Ab" hit the cache; "ab" was parsed and cached.
        assert_eq!(trace_stats(&case_session).hits, 1);
        assert_eq!(trace_stats(&case_session).misses, 2);

        // Repeat written-then-lower hits both "Ab" and "ab".
        let (_, wtl_repeat) = call(
            &case_session,
            json!({
                "id": "c3",
                "op": "parse",
                "word": "Ab",
                "traceDetails": true,
                "casePolicy": "written-then-lower"
            }),
        );
        assert_eq!(wtl_repeat["result"], wtl_upper["result"]);
        assert_eq!(wtl_repeat["form"], "lowercase");
        assert_eq!(trace_stats(&case_session).hits, 3);
    }

    #[test]
    fn trace_details_cache_bypasses_bounded_requests_and_refuses_stopped_entries() {
        let session = Session::open_hc_xml(TOY_XML, EngineConfig::cli()).expect("open");

        // Any explicit bound bypasses read and write so capped runs never enter the cache.
        let (_, capped) = call(
            &session,
            json!({
                "id": "b1",
                "op": "parse",
                "word": "a",
                "traceDetails": true,
                "maxWork": 1
            }),
        );
        assert_eq!(capped["status"], "CAP");
        assert_eq!(trace_stats(&session).insertions, 0);
        assert_eq!(trace_stats(&session).hits, 0);
        assert_eq!(trace_stats(&session).misses, 0);

        // Unbounded call succeeds and caches.
        let (_, ok) = call(
            &session,
            json!({"id": "b2", "op": "parse", "word": "a", "traceDetails": true}),
        );
        assert_eq!(ok["status"], "ok");
        assert_eq!(trace_stats(&session).insertions, 1);

        // Subsequent bounded call still bypasses the cached `ok` and stops.
        let (_, capped_after) = call(
            &session,
            json!({
                "id": "b3",
                "op": "parse",
                "word": "a",
                "traceDetails": true,
                "maxWork": 1
            }),
        );
        assert_eq!(capped_after["status"], "CAP");
        assert_eq!(trace_stats(&session).hits, 0);

        // Unit check: cache refuses capped, timed_out, word_mem_capped, capture_capped, and Cancelled entries.
        let mut cache = TraceDetailsCache::default();
        let key = TraceDetailsKey {
            slot_idx: 0,
            slot_revision: Revision::initial(),
            word: "w".into(),
            morph_occurrences: false,
            rule_costs: None,
        };
        let stopped_cases = [
            (
                ParseStatus::Cap,
                StopReasons {
                    capped: true,
                    ..StopReasons::default()
                },
            ),
            (
                ParseStatus::Timeout,
                StopReasons {
                    timed_out: true,
                    ..StopReasons::default()
                },
            ),
            (
                ParseStatus::MemCap,
                StopReasons {
                    word_mem_capped: true,
                    ..StopReasons::default()
                },
            ),
            (
                ParseStatus::MemCap,
                StopReasons {
                    capture_capped: true,
                    ..StopReasons::default()
                },
            ),
            (ParseStatus::Cancelled, StopReasons::default()),
        ];
        for (status, stops) in stopped_cases {
            let entry = Arc::new(CachedTraceDetails {
                status,
                work_steps: 10,
                guessed: false,
                refused_listed_stem_guesses: Vec::new(),
                document: raw_json("{}"),
                structured: Vec::new(),
                stops,
                unsegmentable_at: None,
            });
            assert!(!cache.insert(key.clone(), entry));
        }
        assert_eq!(cache.len(), 0);
    }

    #[test]
    fn trace_details_cache_enforces_entry_and_byte_limits_and_second_chance() {
        let rev0 = Revision::initial();
        let key = |word: &str| TraceDetailsKey {
            slot_idx: 0,
            slot_revision: rev0.clone(),
            word: word.to_string(),
            morph_occurrences: false,
            rule_costs: None,
        };
        let mut cache = TraceDetailsCache::with_limits(CacheLimits::new(3, 1024 * 1024));
        assert!(cache.insert(key("a"), trace_raw("{}")));
        assert!(cache.insert(key("b"), trace_raw("{}")));
        assert!(cache.insert(key("c"), trace_raw("{}")));
        assert!(cache.get(&key("a")).is_some());
        assert!(cache.insert(key("d"), trace_raw("{}")));
        assert_eq!(cache.len(), 3);
        assert!(cache.get(&key("b")).is_none(), "oldest untouched evicted");
        assert!(cache.get(&key("a")).is_some(), "referenced kept");

        let mut byte_cache = TraceDetailsCache::with_limits(CacheLimits::new(32, 600));
        let doc = json!({"d": "x".repeat(200)}).to_string();
        assert!(byte_cache.insert(key("a"), trace_raw(&doc)));
        assert!(byte_cache.insert(key("b"), trace_raw(&doc)));
        assert!(byte_cache.bytes() <= 600);
        assert_eq!(byte_cache.len(), 1);
        assert!(byte_cache.get(&key("a")).is_none());
        assert!(byte_cache.get(&key("b")).is_some());
    }

    #[test]
    fn caches_isolate_slots_and_do_not_let_older_revision_evict_newer() {
        let rev0 = Revision::initial();
        let rev1: Revision = serde_json::from_str("\"rev_1\"").expect("rev_1");
        let tkey = |slot_idx: usize, rev: &Revision, pos: &str| TemplatesKey {
            slot_idx,
            slot_revision: rev.clone(),
            pos: Some(pos.to_string()),
            include_derivation: false,
        };

        let mut tcache = TemplatesCache::default();
        let t0_r0 = tkey(0, &rev0, "N");
        let t0_r1 = tkey(0, &rev1, "N");
        let t1_r0 = tkey(1, &rev0, "N");
        assert!(tcache.insert(t0_r0.clone(), tmpl_raw("old")));
        assert!(tcache.insert(t1_r0.clone(), tmpl_raw("other-slot")));
        assert!(tcache.insert(t0_r1.clone(), tmpl_raw("new")));
        assert!(tcache.get(&t0_r0).is_none());
        assert!(tcache.get(&t0_r1).is_some());
        assert!(tcache.get(&t1_r0).is_some(), "slot 1 stays warm");

        // A late rev_0 insert for slot 0 must not evict rev_1 entries on slot 0.
        assert!(tcache.insert(t0_r0.clone(), tmpl_raw("late")));
        assert!(tcache.get(&t0_r1).is_some(), "rev_1 survives late rev_0");
        assert!(tcache.get(&t1_r0).is_some(), "slot 1 stays warm");

        let tdkey = |slot_idx: usize, rev: &Revision, word: &str| TraceDetailsKey {
            slot_idx,
            slot_revision: rev.clone(),
            word: word.to_string(),
            morph_occurrences: false,
            rule_costs: None,
        };

        let mut tdcache = TraceDetailsCache::default();
        let td0_r0 = tdkey(0, &rev0, "a");
        let td0_r1 = tdkey(0, &rev1, "a");
        let td1_r0 = tdkey(1, &rev0, "a");
        assert!(tdcache.insert(td0_r0.clone(), trace_raw("{}")));
        assert!(tdcache.insert(td1_r0.clone(), trace_raw("{}")));
        assert!(tdcache.insert(td0_r1.clone(), trace_raw("{}")));
        assert!(tdcache.get(&td0_r0).is_none());
        assert!(tdcache.get(&td0_r1).is_some());
        assert!(tdcache.get(&td1_r0).is_some(), "slot 1 stays warm");

        // A late rev_0 insert for slot 0 must not evict rev_1 entries on slot 0.
        assert!(tdcache.insert(td0_r0.clone(), trace_raw("{}")));
        assert!(tdcache.get(&td0_r1).is_some(), "rev_1 survives late rev_0");
        assert!(tdcache.get(&td1_r0).is_some(), "slot 1 stays warm");
    }

    #[test]
    fn caches_refuse_oversized_entries_without_evicting_existing() {
        let rev0 = Revision::initial();
        let tkey = |pos: &str| TemplatesKey {
            slot_idx: 0,
            slot_revision: rev0.clone(),
            pos: Some(pos.to_string()),
            include_derivation: false,
        };
        let mut tcache = TemplatesCache::with_limits(CacheLimits::new(8, 500));
        assert!(tcache.insert(tkey("small"), tmpl_raw("ok")));
        let before_bytes = tcache.bytes();
        assert!(!tcache.insert(tkey("huge"), tmpl_raw(&"x".repeat(600))));
        assert_eq!(tcache.len(), 1);
        assert_eq!(tcache.bytes(), before_bytes);
        assert!(tcache.get(&tkey("small")).is_some());
        assert_eq!(tcache.stats().evictions, 0);

        let tdkey = |word: &str| TraceDetailsKey {
            slot_idx: 0,
            slot_revision: rev0.clone(),
            word: word.to_string(),
            morph_occurrences: false,
            rule_costs: None,
        };
        let mut tdcache = TraceDetailsCache::with_limits(CacheLimits::new(8, 400));
        assert!(tdcache.insert(tdkey("small"), trace_raw("{}")));
        let before_td_bytes = tdcache.bytes();
        let huge_doc = json!({"d": "x".repeat(500)}).to_string();
        assert!(!tdcache.insert(tdkey("huge"), trace_raw(&huge_doc)));
        assert_eq!(tdcache.len(), 1);
        assert_eq!(tdcache.bytes(), before_td_bytes);
        assert!(tdcache.get(&tdkey("small")).is_some());
        assert_eq!(tdcache.stats().evictions, 0);
    }

    #[test]
    fn set_cache_profile_scales_and_resizes_response_caches() {
        let session = Session::open_hc_xml(TOY_XML, EngineConfig::cli()).expect("open");
        assert_eq!(
            session
                .overlay
                .templates
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .limits(),
            ResourceProfile::Balanced.templates_cache_limits()
        );
        assert_eq!(
            session
                .overlay
                .trace_details
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .limits(),
            ResourceProfile::Balanced.trace_details_cache_limits()
        );

        let rev0 = Revision::initial();
        {
            let mut tc = session
                .overlay
                .templates
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            for i in 0..16 {
                tc.insert(
                    TemplatesKey {
                        slot_idx: 0,
                        slot_revision: rev0.clone(),
                        pos: Some(format!("p{i}")),
                        include_derivation: false,
                    },
                    tmpl_raw("t"),
                );
            }
            assert_eq!(tc.len(), 16);
        }
        {
            let mut td = session
                .overlay
                .trace_details
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            for i in 0..100 {
                td.insert(
                    TraceDetailsKey {
                        slot_idx: 0,
                        slot_revision: rev0.clone(),
                        word: format!("w{i}"),
                        morph_occurrences: false,
                        rule_costs: None,
                    },
                    trace_raw("{}"),
                );
            }
            assert_eq!(td.len(), 100);
        }

        session
            .overlay
            .set_cache_profile(ResourceProfile::LowMemory);
        let low_t = ResourceProfile::LowMemory.templates_cache_limits();
        let low_td = ResourceProfile::LowMemory.trace_details_cache_limits();
        {
            let tc = session
                .overlay
                .templates
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            assert_eq!(tc.limits(), low_t);
            assert_eq!(tc.len(), low_t.max_entries);
            assert!(tc.bytes() <= low_t.max_bytes);
        }
        {
            let td = session
                .overlay
                .trace_details
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            assert_eq!(td.limits(), low_td);
            assert_eq!(td.len(), low_td.max_entries);
            assert!(td.bytes() <= low_td.max_bytes);
        }

        session
            .overlay
            .set_cache_profile(ResourceProfile::Throughput);
        assert_eq!(
            session
                .overlay
                .templates
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .limits(),
            ResourceProfile::Throughput.templates_cache_limits()
        );
        assert_eq!(
            session
                .overlay
                .trace_details
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .limits(),
            ResourceProfile::Throughput.trace_details_cache_limits()
        );
    }
}
