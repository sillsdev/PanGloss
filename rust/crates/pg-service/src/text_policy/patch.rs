//! Lossless comment-preserving patcher for `pangloss-text-policy/v1` documents.
//! Validates input and edits, applies minimal `toml_parser` byte-span splices across all
//! supported TOML shapes (standard tables, dotted keys, inline tables, quoted keys, full
//! arrays, and `[[...]]` array-of-tables), and round-trip verifies via [`TextPolicyDelta::from_text`].

use std::collections::BTreeSet;

use crate::envelope::{ErrorBody, ErrorCode};
use crate::toml_patch::{detect_eol, restore_bom, strip_bom, ParsedToml};
use serde::{Deserialize, Serialize};

use self::patch_equiv::apply_equivalences_field;
use self::patch_splice::{apply_list_field, apply_nwr_scalar};
use crate::word_lists::toml_string;

use super::parse_values::validate_equivalence_uniqueness;
use super::{
    EquivalenceRule, EquivalencesDelta, ListDelta, NonWordRulesDelta, TextPolicyDelta,
    MAX_EQUIVALENCES, MAX_LIST_ENTRIES, MAX_TEXT_POLICY_BYTES, TEXT_POLICY_FORMAT,
};

/// One of the 11 boolean switch keys under `[non_word_rules]`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "camelCase")]
pub enum NonWordRuleKey {
    NoLetter,
    Urls,
    Emails,
    Mentions,
    Hashtags,
    PathsAndDates,
    AllCaps,
    CamelCase,
    SnakeCase,
    DigitMixed,
    EmojiMixed,
}

impl NonWordRuleKey {
    pub const ALL: [Self; 11] = [
        Self::NoLetter,
        Self::Urls,
        Self::Emails,
        Self::Mentions,
        Self::Hashtags,
        Self::PathsAndDates,
        Self::AllCaps,
        Self::CamelCase,
        Self::SnakeCase,
        Self::DigitMixed,
        Self::EmojiMixed,
    ];

    pub(crate) fn as_toml_key(self) -> &'static str {
        match self {
            Self::NoLetter => "no_letter",
            Self::Urls => "urls",
            Self::Emails => "emails",
            Self::Mentions => "mentions",
            Self::Hashtags => "hashtags",
            Self::PathsAndDates => "paths_and_dates",
            Self::AllCaps => "all_caps",
            Self::CamelCase => "camel_case",
            Self::SnakeCase => "snake_case",
            Self::DigitMixed => "digit_mixed",
            Self::EmojiMixed => "emoji_mixed",
        }
    }

    fn slot_mut(self, nwr: &mut NonWordRulesDelta) -> &mut Option<bool> {
        match self {
            Self::NoLetter => &mut nwr.no_letter,
            Self::Urls => &mut nwr.urls,
            Self::Emails => &mut nwr.emails,
            Self::Mentions => &mut nwr.mentions,
            Self::Hashtags => &mut nwr.hashtags,
            Self::PathsAndDates => &mut nwr.paths_and_dates,
            Self::AllCaps => &mut nwr.all_caps,
            Self::CamelCase => &mut nwr.camel_case,
            Self::SnakeCase => &mut nwr.snake_case,
            Self::DigitMixed => &mut nwr.digit_mixed,
            Self::EmojiMixed => &mut nwr.emoji_mixed,
        }
    }

    fn get(self, nwr: &NonWordRulesDelta) -> Option<bool> {
        match self {
            Self::NoLetter => nwr.no_letter,
            Self::Urls => nwr.urls,
            Self::Emails => nwr.emails,
            Self::Mentions => nwr.mentions,
            Self::Hashtags => nwr.hashtags,
            Self::PathsAndDates => nwr.paths_and_dates,
            Self::AllCaps => nwr.all_caps,
            Self::CamelCase => nwr.camel_case,
            Self::SnakeCase => nwr.snake_case,
            Self::DigitMixed => nwr.digit_mixed,
            Self::EmojiMixed => nwr.emoji_mixed,
        }
    }
}

/// One of the editable string-list fields in a `pangloss-text-policy/v1` document.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "camelCase")]
pub enum PolicyListField {
    Joiners,
    StrippableEdgeChars,
    ContactLanguages,
}

