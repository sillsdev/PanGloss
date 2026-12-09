//! The screen session: the FST-only yes/no/undecided answer for wordforms (`docs/formats/screen.md`), built once per
//! [`Session`](crate::Session) and shared by `pangloss screen`, `serve`, the C ABI and the browser.
//!
//! One module owns the outcome rules (ADR 0017): which build refusals, shape faults and caps make a word `undecided`
//! or `no`, and the codes that say why. Adapters pass words in and write the rows out; none of them decides an outcome.

mod outcome;
mod query_file;
mod query_run;
mod query_summary;
mod run;
#[cfg(test)]
mod tests;

use std::sync::{Arc, Mutex};

use pg_cascade::layer::ReduceCaps;
use pg_cascade::screen::{Screen, ScreenCaps};
use pg_cascade::BuildMeter;
use pg_cascade::CascadeLayers;
use pg_cascade::QueryCaps;
use pg_foma::cascade_intersect::{build_cascade, BuildError};
use pg_grammar::model::Grammar;
use serde_json::{json, Value};

pub use outcome::Verdict;
pub use query_file::{parse_queries_text, parse_queries_value, QUERIES_SCHEMA, QUERIES_VERSION};
pub use run::{ScreenRow, ScreenRun, Tally, Word};

/// The `reason` of every `undecided` when the host guesses roots: HermitCrab then parses words whose root is not in the lexicon, which the cascade cannot model. The same code as the conformance gate.
const GUESS_ROOTS_REASON: &str = "construct.guess-roots";

/// Why the cascade could not be built: the code every wordform then carries and the text the summary keeps.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BuildRefusal {
    pub code: String,
    pub detail: String,
}

/// What answers a wordform: the built screen, or the code every wordform is undecided with.
enum Answerer {
    Screen(Box<Mutex<Screen>>),
    Refused(String),
}

/// The cascade of one grammar, read into a screen once, and the rules that turn a wordform into an outcome. Safe to
/// share: a run takes the screen for its whole word list, so two runs on one session take turns.
pub struct ScreenSession {
    grammar: Arc<Grammar>,
    analyzer: Option<CascadeLayers>,
    refusal: Option<BuildRefusal>,
    answerer: Answerer,
    build_limits: (u64, u64),
    caps: ScreenCaps,
    query_caps: QueryCaps,
}

/// A stable code from a construct's name: `phonology rules` is `construct.phonology-rules`.
fn construct_code(construct: &str) -> String {
    let slug: Vec<&str> = construct
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|part| !part.is_empty())
        .collect();
    format!("construct.{}", slug.join("-").to_ascii_lowercase())
}

fn refusal_of(error: &BuildError) -> BuildRefusal {
    let code = match error {
        BuildError::Refused(refusal) => construct_code(refusal.construct),
        BuildError::Budget(_) => "budget.construction".to_string(),
        BuildError::Accounting(_) => "construct.accounting".to_string(),
    };
    BuildRefusal {
        code,
        detail: error.text(),
    }
}

impl ScreenSession {
    /// Builds the cascade of `grammar` and reads it into a screen. `guess_roots` is the effective setting: with it on
    /// the build is refused before it starts, since HermitCrab then parses words whose root is not in the lexicon.
    pub fn build(grammar: Arc<Grammar>, guess_roots: bool) -> Self {
        Self::build_capped(
            grammar,
            guess_roots,
            ScreenCaps::default(),
            QueryCaps::default(),
        )
    }

    fn build_capped(
        grammar: Arc<Grammar>,
        guess_roots: bool,
        caps: ScreenCaps,
        query_caps: QueryCaps,
    ) -> Self {
        let mut meter = BuildMeter::default_limits();
        let build_limits = meter.limits();
        let (analyzer, refusal) = if guess_roots {
            (
                None,
                Some(BuildRefusal {
                    code: GUESS_ROOTS_REASON.to_string(),
                    detail: "the grammar guesses roots, so HermitCrab parses words whose root is not in the lexicon; the cascade has no lexicon for them; pass --guess=false to screen it with guessing off (a `no` then means no reading without a guessed root)".to_string(),
                }),
            )
        } else {
            match build_cascade(&grammar, false, &mut meter) {
                Ok((layers, _)) => (Some(layers), None),
                Err(error) => (None, Some(refusal_of(&error))),
            }
        };
        let mut screen_refusal = None;
        let answerer = match (&analyzer, &refusal) {
            (_, Some(refusal)) => Answerer::Refused(refusal.code.clone()),
            (Some(analyzer), None) => {
                // the screen reads each layer determinised, trimmed and minimised once, not the raw NFAs (#669)
                let reduced = analyzer.screen_layers(ReduceCaps::default());
                let screen = Screen::new(&reduced.refs(), caps);
                match screen.refusal() {
                    Some(reason) => {
                        screen_refusal = Some(BuildRefusal {
                            code: reason.code().to_string(),
                            detail: format!(
                                "the screen cannot read the cascade layers ({})",
                                reason.code()
                            ),
                        });
                        Answerer::Refused(reason.code().to_string())
                    }
                    None => Answerer::Screen(Box::new(Mutex::new(screen))),
                }
            }
            (None, None) => unreachable!("a build either yields layers or a refusal"),
        };
        let refusal = refusal.or(screen_refusal);
        Self {
            grammar,
            analyzer,
            refusal,
            answerer,
            build_limits,
            caps,
            query_caps,
        }
    }

    /// The summary's `build` object: `refused` for a refused cascade or a refused screen.
    pub fn build_json(&self) -> Value {
        match &self.refusal {
            None => json!({"status": "built"}),
            Some(refusal) => {
                json!({"status": "refused", "reason": refusal.code, "detail": refusal.detail})
            }
        }
    }

    /// Why every word is undecided before it is read: the cascade was not built, or the screen refused its layers.
    pub fn refusal(&self) -> Option<&BuildRefusal> {
        self.refusal.as_ref()
    }

    /// The build meter's byte and step ceilings.
    pub fn build_limits(&self) -> (u64, u64) {
        self.build_limits
    }

    /// The per-word caps of the screen.
    pub fn caps(&self) -> ScreenCaps {
        self.caps
    }
}
