//! A circumfix entry's subrules: one per (prefix, prefix environment) by (suffix, suffix environment) pairing (`LoadCircumfixAffixProcessAllomorph`).

use pg_snapshot::*;

use super::affix_rules::SubruleMpr;
use super::text::*;
use super::Exporter;
use crate::compile::affixes::{is_circumfix_prefix_half, is_circumfix_suffix_half};

/// One half's text and its environment sides, `None` for the unconditioned pass.
type Half = (String, Vec<Option<(String, String)>>);

impl<'a> Exporter<'a> {
    fn halves(&mut self, allos: &[&Allomorph], pick: fn(MorphType) -> bool) -> Vec<Half> {
        let mut out = Vec::new();
        for allo in allos.iter().filter(|a| pick(a.morph_type)) {
            self.circumfix_halves.insert(allo.guid.clone());
            let what = format!("allomorph {:?}", allo.guid);
            self.check_allomorph_gates(allo, &what);
            let Some(text) = self.form_text(allo, &what) else {
                continue;
            };
            out.push((text, self.environment_passes(allo, &what)));
        }
        out
    }

    /// Every subrule of the circumfix, each registered under the entry's lexeme form.
    pub(super) fn circumfix_subrules(
        &mut self,
        entry: &LexEntry,
        allos: &[&Allomorph],
        mpr: &SubruleMpr,
    ) -> String {
        let prefixes = self.halves(allos, is_circumfix_prefix_half);
        let suffixes = self.halves(allos, is_circumfix_suffix_half);
        let Some(lexeme) = entry.allomorphs.last() else {
            return String::new();
        };
        let what = format!("circumfix entry {:?}", entry.guid);
        let mut out = String::new();
        for (prefix, prefix_passes) in &prefixes {
            for (suffix, suffix_passes) in &suffixes {
                for prefix_env in prefix_passes {
                    for suffix_env in suffix_passes {
                        let mut lhs = String::new();
                        let mut env = String::new();
                        if prefix_env.is_none() && suffix_env.is_none() {
                            lhs = Self::any_plus();
                        } else {
                            if let Some((_, right)) = prefix_env {
                                lhs.push_str(&Self::prefix_null());
                                lhs.push_str(&self.side_nodes(right, &what));
                            }
                            lhs.push_str(&Self::any_star());
                            if let Some((left, _)) = suffix_env {
                                lhs.push_str(&self.side_nodes(left, &what));
                                lhs.push_str(&Self::suffix_null());
                            }
                            let left = prefix_env.as_ref().map_or("", |(l, _)| l.as_str());
                            let right = suffix_env.as_ref().map_or("", |(_, r)| r.as_str());
                            if !left.is_empty() {
                                let t = self.side_template(left, true, &what);
                                env.push_str(&format!("<LeftEnvironment>{t}</LeftEnvironment>"));
                            }
                            if !right.is_empty() {
                                let t = self.side_template(right, false, &what);
                                env.push_str(&format!("<RightEnvironment>{t}</RightEnvironment>"));
                            }
                        }
                        let insert = |text: String| {
                            format!(
                                "<InsertSegments><PhoneticShape>{}</PhoneticShape></InsertSegments>",
                                esc(&text)
                            )
                        };
                        let n = self.next_seq();
                        let output = format!(
                            "{}<CopyFromInput index=\"stem_{n}\" />{}",
                            insert(format!("{prefix}+")),
                            insert(format!("+{suffix}"))
                        );
                        out.push_str(&self.subrule(n, &lexeme.guid, mpr, &lhs, &output, &env));
                    }
                }
            }
        }
        out
    }
}