impl PolicyListField {
    pub(crate) fn path(self) -> (&'static str, &'static str) {
        match self {
            Self::Joiners => ("segmentation", "joiners"),
            Self::StrippableEdgeChars => ("segmentation", "strippable_edge_chars"),
            Self::ContactLanguages => ("contact_languages", "ordered"),
        }
    }

    fn full_name(self) -> &'static str {
        match self {
            Self::Joiners => "segmentation.joiners",
            Self::StrippableEdgeChars => "segmentation.strippable_edge_chars",
            Self::ContactLanguages => "contact_languages.ordered",
        }
    }

    fn slot_mut(self, delta: &mut TextPolicyDelta) -> &mut Option<ListDelta> {
        match self {
            Self::Joiners => &mut delta.joiners,
            Self::StrippableEdgeChars => &mut delta.strippable_edge_chars,
            Self::ContactLanguages => &mut delta.contact_languages,
        }
    }

    fn get(self, delta: &TextPolicyDelta) -> Option<&ListDelta> {
        match self {
            Self::Joiners => delta.joiners.as_ref(),
            Self::StrippableEdgeChars => delta.strippable_edge_chars.as_ref(),
            Self::ContactLanguages => delta.contact_languages.as_ref(),
        }
    }

    fn validate_value(self, value: &str) -> Result<(), ErrorBody> {
        let valid = match self {
            Self::Joiners | Self::StrippableEdgeChars => value.chars().count() == 1,
            Self::ContactLanguages => {
                !value.is_empty()
                    && value == value.trim()
                    && !value.chars().any(char::is_whitespace)
            }
        };
        if valid {
            Ok(())
        } else {
            Err(refuse(format!(
                "text policy: \"{}\" has invalid entry {:?}",
                self.full_name(),
                value
            )))
        }
    }
}

/// One atomic edit in a `textPolicy` `mode: "patch"` request.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(
    tag = "op",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum TextPolicyEdit {
    /// Set one `[non_word_rules]` boolean switch, or unset it with `null`.
    SetNonWordRule {
        key: NonWordRuleKey,
        value: Option<bool>,
    },
    /// Set `non_word_rules.all_caps_min_len` (`>= 1`), or unset it with `null`.
    SetAllCapsMinLen { value: Option<usize> },
    /// Add one value to a string list field (cancelling an earlier `remove` when sparse).
    ListAdd {
        list: PolicyListField,
        value: String,
    },
    /// Remove one value from a string list field (cancelling an earlier `add` when sparse).
    ListRemove {
        list: PolicyListField,
        value: String,
    },
    /// Replace a string list field whole (including empty `[]`).
    ListReplace {
        list: PolicyListField,
        values: Vec<String>,
    },
    /// Clear this document's override for a string list field so lower layers show through.
    ListReset { list: PolicyListField },
    /// Append one equivalence rule to `[normalization].equivalences`.
    EquivalenceAdd { rule: EquivalenceRule },
    /// Update an equivalence rule by `id` (or add/replace it in sparse delta mode).
    EquivalenceUpdate { rule: EquivalenceRule },
    /// Remove an equivalence rule by `id` (emitting `equivalences = []` when emptying a full list).
    EquivalenceRemove { id: String },
    /// Clear this document's `[normalization].equivalences` override so lower layers show through.
    EquivalenceReset,
}

/// Result of patching a `pangloss-text-policy/v1` document.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct PatchedTextPolicy {
    /// `None` when the document became bare (only `format`, optional `language`, empty tables, and no comments).
    pub text: Option<String>,
    pub removed: bool,
    pub document_changed: bool,
}

#[derive(Default)]
struct TouchedFields {
    nwr_bools: BTreeSet<NonWordRuleKey>,
    all_caps_min_len: bool,
    lists: BTreeSet<PolicyListField>,
    equivalences: bool,
}

fn refuse(message: impl Into<String>) -> ErrorBody {
    ErrorBody::new(ErrorCode::BadRequest, message)
}

fn validate_language_tag(language: &str) -> Result<(), ErrorBody> {
    if language.trim().is_empty()
        || language != language.trim()
        || language.chars().any(char::is_whitespace)
    {
        return Err(refuse(format!(
            "text policy: \"language\" must be a non-empty tag with no whitespace (got {language:?})"
        ))
        .with_field("language", language));
    }
    Ok(())
}

