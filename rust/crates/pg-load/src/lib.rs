//! The one source-to-[`Grammar`](pg_grammar::model::Grammar) entry: [`load`] reads a grammar source, validates it, compiles it and hands back the grammar with its diagnostics in one fixed order.
//!
//! Before this crate every host (the CLI, retire, the foma worker, facts, the tools) sniffed the file kind, chose an import, remembered to call `Snapshot::validate` and ordered the warnings itself, and the copies drifted: a snapshot `.json` skipped the dangling-reference warnings a `.fwdata` load printed. Here the order is stated once: importer warnings, then [`Snapshot::validate`](pg_snapshot::Snapshot::validate), then the compile's own (ADR 0008), deduplicated by the compile.
//!
//! The module never prints. Diagnostics come back as values ([`Loaded::diagnostics`], [`LoadRefusal`]); a host that echoes them to a terminal does so at its own edge (#642).
//!
//! Cargo feature `fieldworks` (default) gates the FieldWorks importer. A build without it (wasm, ffi) loads only [`Source::HcXml`] and [`Source::SnapshotJson`], and refuses a FieldWorks path loudly.

mod load;
mod options;
mod refusal;
mod source;

pub use load::{
    compile_snapshot, load, load_hc_xml, read_snapshot, read_snapshot_with_extras,
    read_snapshot_with_options, CompileRecord, Loaded, ReadSnapshot,
};
pub use options::{ImportDetail, LoadOptions};
pub use refusal::{import_has_fatal_issues, LoadRefusal};
pub use source::{Source, SourceKind};
