//! Why a load produced no grammar.

use std::fmt;

use pg_grammar::GrammarError;
use pg_snapshot::{ConversionProvenance, Snapshot, SnapshotError, SourceInventoryStatus};

/// Whether a FieldWorks import's provenance carries a fatal source issue (corrupt input, outside ADR 0018's degrade-and-warn rule).
pub fn import_has_fatal_issues(provenance: &ConversionProvenance) -> bool {
    provenance.source_inventory_status == SourceInventoryStatus::ImportedWithFatalIssues
        || provenance.import_issues.iter().any(|issue| issue.fatal)
}

/// A load that produced no grammar. A load never fails on bad grammar data (ADR 0018): this is an unreadable or malformed input, or the compile's own refusal of a lossy conversion.
#[derive(Debug)]
pub enum LoadRefusal {
    /// The input could not be read or parsed; the message names the path and the step.
    Input(String),
    /// The snapshot JSON handed in as text did not parse.
    SnapshotJson(SnapshotError),
    /// The compile refused. `snapshot` is the imported or parsed snapshot when [`load`](crate::load) owned it, so a caller can still write what the import produced.
    Compile {
        error: GrammarError,
        snapshot: Option<Box<Snapshot>>,
    },
}

impl fmt::Display for LoadRefusal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Input(message) => f.write_str(message),
            Self::SnapshotJson(error) => write!(f, "parse snapshot: {error}"),
            Self::Compile { error, .. } => write!(f, "{error}"),
        }
    }
}

impl std::error::Error for LoadRefusal {}