fn validate_rule(rule: &EquivalenceRule) -> Result<(), ErrorBody> {
    if rule.id.is_empty() {
        return Err(refuse("text policy: equivalence \"id\" must not be empty"));
    }
    if rule.from.is_empty() {
        return Err(refuse(
            "text policy: equivalence \"from\" must not be empty",
        ));
    }
    Ok(())
}

fn is_empty_delta(delta: &TextPolicyDelta) -> bool {
    delta.pack_url.is_none()
        && delta.pack_sha256.is_none()
        && delta.unicode.is_none()
        && delta.case_policy.is_none()
        && delta.case_locale.is_none()
        && delta.equivalences.is_none()
        && delta.joiners.is_none()
        && delta.strippable_edge_chars.is_none()
        && delta.contact_languages.is_none()
        && delta.non_word_rules == NonWordRulesDelta::default()
}

fn is_bare_text(text: &str, delta: &TextPolicyDelta) -> Result<bool, ErrorBody> {
    let (_, body) = strip_bom(text);
    let parsed = ParsedToml::parse("text policy", body)?;
    Ok(parsed.comments.is_empty() && is_empty_delta(delta))
}

fn apply_logical_edits(
    initial: &TextPolicyDelta,
    edits: &[TextPolicyEdit],
) -> Result<(TextPolicyDelta, TouchedFields), ErrorBody> {
    let mut delta = initial.clone();
    let mut touched = TouchedFields::default();

    for edit in edits {
        match edit {
            TextPolicyEdit::SetNonWordRule { key, value } => {
                *key.slot_mut(&mut delta.non_word_rules) = *value;
                touched.nwr_bools.insert(*key);
            }
            TextPolicyEdit::SetAllCapsMinLen { value } => {
                if let Some(0) = value {
                    return Err(refuse(
                        "text policy: \"non_word_rules.all_caps_min_len\" must be >= 1",
                    ));
                }
                delta.non_word_rules.all_caps_min_len = *value;
                touched.all_caps_min_len = true;
            }
            TextPolicyEdit::ListAdd { list, value } => {
                list.validate_value(value)?;
                touched.lists.insert(*list);
                let slot = list.slot_mut(&mut delta);
                match slot {
                    Some(ListDelta::Replace(items)) => {
                        if !items.contains(value) {
                            items.push(value.clone());
                        }
                    }
                    Some(ListDelta::Modify { add, remove }) => {
                        if remove.contains(value) {
                            remove.retain(|x| x != value);
                            if add.is_empty() && remove.is_empty() {
                                *slot = None;
                            }
                        } else if !add.contains(value) {
                            add.push(value.clone());
                        }
                    }
                    None => {
                        *slot = Some(ListDelta::Modify {
                            add: vec![value.clone()],
                            remove: Vec::new(),
                        });
                    }
                }
            }
            TextPolicyEdit::ListRemove { list, value } => {
                list.validate_value(value)?;
                touched.lists.insert(*list);
                let slot = list.slot_mut(&mut delta);
                match slot {
                    Some(ListDelta::Replace(items)) => {
                        items.retain(|x| x != value);
                    }
                    Some(ListDelta::Modify { add, remove }) => {
                        if add.contains(value) {
                            add.retain(|x| x != value);
                            if add.is_empty() && remove.is_empty() {
                                *slot = None;
                            }
                        } else if !remove.contains(value) {
                            remove.push(value.clone());
                        }
                    }
                    None => {
                        *slot = Some(ListDelta::Modify {
                            add: Vec::new(),
                            remove: vec![value.clone()],
                        });
                    }
                }
            }
            TextPolicyEdit::ListReplace { list, values } => {
                if values.len() > MAX_LIST_ENTRIES {
                    return Err(refuse(format!(
                        "text policy: \"{}\" exceeds max list entries",
                        list.full_name()
                    )));
                }
                for v in values {
                    list.validate_value(v)?;
                }
                touched.lists.insert(*list);
                *list.slot_mut(&mut delta) = Some(ListDelta::Replace(values.clone()));
            }
            TextPolicyEdit::ListReset { list } => {
                touched.lists.insert(*list);
                *list.slot_mut(&mut delta) = None;
            }
            TextPolicyEdit::EquivalenceAdd { rule } => {
                validate_rule(rule)?;
                touched.equivalences = true;
                match &mut delta.equivalences {
                    Some(EquivalencesDelta::Replace(rules)) => rules.push(rule.clone()),
                    Some(EquivalencesDelta::Modify { add, .. }) => add.push(rule.clone()),
                    None => {
                        delta.equivalences = Some(EquivalencesDelta::Modify {
                            add: vec![rule.clone()],
                            remove: Vec::new(),
                        });
                    }
                }
            }
            TextPolicyEdit::EquivalenceUpdate { rule } => {
                validate_rule(rule)?;
                touched.equivalences = true;
                match &mut delta.equivalences {
                    Some(EquivalencesDelta::Replace(rules)) => {
                        if let Some(existing) = rules.iter_mut().find(|r| r.id == rule.id) {
                            *existing = rule.clone();
                        } else {
                            rules.push(rule.clone());
                        }
                    }
                    Some(EquivalencesDelta::Modify { add, remove }) => {
                        if let Some(existing) = add.iter_mut().find(|r| r.id == rule.id) {
                            *existing = rule.clone();
                        } else {
                            if !remove.contains(&rule.id) {
                                remove.push(rule.id.clone());
                            }
                            add.push(rule.clone());
                        }
                    }
                    None => {
                        delta.equivalences = Some(EquivalencesDelta::Modify {
                            add: vec![rule.clone()],
                            remove: vec![rule.id.clone()],
                        });
                    }
                }
            }
            TextPolicyEdit::EquivalenceRemove { id } => {
                if id.is_empty() {
                    return Err(refuse("text policy: equivalence \"id\" must not be empty"));
                }
                touched.equivalences = true;
                match &mut delta.equivalences {
                    Some(EquivalencesDelta::Replace(rules)) => {
                        rules.retain(|r| r.id != *id);
                    }
                    Some(EquivalencesDelta::Modify { add, remove }) => {
                        if add.iter().any(|r| r.id == *id) {
                            add.retain(|r| r.id != *id);
                            if add.is_empty() && remove.is_empty() {
                                delta.equivalences = None;
                            }
                        } else if !remove.contains(id) {
                            remove.push(id.clone());
                        }
                    }
                    None => {
                        delta.equivalences = Some(EquivalencesDelta::Modify {
                            add: Vec::new(),
                            remove: vec![id.clone()],
                        });
                    }
                }
            }
            TextPolicyEdit::EquivalenceReset => {
                touched.equivalences = true;
                delta.equivalences = None;
            }
        }
    }

    // Validate final list lengths and equivalence uniqueness once per batch.
    for list in [
        PolicyListField::Joiners,
        PolicyListField::StrippableEdgeChars,
        PolicyListField::ContactLanguages,
    ] {
        let count = match list.get(&delta) {
            Some(ListDelta::Replace(v)) => v.len(),
            Some(ListDelta::Modify { add, remove }) => add.len().max(remove.len()),
            None => 0,
        };
        if count > MAX_LIST_ENTRIES {
            return Err(refuse(format!(
                "text policy: \"{}\" exceeds max list entries",
                list.full_name()
            )));
        }
    }
    match &delta.equivalences {
        Some(EquivalencesDelta::Replace(rules)) => {
            if rules.len() > MAX_EQUIVALENCES {
                return Err(refuse(
                    "text policy: \"normalization.equivalences\" exceeds max equivalence rules",
                ));
            }
            validate_equivalence_uniqueness("", None, rules)?;
        }
        Some(EquivalencesDelta::Modify { add, remove }) => {
            if add.len() > MAX_EQUIVALENCES {
                return Err(refuse(
                    "text policy: \"normalization.equivalences.add\" exceeds max equivalence rules",
                ));
            }
            if remove.len() > MAX_LIST_ENTRIES {
                return Err(refuse(
                    "text policy: \"normalization.equivalences.remove\" exceeds max list entries",
                ));
            }
            validate_equivalence_uniqueness("", None, add)?;
        }
        None => {}
    }

    Ok((delta, touched))
}

