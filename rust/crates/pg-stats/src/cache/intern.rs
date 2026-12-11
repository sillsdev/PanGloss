//! Interning of objects and structural locators into stable ids, per call and per flush.

use std::collections::HashMap;

use rusqlite::{params, Connection, TransactionBehavior};

use super::rows::{execute_cached, query_id_cached};
use super::StatsCache;
use crate::error::StatsError;
use crate::model::{GateRecord, IdentityQuality, ObjectKind, StructuralLocator};
use crate::schema;

impl StatsCache {
    fn intern(
        &self,
        insert: impl FnOnce(&Connection) -> Result<i64, StatsError>,
    ) -> Result<i64, StatsError> {
        self.with_identity(TransactionBehavior::Immediate, |conn| {
            crate::pack::refuse_packed_writer(conn)?;
            schema::StatsProfile::from_schema_version(self.schema_version)?
                .require_object_facts()?;
            insert(conn)
        })
    }

    /// Returns the stable id for `(key, kind)`, inserting a new `object` row on first sight.
    /// `morpheme` is only ever `Some` for a `lex_entry` object; every other kind interns the
    /// `morpheme` sentinel (id 0).
    pub fn intern_object(
        &self,
        key: &str,
        kind: ObjectKind,
        label: &str,
        identity_quality: IdentityQuality,
        morpheme: Option<&StructuralLocator>,
    ) -> Result<i64, StatsError> {
        self.intern(|conn| intern_object_on(conn, key, kind, label, identity_quality, morpheme))
    }

    /// Returns the stable id for a stratum `key`, inserting a new row on first sight.
    pub fn intern_stratum(&self, locator: &StructuralLocator) -> Result<i64, StatsError> {
        self.intern(|conn| intern_stratum_on(conn, locator))
    }

    /// Returns the stable id for an allomorph `key`, inserting a new row on first sight.
    pub fn intern_allomorph(&self, locator: &StructuralLocator) -> Result<i64, StatsError> {
        self.intern(|conn| intern_allomorph_on(conn, locator))
    }

    /// Returns the stable id for a morpheme `key`, inserting a new row on first sight.
    pub fn intern_morpheme(&self, locator: &StructuralLocator) -> Result<i64, StatsError> {
        self.intern(|conn| intern_morpheme_on(conn, locator))
    }
}

/// `object`'s `UNIQUE(key, kind)` index makes `INSERT OR IGNORE` + `SELECT` race-safe across processes.
fn intern_object_on(
    conn: &Connection,
    key: &str,
    kind: ObjectKind,
    label: &str,
    identity_quality: IdentityQuality,
    morpheme: Option<&StructuralLocator>,
) -> Result<i64, StatsError> {
    let morpheme_id = match morpheme {
        Some(locator) => intern_morpheme_on(conn, locator)?,
        None => 0,
    };
    execute_cached(
        conn,
        "INSERT OR IGNORE INTO object (key, kind, label, identity_quality, morpheme_id) VALUES (?1, ?2, ?3, ?4, ?5)",
        params![key, kind.as_str(), label, identity_quality.as_str(), morpheme_id],
    )?;
    query_id_cached(
        conn,
        "SELECT object_id FROM object WHERE key = ?1 AND kind = ?2",
        params![key, kind.as_str()],
    )
}

#[derive(Clone, Copy)]
pub(super) enum LocatorTable {
    Stratum,
    Allomorph,
    Morpheme,
}

/// Ids one flush already interned, valid because its write lock keeps them from changing; first sight still inserts, so ids and first labels are unchanged.
#[derive(Default)]
pub(super) struct Interner {
    objects: HashMap<&'static str, HashMap<String, i64>>,
    features: HashMap<String, HashMap<String, HashMap<String, i64>>>,
    strata: HashMap<String, i64>,
    allomorphs: HashMap<String, i64>,
    morphemes: HashMap<String, i64>,
}

