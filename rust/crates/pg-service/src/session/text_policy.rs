//! Segmentation-profile lookup and layered text-policy accessors on [`Session`].

use std::sync::Arc;

use pg_analyzer::SegmentationProfile;

use super::Session;
use crate::envelope::{ErrorBody, ErrorCode};

impl Session {
    /// Writing system and segmentation profile for `lang` (required when holding multiple grammars; ASCII case-insensitive).
    pub(crate) fn segmentation_profile(
        &self,
        lang: Option<&str>,
    ) -> Result<(Option<&str>, &SegmentationProfile), ErrorBody> {
        let Some(tag) = lang else {
            if self.grammars.len() > 1 {
                return Err(ErrorBody::new(
                    ErrorCode::BadRequest,
                    "this session holds multiple grammars; \"lang\" is required",
                )
                .with_field("reason", "language_required"));
            }
            let seg = &self.grammars[0].segmentation;
            return Ok(match seg.systems.first() {
                Some((tag, profile)) => (Some(tag.as_str()), profile),
                None => (None, &seg.baseline),
            });
        };
        if self.grammars.len() == 1 && self.grammars[0].segmentation.systems.is_empty() {
            return Ok((None, &self.grammars[0].segmentation.baseline));
        }
        // Prefer any grammar slot's bound vernacular tag before falling back to analysis writing systems.
        for slot in &self.grammars {
            if slot.matches_language(tag) {
                if let Some((known, profile)) = slot
                    .segmentation
                    .systems
                    .iter()
                    .find(|(known, _)| known.eq_ignore_ascii_case(tag))
                {
                    return Ok((Some(known.as_str()), profile));
                }
            }
        }
        for slot in &self.grammars {
            if let Some((known, profile)) = slot
                .segmentation
                .systems
                .iter()
                .find(|(known, _)| known.eq_ignore_ascii_case(tag))
            {
                return Ok((Some(known.as_str()), profile));
            }
        }
        let known: Vec<&str> = self
            .grammars
            .iter()
            .flat_map(|s| s.segmentation.systems.iter().map(|(t, _)| t.as_str()))
            .collect();
        Err(ErrorBody::new(
            ErrorCode::BadRequest,
            format!(
                "unknown writing system {tag:?}; this project has: {}",
                known.join(", ")
            ),
        )
        .with_field("writingSystems", known))
    }

    /// Segmentation profile for a specific grammar slot (used by `documentStats`).
    pub(crate) fn segmentation_profile_of(
        &self,
        slot_idx: usize,
        lang: Option<&str>,
    ) -> Result<(Option<&str>, &SegmentationProfile), ErrorBody> {
        let seg = &self.grammars[slot_idx].segmentation;
        let Some(tag) = lang else {
            return Ok(match seg.systems.first() {
                Some((tag, profile)) => (Some(tag.as_str()), profile),
                None => (None, &seg.baseline),
            });
        };
        if seg.systems.is_empty() {
            return Ok((None, &seg.baseline));
        }
        seg.systems
            .iter()
            .find(|(known, _)| known.eq_ignore_ascii_case(tag))
            .map(|(known, profile)| (Some(known.as_str()), profile))
            .ok_or_else(|| {
                let known: Vec<&str> = seg.systems.iter().map(|(t, _)| t.as_str()).collect();
                ErrorBody::new(
                    ErrorCode::BadRequest,
                    format!(
                        "unknown writing system {tag:?}; this project has: {}",
                        known.join(", ")
                    ),
                )
                .with_field("writingSystems", known)
            })
    }

    /// The effective text-policy snapshot held now for the primary grammar (slot `0`).
    pub fn text_policy(&self) -> Arc<crate::text_policy::TextPolicySnapshot> {
        self.text_policy_of(0)
    }

    /// The effective text-policy snapshot held now for grammar slot `slot_idx`.
    pub fn text_policy_of(&self, slot_idx: usize) -> Arc<crate::text_policy::TextPolicySnapshot> {
        self.overlay.text_policy_of(slot_idx)
    }

    pub(crate) fn text_policies(&self) -> Vec<Arc<crate::text_policy::TextPolicySnapshot>> {
        self.overlay.text_policies()
    }

    pub(crate) fn text_policy_stamps(&self) -> Vec<Option<String>> {
        self.overlay.text_policy_stamps()
    }

    pub(crate) fn validate_text_policy_language_of(
        &self,
        slot_idx: usize,
        delta: &crate::text_policy::TextPolicyDelta,
    ) -> Result<(), ErrorBody> {
        crate::session_slot::validate_slot_text_policy_language(self, slot_idx, delta)
    }

    /// Loads an optional `pangloss-text-policy/v1` document from a `.pgpack` manifest as Layer 2 on slot `0`.
    pub fn with_pgpack_text_policy(self, raw_toml: Option<&str>) -> Result<Self, ErrorBody> {
        self.with_slot_pgpack_text_policy(0, raw_toml)
    }

    /// Loads an optional `pangloss-text-policy/v1` document from a `.pgpack` manifest as Layer 2 on `slot_idx`.
    pub fn with_slot_pgpack_text_policy(
        self,
        slot_idx: usize,
        raw_toml: Option<&str>,
    ) -> Result<Self, ErrorBody> {
        let baseline = match raw_toml {
            Some(text) => {
                let delta = crate::text_policy::TextPolicyDelta::from_text(text)?;
                self.validate_text_policy_language_of(slot_idx, &delta)?;
                Some(delta)
            }
            None => None,
        };
        self.overlay.set_pgpack_text_policy_of(slot_idx, baseline)?;
        Ok(self)
    }

    /// Loads `manifest.text_policy` (when present) as Layer 2 (`pgpack` baseline) on this session.
    pub fn with_pack_manifest(self, manifest: &pg_pack::PackManifest) -> Result<Self, ErrorBody> {
        self.with_pgpack_text_policy(manifest.text_policy.as_deref())
    }

    /// Loads a `pangloss-text-policy/v1` TOML document as Layer 3 (`workspace` override) on the matching slot (or all slots when unlabelled in a multi-grammar session).
    pub fn with_workspace_text_policy(self, raw_toml: &str) -> Result<Self, ErrorBody> {
        let delta = crate::text_policy::TextPolicyDelta::from_text(raw_toml)?;
        let slots = crate::session_slot::resolve_workspace_policy_slots(&self, &delta)?;
        for slot_idx in slots {
            self.overlay
                .set_workspace_text_policy_of(slot_idx, delta.clone())?;
        }
        Ok(self)
    }

    pub(crate) fn set_workspace_text_policy_of(
        &self,
        slot_idx: usize,
        delta: crate::text_policy::TextPolicyDelta,
    ) -> Result<
        (
            Arc<crate::text_policy::TextPolicySnapshot>,
            Arc<crate::text_policy::TextPolicySnapshot>,
        ),
        ErrorBody,
    > {
        self.validate_text_policy_language_of(slot_idx, &delta)?;
        self.overlay.set_workspace_text_policy_of(slot_idx, delta)
    }

    pub(crate) fn clear_workspace_text_policy_of(
        &self,
        slot_idx: usize,
    ) -> Result<
        (
            Arc<crate::text_policy::TextPolicySnapshot>,
            Arc<crate::text_policy::TextPolicySnapshot>,
        ),
        ErrorBody,
    > {
        self.overlay.clear_workspace_text_policy_of(slot_idx)
    }
}