/// Applies an atomic batch of `edits` to an optional `pangloss-text-policy/v1` document.
/// Creates a fresh canonical document for `language` when `input` is absent or blank,
/// preserves comments/layout/CRLF/BOM otherwise, and verifies round-trip equality via
/// [`TextPolicyDelta::from_text`].
pub(crate) fn patch_text_policy(
    input: Option<&str>,
    language: Option<&str>,
    edits: &[TextPolicyEdit],
) -> Result<PatchedTextPolicy, ErrorBody> {
    if edits.is_empty() {
        return Err(refuse(
            "mode \"patch\" requires a non-empty \"edits\" array",
        ));
    }

    let existing = input.filter(|text| !strip_bom(text).1.trim().is_empty());
    let (has_bom, raw_body, base_delta, was_bare) = match existing {
        None => {
            let Some(lang) = language else {
                return Err(refuse(
                    "text policy: creating a new document requires \"language\"",
                ));
            };
            validate_language_tag(lang)?;
            let base = TextPolicyDelta {
                language: Some(lang.to_string()),
                ..TextPolicyDelta::default()
            };
            let fresh = format!(
                "format = {}\nlanguage = {}\n",
                toml_string(TEXT_POLICY_FORMAT),
                toml_string(lang)
            );
            (false, fresh, base, true)
        }
        Some(raw) => {
            let initial = TextPolicyDelta::from_text(raw)?;
            if let Some(req_lang) = language {
                validate_language_tag(req_lang)?;
                if let Some(doc_lang) = &initial.language {
                    if !doc_lang.eq_ignore_ascii_case(req_lang) {
                        return Err(refuse(format!(
                            "text policy: request \"language\" {req_lang:?} does not match document \"language\" {doc_lang:?}"
                        ))
                        .with_field("language", req_lang));
                    }
                }
            }
            let (bom, body) = strip_bom(raw);
            let bare = is_bare_text(raw, &initial)?;
            (bom, body.to_string(), initial, bare)
        }
    };

    let (target, touched) = apply_logical_edits(&base_delta, edits)?;
    let eol = detect_eol(&raw_body);

    if target == base_delta {
        return match existing {
            Some(raw) if !was_bare => Ok(PatchedTextPolicy {
                text: Some(raw.to_string()),
                removed: false,
                document_changed: false,
            }),
            _ => Ok(PatchedTextPolicy {
                text: None,
                removed: true,
                document_changed: false,
            }),
        };
    }

    let mut body = raw_body;

    // Apply edits one changed field at a time so re-parsing never produces overlapping spans.
    for key in NonWordRuleKey::ALL {
        if !touched.nwr_bools.contains(&key) {
            continue;
        }
        let next = key.get(&target.non_word_rules);
        if next == key.get(&base_delta.non_word_rules) {
            continue;
        }
        let lit = next.map(|b| if b { "true" } else { "false" }.to_string());
        body = apply_nwr_scalar(&body, eol, key.as_toml_key(), lit.as_deref())?;
    }

    if touched.all_caps_min_len
        && target.non_word_rules.all_caps_min_len != base_delta.non_word_rules.all_caps_min_len
    {
        let lit = target
            .non_word_rules
            .all_caps_min_len
            .map(|n| n.to_string());
        body = apply_nwr_scalar(&body, eol, "all_caps_min_len", lit.as_deref())?;
    }

    for list in [
        PolicyListField::Joiners,
        PolicyListField::StrippableEdgeChars,
        PolicyListField::ContactLanguages,
    ] {
        if !touched.lists.contains(&list) {
            continue;
        }
        if list.get(&target) == list.get(&base_delta) {
            continue;
        }
        body = apply_list_field(&body, eol, list, list.get(&target))?;
    }

    if touched.equivalences && target.equivalences != base_delta.equivalences {
        body = apply_equivalences_field(&body, eol, target.equivalences.as_ref())?;
    }

    let out = restore_bom(has_bom, body);
    if out.len() > MAX_TEXT_POLICY_BYTES {
        return Err(refuse(
            "text policy: patched document exceeds the maximum allowed byte limit",
        ));
    }

    let verified = TextPolicyDelta::from_text(&out)?;
    if verified != target {
        return Err(refuse(
            "text policy patch round-trip verification failed: patched document did not match expected policy",
        ));
    }

    if is_bare_text(&out, &verified)? {
        return Ok(PatchedTextPolicy {
            text: None,
            removed: true,
            document_changed: !was_bare,
        });
    }

    let document_changed = existing.is_none_or(|raw| raw != out);
    Ok(PatchedTextPolicy {
        text: Some(out),
        removed: false,
        document_changed,
    })
}

#[path = "patch_equiv.rs"]
mod patch_equiv;
#[path = "patch_splice.rs"]
mod patch_splice;

#[cfg(test)]
#[path = "patch_tests.rs"]
mod tests;