impl Interner {
    pub(super) fn feature(
        &mut self,
        conn: &Connection,
        gate: &GateRecord,
    ) -> Result<i64, StatsError> {
        if let Some(&id) = self
            .features
            .get(&gate.feature_kind)
            .and_then(|modes| modes.get(&gate.mode))
            .and_then(|keys| keys.get(&gate.feature_key))
        {
            return Ok(id);
        }
        execute_cached(
            conn,
            "INSERT OR IGNORE INTO feature (key, kind, label, mode) VALUES (?1, ?2, ?3, ?4)",
            params![
                gate.feature_key,
                gate.feature_kind,
                gate.feature_label,
                gate.mode
            ],
        )?;
        let id = query_id_cached(
            conn,
            "SELECT feature_id FROM feature WHERE key=?1 AND kind=?2 AND mode=?3",
            params![gate.feature_key, gate.feature_kind, gate.mode],
        )?;
        self.features
            .entry(gate.feature_kind.clone())
            .or_default()
            .entry(gate.mode.clone())
            .or_default()
            .insert(gate.feature_key.clone(), id);
        Ok(id)
    }

    pub(super) fn object(
        &mut self,
        conn: &Connection,
        key: &str,
        kind: ObjectKind,
        label: &str,
        identity_quality: IdentityQuality,
        morpheme: Option<&StructuralLocator>,
    ) -> Result<i64, StatsError> {
        if let Some(locator) = morpheme {
            self.locator(conn, LocatorTable::Morpheme, locator)?;
        }
        if let Some(&id) = self.objects.get(kind.as_str()).and_then(|ids| ids.get(key)) {
            return Ok(id);
        }
        let id = intern_object_on(conn, key, kind, label, identity_quality, morpheme)?;
        self.objects
            .entry(kind.as_str())
            .or_default()
            .insert(key.to_string(), id);
        Ok(id)
    }

    pub(super) fn locator(
        &mut self,
        conn: &Connection,
        table: LocatorTable,
        locator: &StructuralLocator,
    ) -> Result<i64, StatsError> {
        let ids = match table {
            LocatorTable::Stratum => &mut self.strata,
            LocatorTable::Allomorph => &mut self.allomorphs,
            LocatorTable::Morpheme => &mut self.morphemes,
        };
        if let Some(&id) = ids.get(&locator.key) {
            return Ok(id);
        }
        let id = intern_locator_on(conn, table, locator)?;
        ids.insert(locator.key.clone(), id);
        Ok(id)
    }
}

fn intern_locator_on(
    conn: &Connection,
    table: LocatorTable,
    locator: &StructuralLocator,
) -> Result<i64, StatsError> {
    let (insert, select) = match table {
        LocatorTable::Stratum => (
            "INSERT OR IGNORE INTO stratum (key, label) VALUES (?1, ?2)",
            "SELECT stratum_id FROM stratum WHERE key = ?1",
        ),
        LocatorTable::Allomorph => (
            "INSERT OR IGNORE INTO allomorph (key, label) VALUES (?1, ?2)",
            "SELECT allomorph_id FROM allomorph WHERE key = ?1",
        ),
        LocatorTable::Morpheme => (
            "INSERT OR IGNORE INTO morpheme (key, label) VALUES (?1, ?2)",
            "SELECT morpheme_id FROM morpheme WHERE key = ?1",
        ),
    };
    execute_cached(conn, insert, params![locator.key, locator.label])?;
    query_id_cached(conn, select, params![locator.key])
}

fn intern_stratum_on(conn: &Connection, locator: &StructuralLocator) -> Result<i64, StatsError> {
    intern_locator_on(conn, LocatorTable::Stratum, locator)
}

fn intern_allomorph_on(conn: &Connection, locator: &StructuralLocator) -> Result<i64, StatsError> {
    intern_locator_on(conn, LocatorTable::Allomorph, locator)
}

fn intern_morpheme_on(conn: &Connection, locator: &StructuralLocator) -> Result<i64, StatsError> {
    intern_locator_on(conn, LocatorTable::Morpheme, locator)
}
