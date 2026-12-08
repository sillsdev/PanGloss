//! A diagnostic subject built only when a finding needs it, so clean items cost no naming or link work.

use super::subject::GrammarHealthSubject;
use super::subject_builders::{lex_entry_subject, morph_rule_subject};
use crate::model::{Grammar, LexEntryId, MRuleId};

pub(super) enum SubjectOwner {
    LexEntry(LexEntryId),
    MorphRule(MRuleId),
}

/// Builds the owner subject only when a diagnostic needs it, so clean items cost no naming or link work.
pub(super) struct LazySubject {
    owner: SubjectOwner,
    subject: Option<GrammarHealthSubject>,
}

impl LazySubject {
    pub(super) fn new(owner: SubjectOwner) -> Self {
        Self {
            owner,
            subject: None,
        }
    }

    pub(super) fn get(
        &mut self,
        grammar: &Grammar,
        fieldworks_project: Option<&str>,
    ) -> Result<&GrammarHealthSubject, crate::GrammarError> {
        if self.subject.is_none() {
            self.subject = Some(match self.owner {
                SubjectOwner::LexEntry(id) => lex_entry_subject(grammar, fieldworks_project, id)?,
                SubjectOwner::MorphRule(id) => morph_rule_subject(grammar, fieldworks_project, id)?,
            });
        }
        Ok(self.subject.as_ref().expect("subject was just built"))
    }
}
