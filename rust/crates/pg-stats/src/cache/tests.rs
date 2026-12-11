use super::rows::INSERT_ROWS;
use super::run_buffer::StatsRunBuffer;
use super::spool::Record;
use super::staged;
use super::StatsCache;
use crate::error::StatsError;
use crate::model::Direction;
use crate::model::{
    FactRecord, GateRecord, IdentityQuality, ObjectKind, RunMetadata, StructuralLocator, WordRecord,
};
use crate::schema;
use crate::test_support::TempDir;
use crate::work_cap::WorkCap;
use rusqlite::Connection;
use std::collections::HashSet;
use std::io::Write;
use std::num::NonZeroUsize;
use std::sync::{Arc, Barrier};
use std::thread;
use std::time::Duration;

pub(super) fn sample_word(form: &str) -> WordRecord {
    WordRecord {
        gates: Some(Vec::new()),
        form: form.to_string(),
        elapsed_ns: 1_000,
        work: 37,
        passes: 1,
        capped: false,
        timed_out: false,
        invalid_shape: false,
        facts: vec![FactRecord {
            object_key: "rule-a".to_string(),
            object_kind: ObjectKind::MorphRule,
            object_label: "Rule A".to_string(),
            identity_quality: IdentityQuality::Authored,
            stratum: Some(StructuralLocator::new("0:Root", "Root")),
            allomorph: None,
            morpheme: None,
            direction: Direction::Analysis,
            attempts: 5,
            work: 20,
            work_steps: 0,
            outputs: 2,
            not_applied: 1,
            no_root: 0,
            surface_mismatch: 0,
            uses: 1,
            self_time_ns: 0,
        }],
    }
}

fn finite(n: u64) -> WorkCap {
    WorkCap::Finite(std::num::NonZeroU64::new(n).unwrap())
}

pub(super) fn sample_run() -> RunMetadata {
    RunMetadata {
        build_info: "test-build".to_string(),
        fwdata_path: "C:/x/project.fwdata".to_string(),
        grammar_hash: "hash-a".to_string(),
        engine: "hc".to_string(),
        options_hash: "opts-a".to_string(),
        options_json: "{}".to_string(),
        created_utc: "2026-08-22T00:00:00Z".to_string(),
        work_cap: None,
    }
}

mod compact;
mod identity;
mod intern;
mod open;
mod profiles;
mod retention;
mod reuse_and_labels;
mod runs;
