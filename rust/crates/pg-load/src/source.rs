//! What a grammar source is, decided once from the file name.

use std::path::Path;

/// A grammar source to load.
#[derive(Debug, Clone, Copy)]
pub enum Source<'a> {
    /// A file on disk; its kind is [`SourceKind::sniff`]ed from the extension.
    Path(&'a Path),
    /// HermitCrab XML text the caller already read.
    HcXml(&'a str),
    /// Snapshot JSON text the caller already read.
    SnapshotJson(&'a str),
}

/// The kind of grammar file a path names.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SourceKind {
    /// A FieldWorks `.fwdata` project file.
    FwData,
    /// A FieldWorks `.fwbackup` archive.
    FwBackup,
    /// A `pg-snapshot` `.json` snapshot.
    SnapshotJson,
    /// Anything else is read as HermitCrab XML.
    HcXml,
}

impl SourceKind {
    /// The kind a path's extension names, compared case-insensitively for every kind so `X.FWDATA` and `x.fwdata` load the same way.
    pub fn sniff(path: &Path) -> Self {
        let Some(extension) = path.extension().and_then(|extension| extension.to_str()) else {
            return Self::HcXml;
        };
        if extension.eq_ignore_ascii_case("json") {
            Self::SnapshotJson
        } else if extension.eq_ignore_ascii_case("fwdata") {
            Self::FwData
        } else if extension.eq_ignore_ascii_case("fwbackup") {
            Self::FwBackup
        } else {
            Self::HcXml
        }
    }

    /// Whether the importer reads this kind.
    pub fn is_fieldworks(self) -> bool {
        matches!(self, Self::FwData | Self::FwBackup)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_kind_sniffs_case_insensitively() {
        let kind = |name: &str| SourceKind::sniff(Path::new(name));
        for name in ["a.fwdata", "a.FWDATA", "dir.d/a.FwData"] {
            assert_eq!(kind(name), SourceKind::FwData, "{name}");
        }
        for name in ["a.fwbackup", "a.FWBackup"] {
            assert_eq!(kind(name), SourceKind::FwBackup, "{name}");
        }
        for name in ["a.json", "a.JSON", "a.Json"] {
            assert_eq!(kind(name), SourceKind::SnapshotJson, "{name}");
        }
        for name in ["a.xml", "a", "a.", ".json", "a.fwdata.bak"] {
            assert_eq!(kind(name), SourceKind::HcXml, "{name}");
        }
    }
}
