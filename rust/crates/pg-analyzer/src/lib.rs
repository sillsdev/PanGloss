#![forbid(unsafe_code)]

mod alternatives;
mod detect;
mod dictionary;
mod occurrence;
mod profile;
mod segment;
mod statistics;
mod text;
mod unicode;

pub use detect::{
    Detection, LanguageProposal, ProposalStatus, MIN_DECISIVE_OCCURRENCES, MIN_NGRAM_CHARS,
    MIN_NGRAM_COVERAGE_PERCENT, MIN_NGRAM_MARGIN_PERCENT,
};
pub use dictionary::{DictionaryIdentity, DictionaryPack};
pub use segment::{is_word_forming, joins_words, segment_words, JOINERS};
use serde::{Deserialize, Serialize};
pub use statistics::{LanguageCounts, Pair, Statistics};
pub use text::{
    analyze_text, AnalyzeOptions, CheckStatus, EvidenceKind, LanguagePack, LimitReason,
    OccurrenceOutcome, OccurrenceResult, PackCheck, Part, Reading, ReadingKind, ResourceIdentity,
    ResourceKind, Span, SplitSupport, SuggestionMethod, TextAnalysis, TextInput, TextRequest,
    TextResult, SCHEMA, SCHEMA_VERSION,
};

/// A profile derived from LDML or supplied as its serialized representation.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct SegmentationProfile {
    pub version: u32,
    pub source_id: String,
    pub source_sha256: String,
    pub word_forming: Vec<char>,
}

/// Source for the profile used by an analysis.
pub enum ProfileInput<'a> {
    Ldml { identity: &'a str, xml: &'a str },
    Json(&'a str),
    Profile(&'a SegmentationProfile),
}

/// Style applied to a half-open source span, in Unicode scalar-value offsets.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct StyledRun {
    pub start: usize,
    pub end: usize,
    pub style: String,
    #[serde(default)]
    pub profile: Option<SegmentationProfile>,
}

/// An occurrence's half-open offsets in all three explicit units.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct Occurrence {
    pub text: String,
    pub code_points: [usize; 2],
    pub utf8: [usize; 2],
    pub utf16: [usize; 2],
}

/// Segmentation result, including the exact profile that produced it.
#[derive(Debug, Serialize, Deserialize)]
pub struct Analysis {
    pub profile: SegmentationProfile,
    pub occurrences: Vec<Occurrence>,
}

/// Segment original text into maximal WordMaker runs. Styles are non-overlapping scalar ranges.
/// Chapter Number and Verse Number runs exclude all characters, including letters.
pub fn analyze(
    text: &str,
    input: ProfileInput<'_>,
    styles: &[StyledRun],
) -> Result<Analysis, String> {
    let profile = match input {
        ProfileInput::Ldml { identity, xml } => profile::from_ldml(identity, xml)?,
        ProfileInput::Json(json) => serde_json::from_str(json).map_err(|e| e.to_string())?,
        ProfileInput::Profile(p) => p.clone(),
    };
    validate_profile(&profile)?;
    let length = text.chars().count();
    let mut end = 0;
    for run in styles {
        if run.start < end || run.end <= run.start || run.end > length {
            return Err(
                "style ranges must be nonempty, ordered, non-overlapping, and within text".into(),
            );
        }
        if let Some(p) = &run.profile {
            validate_profile(p)?;
        }
        end = run.end;
    }
    let mut occurrences = Vec::new();
    let mut start: Option<(usize, usize, usize)> = None;
    let mut utf16 = 0;
    let mut style_index = 0;
    for (cp, (byte, ch)) in text
        .char_indices()
        .chain(std::iter::once((text.len(), '\0')))
        .enumerate()
    {
        while style_index < styles.len() && styles[style_index].end <= cp {
            style_index += 1;
        }
        let label = styles.get(style_index).is_some_and(|r| {
            r.start <= cp && (r.style == "Chapter Number" || r.style == "Verse Number")
        });
        let active_profile = styles
            .get(style_index)
            .filter(|r| r.start <= cp)
            .and_then(|r| r.profile.as_ref())
            .unwrap_or(&profile);
        let word = byte < text.len() && !label && is_word_forming(active_profile, ch);
        if word && start.is_none() {
            start = Some((cp, byte, utf16));
        }
        if !word {
            if let Some((c, b, u)) = start.take() {
                occurrences.push(Occurrence {
                    text: text[b..byte].to_owned(),
                    code_points: [c, cp],
                    utf8: [b, byte],
                    utf16: [u, utf16],
                });
            }
        }
        utf16 += ch.len_utf16();
    }
    Ok(Analysis {
        profile,
        occurrences,
    })
}

#[cfg(test)]
mod tests;

fn validate_profile(profile: &SegmentationProfile) -> Result<(), String> {
    if profile.version != 1
        || profile.source_id.is_empty()
        || profile.source_sha256.len() != 64
        || !profile.source_sha256.bytes().all(|c| c.is_ascii_hexdigit())
    {
        return Err("invalid segmentation profile version, source identity, or SHA-256".into());
    }
    Ok(())
}

impl SegmentationProfile {
    /// A profile whose word-forming set is `chars`, for a writing system whose letters came from somewhere other than
    /// an LDML file. `source_id` names that source and, with the set, fixes the SHA-256.
    pub fn from_word_forming(source_id: &str, chars: impl IntoIterator<Item = char>) -> Self {
        use sha2::{Digest, Sha256};
        let word_forming: Vec<char> = chars
            .into_iter()
            .collect::<std::collections::BTreeSet<_>>()
            .into_iter()
            .collect();
        let mut hasher = Sha256::new();
        hasher.update(source_id.as_bytes());
        for c in &word_forming {
            hasher.update(u32::from(*c).to_le_bytes());
        }
        Self {
            version: 1,
            source_id: source_id.into(),
            source_sha256: format!("{:x}", hasher.finalize()),
            word_forming,
        }
    }
}
