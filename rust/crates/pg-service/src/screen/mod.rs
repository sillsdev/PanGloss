//! The screen session: the FST-only yes/no/undecided answer for wordforms (`docs/formats/screen.md`), built once per
//! [`Session`](crate::Session) and shared by `pangloss screen`, `serve`, the C ABI and the browser.
//!
//! One module owns the outcome rules (ADR 0017): which build refusals, shape faults and caps make a word `undecided`
//! or `no`, and the codes that say why. Adapters pass words in and write the rows out; none of them decides an outcome.

mod ball;
pub(crate) use ball::{
    Ball, BallDetail, BallFilter, CostedBallOutcome, CostedBallWords, Undecided,
};

/// Plants or removes the wrong exclusion `ball_excludes` makes for the tests that prove the comparison catches one.
#[cfg(test)]
pub(crate) fn tests_support_wrong_drop(on: bool) {
    ball::tests_support::WRONG_DROP.with(|w| w.set(on));
}
#[cfg(test)]
mod ball_gate;
#[cfg(test)]
mod ball_tests;
pub(crate) mod builds;
#[cfg(not(target_arch = "wasm32"))]
mod cache;
#[cfg(not(target_arch = "wasm32"))]
mod cache_stats;
mod guess;
#[cfg(not(target_arch = "wasm32"))]
mod nh_witness;
mod outcome;
#[cfg(not(target_arch = "wasm32"))]
mod query_file;
#[cfg(not(target_arch = "wasm32"))]
mod query_run;
#[cfg(not(target_arch = "wasm32"))]
mod query_summary;
mod run;
#[cfg(not(target_arch = "wasm32"))]
mod run_cased;
#[cfg(test)]
mod runtime_tests;
mod supplied;
#[cfg(all(test, not(target_arch = "wasm32")))]
mod supplied_tests;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod tests_env_split;
#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests_guess;
#[cfg(test)]
mod tests_magg;
#[cfg(test)]
mod tests_mark_first;
#[cfg(test)]
mod tests_resource_profile;

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};
#[cfg(not(target_arch = "wasm32"))]
use std::sync::{OnceLock, PoisonError};

use pg_cascade::layer::{ReduceCaps, Token};
use pg_cascade::screen::{Screen, ScreenCaps, ScreenReason};
use pg_cascade::CascadeLayers;
use pg_cascade::QueryCaps;
use pg_cascade::{BuildMeter, Interrupt, InterruptReason};
#[cfg(not(target_arch = "wasm32"))]
use pg_foma::cascade_intersect::{
    build_cascade, build_cascade_staged, build_cascade_with_nets, compile_phon_nets,
    phon::PhonNets, template_stage_need_metered, BuildError, OpCaps, StageNeed, TemplateStage,
    FOMA_BUILD_UNITS,
};
use pg_grammar::model::Grammar;
use serde_json::{json, Value};

pub use builds::ScreenWaitError;
#[cfg(not(target_arch = "wasm32"))]
pub use cache::{CascadeCacheConfig, DEFAULT_CACHE_MAX_BYTES};
#[cfg(not(target_arch = "wasm32"))]
pub use cache_stats::{
    load_plain_screen_stats, plain_screen_stats_key, record_plain_screen_stats, PlainScreenStats,
    ZERO_REJECT_MIN_WORDS,
};
pub use outcome::Verdict;
#[cfg(test)]
pub(crate) use outcome::ANSWERED;
#[cfg(not(target_arch = "wasm32"))]
pub use query_file::{parse_queries_text, parse_queries_value, QUERIES_SCHEMA, QUERIES_VERSION};
#[cfg(not(target_arch = "wasm32"))]
pub(crate) use query_run::PreparedQuerySlot;
#[cfg(test)]
pub(crate) use query_run::{
    ENV_GATE_COMPILES, PREPARED_BUILDS, PREPARED_HITS, PREPARED_SKIPPED_CAP, QUERY_RUNS,
};
pub use run::{ScreenRow, ScreenRun, Tally, Word};
#[cfg(not(target_arch = "wasm32"))]
pub(crate) use run_cased::CasedWord;
#[cfg(not(target_arch = "wasm32"))]
pub(crate) use supplied::build_query_entries;
pub(crate) use supplied::{
    build_added_extra_top, compile_snapshot_top_with_witness, CompileSuppliedErr, SuppliedOverlay,
    SuppliedTop,
};

/// Why the cascade could not be built: the code every wordform then carries and the text the summary keeps.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BuildRefusal {
    pub code: String,
    pub detail: String,
}

/// Words from which the template stage's extra build is repaid by the parses it saves (`docs/design/screen-template-stage.md`).
pub const STAGE_PAYS_WORDS: usize = 800;

/// Whether a build adds the template stage.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum StageChoice {
    #[default]
    Off,
    /// Built whenever the grammar's templates call for it.
    On,
    /// Built when a list of this many words repays it ([`STAGE_PAYS_WORDS`]).
    ForWords(usize),
}

impl StageChoice {
    fn pays(self) -> bool {
        match self {
            StageChoice::Off => false,
            StageChoice::On => true,
            StageChoice::ForWords(words) => words >= STAGE_PAYS_WORDS,
        }
    }
}

/// What bounds one cascade build: the bytes it may charge, and what stops it for the request that wanted it.
#[derive(Debug, Clone)]
pub struct BuildLimits {
    pub bytes: u64,
    /// Asked between construction operations; the default never stops a build.
    pub interrupt: Interrupt,
    /// Whether to build the template stage; the default is the plain screen alone.
    pub template_stage: StageChoice,
    /// Whether roots are guessed (`None`: the grammar's `GuessRoots`); a grammar with a lexical pattern then keeps the guessed-root overlay.
    pub guess: Option<bool>,
    /// Explicit opt-in disk cache for compiled `CascadeLayers` (`None` performs no disk I/O).
    #[cfg(not(target_arch = "wasm32"))]
    pub cache: Option<CascadeCacheConfig>,
}

impl Default for BuildLimits {
    fn default() -> Self {
        BuildLimits {
            bytes: BuildMeter::default_limits().limits().0,
            interrupt: Interrupt::never(),
            template_stage: StageChoice::Off,
            guess: None,
            #[cfg(not(target_arch = "wasm32"))]
            cache: None,
        }
    }
}

/// How the template stage stands: the build's `templateStage` (`docs/formats/screen.md`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StageStatus {
    /// Not asked for (`--template-stage off`): the summary carries no `templateStage`.
    Off,
    /// No stratum has suffix-only templates, so the stage would change nothing.
    None,
    /// Suffix-only templates exist but allow every rule sequence the plain zone does, so no stage is built.
    Vacuous,
    /// No template has three or more slots, so the stage would cost more start-up than it saves.
    ShortTemplates,
    /// The word list is too short to repay the stage's build, so the grammar is not asked whether it has one.
    FewWords,
    /// The second screen, or the check whether the grammar has one, is not ready; the plain screen answers.
    Building,
    /// The second screen's build broke off for this reason and is not tried again; the plain screen answers.
    Failed(String),
    Built,
    /// The stage could not be built or read; the plain screen answers alone. The code says why.
    Refused(String),
}

impl StageStatus {
    /// The stable value of the summary's `build.templateStage`.
    pub fn code(&self) -> String {
        let code = match self {
            StageStatus::Off => "off",
            StageStatus::None => "none",
            StageStatus::Vacuous => "none (vacuous)",
            StageStatus::ShortTemplates => "none (short templates)",
            StageStatus::FewWords => return format!("none (fewer than {STAGE_PAYS_WORDS} words)"),
            StageStatus::Building => "building",
            StageStatus::Failed(why) => return format!("failed ({why})"),
            StageStatus::Built => "built",
            StageStatus::Refused(code) => code,
        };
        code.to_string()
    }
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
    #[cfg(not(target_arch = "wasm32"))]
    analyzer: OnceLock<Arc<CascadeLayers>>,
    char_ids: Option<Arc<BTreeMap<char, Token>>>,
    #[cfg(not(target_arch = "wasm32"))]
    cache_config: Option<cache::CascadeCacheConfig>,
    #[cfg(not(target_arch = "wasm32"))]
    lazy_build: Mutex<()>,
    #[cfg(not(target_arch = "wasm32"))]
    shared_tables: OnceLock<Arc<pg_cascade::screen::SharedTables>>,
    refusal: Option<BuildRefusal>,
    stage: StageStatus,
    answerer: Answerer,
    /// The screen keeps the guessed-root overlay, so the cascade queries, which have no such layer, are refused.
    guess_overlay: bool,
    build_limits: (u64, u64),
    caps: ScreenCaps,
    query_caps: QueryCaps,
    /// Distinct table byte budget per `QuerySet` batch in `screen --query`; memory only, never a verdict.
    query_table_bytes: std::sync::atomic::AtomicUsize,
    #[cfg(test)]
    search_table_bytes_limit: std::sync::atomic::AtomicU64,
    /// A `--cache-dir` entry failed verification during the build and was rebuilt.
    rebuilt_damaged_cache: bool,
    #[cfg(test)]
    pub(crate) plain_cache_hit: bool,
    #[cfg(test)]
    pub(crate) staged_cache_hit: bool,
    #[cfg(test)]
    pub(crate) plain_screen_cache_hit: bool,
    #[cfg(test)]
    pub(crate) staged_screen_cache_hit: bool,
}

#[cfg(not(target_arch = "wasm32"))]
/// A stable code from a construct's name: `phonology rules` is `construct.phonology-rules`.
fn construct_code(construct: &str) -> String {
    let slug: Vec<&str> = construct
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|part| !part.is_empty())
        .collect();
    format!("construct.{}", slug.join("-").to_ascii_lowercase())
}

#[cfg(not(target_arch = "wasm32"))]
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

fn answerer_from_screen(screen: Result<Screen, ScreenReason>) -> (Answerer, Option<BuildRefusal>) {
    match screen {
        Ok(screen) => (Answerer::Screen(Box::new(Mutex::new(screen))), None),
        Err(reason) => (
            Answerer::Refused(reason.code().to_string()),
            Some(BuildRefusal {
                code: reason.code().to_string(),
                detail: format!(
                    "the screen cannot read the cascade layers ({})",
                    reason.code()
                ),
            }),
        ),
    }
}

#[cfg(not(target_arch = "wasm32"))]
pub(super) enum EnsureAnalyzerError {
    Interrupted,
    Refused(Option<String>),
}

#[cfg(not(target_arch = "wasm32"))]
struct BuiltScreen {
    screen: Result<Screen, ScreenReason>,
    stage: StageStatus,
    staged_layer_hit: bool,
    plain_screen_hit: bool,
    staged_screen_hit: bool,
}

impl ScreenSession {
    /// Whether a co-reachability table is attached to this session's screen.
    #[cfg(test)]
    pub(crate) fn has_coreach(&self) -> bool {
        match &self.answerer {
            Answerer::Screen(screen) => screen
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .has_coreach(),
            Answerer::Refused(_) => false,
        }
    }

    /// Sets the `QuerySet` table-byte budget for this screen session.
    #[cfg(test)]
    pub(crate) fn set_query_table_bytes_for_test(&self, bytes: usize) {
        self.query_table_bytes
            .store(bytes, std::sync::atomic::Ordering::Relaxed);
    }

    /// Lowers the compiled-screen table-byte threshold used by `suggest`/`classify` in tests.
    #[cfg(test)]
    pub(crate) fn set_search_table_bytes_limit_for_test(&self, bytes: u64) {
        self.search_table_bytes_limit
            .store(bytes, std::sync::atomic::Ordering::Relaxed);
    }

    #[cfg(test)]
    pub(crate) fn search_table_bytes_limit_for_test(&self) -> Option<u64> {
        let v = self
            .search_table_bytes_limit
            .load(std::sync::atomic::Ordering::Relaxed);
        (v != u64::MAX).then_some(v)
    }

    /// Constructs a live screen directly from precompiled `layers` (for example decoded from a `.pgpack` `SCRN` section) without `pg-foma`.
    pub fn from_layers(grammar: Arc<Grammar>, layers: CascadeLayers) -> Self {
        match Self::from_layers_inner(
            grammar,
            layers,
            ScreenCaps::default(),
            QueryCaps::default(),
            BuildLimits::default(),
            None,
        ) {
            Ok(session) => session,
            Err(reason) => unreachable!("a build that is never interrupted stopped: {reason:?}"),
        }
    }

    /// [`Self::from_layers`] under `limits`, checking `limits.interrupt` between layer reductions.
    pub fn from_layers_within(
        grammar: Arc<Grammar>,
        layers: CascadeLayers,
        limits: BuildLimits,
    ) -> Result<Self, InterruptReason> {
        Self::from_precompiled(grammar, layers, None, limits)
    }

    /// [`Self::from_layers_within`] with `screen`, the finished tables of `layers`, when there are any.
    pub(crate) fn from_precompiled(
        grammar: Arc<Grammar>,
        layers: CascadeLayers,
        screen: Option<Screen>,
        limits: BuildLimits,
    ) -> Result<Self, InterruptReason> {
        Self::from_layers_inner(
            grammar,
            layers,
            ScreenCaps::default(),
            QueryCaps::default(),
            limits,
            screen,
        )
    }

    fn from_layers_inner(
        grammar: Arc<Grammar>,
        layers: CascadeLayers,
        caps: ScreenCaps,
        query_caps: QueryCaps,
        limits: BuildLimits,
        prebuilt: Option<Screen>,
    ) -> Result<Self, InterruptReason> {
        let guess = limits.guess;
        Ok(
            Self::from_layers_plain(grammar, layers, caps, query_caps, limits, prebuilt)?
                .with_guess(guess),
        )
    }

    fn from_layers_plain(
        grammar: Arc<Grammar>,
        layers: CascadeLayers,
        caps: ScreenCaps,
        query_caps: QueryCaps,
        limits: BuildLimits,
        prebuilt: Option<Screen>,
    ) -> Result<Self, InterruptReason> {
        let guess_skipped_stage = limits.template_stage.pays()
            && limits.guess.unwrap_or(grammar.guess_roots)
            && guess::has_pattern_root(&grammar);
        let stage = if guess_skipped_stage {
            StageStatus::Refused(guess::PATTERN_ROOT_REFUSAL.to_string())
        } else {
            StageStatus::Off
        };
        let build_limits =
            BuildMeter::new(limits.bytes, BuildMeter::default_limits().limits().1).limits();
        if layers.supplied_roots {
            let refusal = BuildRefusal {
                code: "construct.supplied-roots".to_string(),
                detail: "not modelled: supplied roots: precompiled layers were built with supplied roots"
                    .to_string(),
            };
            return Ok(Self {
                grammar,
                #[cfg(not(target_arch = "wasm32"))]
                analyzer: OnceLock::new(),
                char_ids: None,
                #[cfg(not(target_arch = "wasm32"))]
                cache_config: None,
                #[cfg(not(target_arch = "wasm32"))]
                lazy_build: Mutex::new(()),
                #[cfg(not(target_arch = "wasm32"))]
                shared_tables: OnceLock::new(),
                answerer: Answerer::Refused(refusal.code.clone()),
                refusal: Some(refusal),
                stage: StageStatus::Off,
                build_limits,
                caps,
                query_caps,
                guess_overlay: false,
                query_table_bytes: Self::default_query_table_bytes(),
                #[cfg(test)]
                search_table_bytes_limit: std::sync::atomic::AtomicU64::new(u64::MAX),
                rebuilt_damaged_cache: false,
                #[cfg(test)]
                plain_cache_hit: false,
                #[cfg(test)]
                staged_cache_hit: false,
                #[cfg(test)]
                plain_screen_cache_hit: false,
                #[cfg(test)]
                staged_screen_cache_hit: false,
            });
        }
        let screen = match prebuilt {
            Some(screen) => screen,
            None => {
                let mut meter = BuildMeter::new(build_limits.0, build_limits.1)
                    .with_interrupt(limits.interrupt.clone());
                layers.reduced_screen(ReduceCaps::default(), caps, &mut meter, &limits.interrupt)?
            }
        };
        let screen_result = match screen.refusal() {
            None => Ok(screen),
            Some(reason) => Err(reason),
        };
        let (answerer, refusal) = answerer_from_screen(screen_result);
        let char_ids = refusal.is_none().then(|| Arc::new(layers.char_ids.clone()));
        #[cfg(not(target_arch = "wasm32"))]
        let analyzer = {
            let cell = OnceLock::new();
            let _ = cell.set(Arc::new(layers));
            cell
        };
        Ok(Self {
            grammar,
            #[cfg(not(target_arch = "wasm32"))]
            analyzer,
            char_ids,
            #[cfg(not(target_arch = "wasm32"))]
            cache_config: None,
            #[cfg(not(target_arch = "wasm32"))]
            lazy_build: Mutex::new(()),
            #[cfg(not(target_arch = "wasm32"))]
            shared_tables: OnceLock::new(),
            refusal,
            stage,
            answerer,
            build_limits,
            caps,
            query_caps,
            guess_overlay: false,
            query_table_bytes: Self::default_query_table_bytes(),
            #[cfg(test)]
            search_table_bytes_limit: std::sync::atomic::AtomicU64::new(u64::MAX),
            rebuilt_damaged_cache: false,
            #[cfg(test)]
            plain_cache_hit: false,
            #[cfg(test)]
            staged_cache_hit: false,
            #[cfg(test)]
            plain_screen_cache_hit: false,
            #[cfg(test)]
            staged_screen_cache_hit: false,
        })
    }

    /// Builds the cascade of `grammar` and reads it into a screen.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn build(grammar: Arc<Grammar>) -> Self {
        Self::build_capped(grammar, ScreenCaps::default(), QueryCaps::default())
    }

    /// [`Self::build`] under `limits`: its byte ceiling, and the `interrupt` it checks between construction operations,
    /// stopping with that reason. A stopped build says nothing about the grammar, so there is no session to keep
    /// (ADR 0017).
    #[cfg(not(target_arch = "wasm32"))]
    pub fn build_within(
        grammar: Arc<Grammar>,
        limits: BuildLimits,
    ) -> Result<Self, InterruptReason> {
        Self::build_inner(grammar, ScreenCaps::default(), QueryCaps::default(), limits)
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn build_capped(grammar: Arc<Grammar>, caps: ScreenCaps, query_caps: QueryCaps) -> Self {
        match Self::build_inner(grammar, caps, query_caps, BuildLimits::default()) {
            Ok(session) => session,
            Err(reason) => unreachable!("a build that is never interrupted stopped: {reason:?}"),
        }
    }

    #[cfg(all(test, not(target_arch = "wasm32")))]
    pub(crate) fn build_within_with_reduce_caps(
        grammar: Arc<Grammar>,
        limits: BuildLimits,
        reduce_caps: ReduceCaps,
    ) -> Result<Self, InterruptReason> {
        Self::build_inner_with_reduce_caps(
            grammar,
            ScreenCaps::default(),
            QueryCaps::default(),
            limits,
            reduce_caps,
        )
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn build_inner(
        grammar: Arc<Grammar>,
        caps: ScreenCaps,
        query_caps: QueryCaps,
        limits: BuildLimits,
    ) -> Result<Self, InterruptReason> {
        Self::build_inner_with_reduce_caps(grammar, caps, query_caps, limits, ReduceCaps::default())
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[allow(clippy::too_many_arguments)]
    fn from_cached_screen(
        grammar: Arc<Grammar>,
        cached: cache::CachedScreen,
        stage: StageStatus,
        build_limits: (u64, u64),
        caps: ScreenCaps,
        query_caps: QueryCaps,
        cache_config: Option<cache::CascadeCacheConfig>,
        damaged: bool,
        plain_screen_cache_hit: bool,
        staged_screen_cache_hit: bool,
    ) -> Self {
        #[cfg(not(test))]
        let _ = (plain_screen_cache_hit, staged_screen_cache_hit);
        Self {
            grammar,
            analyzer: OnceLock::new(),
            char_ids: Some(cached.char_ids),
            cache_config,
            lazy_build: Mutex::new(()),
            shared_tables: OnceLock::new(),
            refusal: None,
            stage,
            answerer: Answerer::Screen(Box::new(Mutex::new(*cached.screen))),
            build_limits,
            caps,
            query_caps,
            guess_overlay: false,
            query_table_bytes: Self::default_query_table_bytes(),
            #[cfg(test)]
            search_table_bytes_limit: std::sync::atomic::AtomicU64::new(u64::MAX),
            rebuilt_damaged_cache: damaged,
            #[cfg(test)]
            plain_cache_hit: false,
            #[cfg(test)]
            staged_cache_hit: false,
            #[cfg(test)]
            plain_screen_cache_hit,
            #[cfg(test)]
            staged_screen_cache_hit,
        }
    }

    /// Loads or rebuilds the plain cascade layers on demand for queries after a `.pgsr`-only startup.
    #[cfg(not(target_arch = "wasm32"))]
    pub(super) fn ensure_analyzer(
        &self,
        interrupt: &Interrupt,
    ) -> Result<&Arc<CascadeLayers>, EnsureAnalyzerError> {
        if let Some(analyzer) = self.analyzer.get() {
            return Ok(analyzer);
        }
        if self.refusal.is_some() {
            return Err(EnsureAnalyzerError::Refused(None));
        }
        let _guard = self
            .lazy_build
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if let Some(analyzer) = self.analyzer.get() {
            return Ok(analyzer);
        }
        if interrupt.why().is_some() {
            return Err(EnsureAnalyzerError::Interrupted);
        }
        let mut meter = BuildMeter::new(self.build_limits.0, self.build_limits.1)
            .with_interrupt(interrupt.clone());
        let built = if let Some(cache) = self.cache_config.as_ref() {
            if let Some(key) = cache::cache_key(&cache.grammar_sha256, self.build_limits, None) {
                let decode_limits = cache::decode_limits_for(self.build_limits.0);
                match cache::load_entry(cache, &key, decode_limits) {
                    cache::Entry::Hit(layers) => Ok(layers),
                    cache::Entry::Damaged | cache::Entry::Missing => {
                        let built = build_cascade(&self.grammar, false, &mut meter)
                            .map(|(layers, _)| layers);
                        if let Ok(ref layers) = built {
                            cache::store_entry(cache, &key, layers);
                        }
                        built
                    }
                }
            } else {
                build_cascade(&self.grammar, false, &mut meter).map(|(layers, _)| layers)
            }
        } else {
            build_cascade(&self.grammar, false, &mut meter).map(|(layers, _)| layers)
        };
        match built {
            Ok(layers) => {
                let _ = self.analyzer.set(Arc::new(layers));
                Ok(self.analyzer.get().expect("analyzer cell just set"))
            }
            Err(error) => match error.interrupted() {
                Some(_) => Err(EnsureAnalyzerError::Interrupted),
                None => Err(EnsureAnalyzerError::Refused(Some(error.text()))),
            },
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn build_inner_with_reduce_caps(
        grammar: Arc<Grammar>,
        caps: ScreenCaps,
        query_caps: QueryCaps,
        limits: BuildLimits,
        reduce_caps: ReduceCaps,
    ) -> Result<Self, InterruptReason> {
        let guess = limits.guess;
        Ok(Self::build_plain(grammar, caps, query_caps, limits, reduce_caps)?.with_guess(guess))
    }

    /// Keeps the guessed-root overlay when roots are guessed and the grammar has a lexical pattern; a screen that cannot keep it is refused, so no guessed word is a `no`.
    fn with_guess(mut self, guess: Option<bool>) -> Self {
        if !guess.unwrap_or(self.grammar.guess_roots) || !guess::has_pattern_root(&self.grammar) {
            return self;
        }
        let staged = self.stage == StageStatus::Built;
        let kept = match &mut self.answerer {
            Answerer::Refused(_) => return self,
            Answerer::Screen(_) if staged => false,
            Answerer::Screen(screen) => {
                let screen = screen
                    .get_mut()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                guess::guess_top(screen.universe())
                    .is_some_and(|top| screen.set_guess_top(top).is_ok())
            }
        };
        if kept {
            self.guess_overlay = true;
            return self;
        }
        let refusal = BuildRefusal {
            code: guess::PATTERN_ROOT_REFUSAL.to_string(),
            detail: "not modelled: pattern root allomorph: guessing roots has no overlay for this screen"
                .to_string(),
        };
        self.answerer = Answerer::Refused(refusal.code.clone());
        self.char_ids = None;
        self.refusal = Some(refusal);
        self
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn build_plain(
        grammar: Arc<Grammar>,
        caps: ScreenCaps,
        query_caps: QueryCaps,
        mut limits: BuildLimits,
        reduce_caps: ReduceCaps,
    ) -> Result<Self, InterruptReason> {
        let guess_skipped_stage = limits.template_stage.pays()
            && limits.guess.unwrap_or(grammar.guess_roots)
            && guess::has_pattern_root(&grammar);
        if guess_skipped_stage {
            // Skip the stage cascade up front so only the stage is refused while the plain screen keeps the guess overlay.
            limits.template_stage = StageChoice::Off;
        }
        let interrupt = &limits.interrupt;
        let mut meter = BuildMeter::new(limits.bytes, BuildMeter::default_limits().limits().1)
            .with_interrupt(interrupt.clone());
        let build_limits = meter.limits();
        let mut damaged = false;
        let mut known_need = None;
        if limits.cache.is_some() {
            if !limits.template_stage.pays() {
                let status = if matches!(limits.template_stage, StageChoice::Off) {
                    StageStatus::Off
                } else {
                    StageStatus::FewWords
                };
                let (_, cached) = Self::load_cached_screen(
                    &limits,
                    build_limits,
                    None,
                    reduce_caps,
                    caps,
                    &mut damaged,
                );
                if let Some(cached) = cached {
                    let stage = if guess_skipped_stage {
                        StageStatus::Refused(guess::PATTERN_ROOT_REFUSAL.to_string())
                    } else {
                        status
                    };
                    return Ok(Self::from_cached_screen(
                        grammar,
                        cached,
                        stage,
                        build_limits,
                        caps,
                        query_caps,
                        limits.cache,
                        damaged,
                        true,
                        false,
                    ));
                }
            } else {
                // Probe stage need on a fresh meter so a tight budget does not drain plain construction.
                let mut need_meter = BuildMeter::new(build_limits.0, build_limits.1)
                    .with_interrupt(interrupt.clone());
                let need = Self::stage_need(&grammar, &mut need_meter)?;
                if need == StageStatus::Built {
                    let (_, cached) = Self::load_cached_screen(
                        &limits,
                        meter.limits(),
                        Some(TemplateStage::default()),
                        reduce_caps,
                        caps,
                        &mut damaged,
                    );
                    if let Some(cached) = cached {
                        return Ok(Self::from_cached_screen(
                            grammar,
                            cached,
                            StageStatus::Built,
                            build_limits,
                            caps,
                            query_caps,
                            limits.cache,
                            damaged,
                            false,
                            true,
                        ));
                    }
                } else {
                    let (_, cached) = Self::load_cached_screen(
                        &limits,
                        meter.limits(),
                        None,
                        reduce_caps,
                        caps,
                        &mut damaged,
                    );
                    if let Some(cached) = cached {
                        return Ok(Self::from_cached_screen(
                            grammar,
                            cached,
                            need,
                            build_limits,
                            caps,
                            query_caps,
                            limits.cache,
                            damaged,
                            true,
                            false,
                        ));
                    }
                }
                known_need = Some(need);
            }
        }
        let mut shared_nets: Option<PhonNets> = None;
        let (plain_result, plain_cache_hit) =
            match Self::cached_or_build(&limits, build_limits, None, &mut damaged, || {
                if limits.template_stage.pays() {
                    let nets = compile_phon_nets(
                        &grammar,
                        false,
                        FOMA_BUILD_UNITS,
                        OpCaps::SCREEN,
                        interrupt,
                    )?;
                    let (layers, _) = build_cascade_with_nets(
                        &grammar,
                        false,
                        &mut meter,
                        FOMA_BUILD_UNITS,
                        None,
                        nets.as_ref(),
                    )?;
                    shared_nets = nets;
                    Ok(layers)
                } else {
                    build_cascade(&grammar, false, &mut meter).map(|(layers, _)| layers)
                }
            }) {
                Ok((layers, hit)) => ((Some(layers), None), hit),
                Err(error) => match error.interrupted() {
                    Some(reason) => return Err(reason),
                    None => ((None, Some(refusal_of(&error))), false),
                },
            };
        let (analyzer, refusal) = plain_result;
        let mut screen_refusal = None;
        let mut stage = StageStatus::None;
        let mut staged_cache_hit = false;
        let mut plain_screen_cache_hit = false;
        let mut staged_screen_cache_hit = false;
        let mut char_ids = None;
        let answerer = match (&analyzer, &refusal) {
            (_, Some(refusal)) => Answerer::Refused(refusal.code.clone()),
            (Some(analyzer), None) => {
                let built = Self::build_screen(
                    &grammar,
                    analyzer,
                    shared_nets.as_ref(),
                    known_need,
                    caps,
                    &limits,
                    reduce_caps,
                    &mut meter,
                    &mut damaged,
                )?;
                stage = if guess_skipped_stage {
                    StageStatus::Refused(guess::PATTERN_ROOT_REFUSAL.to_string())
                } else {
                    built.stage
                };
                staged_cache_hit = built.staged_layer_hit;
                plain_screen_cache_hit = built.plain_screen_hit;
                staged_screen_cache_hit = built.staged_screen_hit;
                let (answerer, refusal) = answerer_from_screen(built.screen);
                if refusal.is_none() {
                    char_ids = Some(Arc::new(analyzer.char_ids.clone()));
                }
                screen_refusal = refusal;
                answerer
            }
            (None, None) => unreachable!("a build either yields layers or a refusal"),
        };
        let refusal = refusal.or(screen_refusal);
        #[cfg(not(test))]
        let _ = (
            plain_cache_hit,
            staged_cache_hit,
            plain_screen_cache_hit,
            staged_screen_cache_hit,
        );
        let analyzer_cell = OnceLock::new();
        if let Some(layers) = analyzer {
            let _ = analyzer_cell.set(Arc::new(layers));
        }
        Ok(Self {
            grammar,
            analyzer: analyzer_cell,
            char_ids,
            cache_config: limits.cache,
            lazy_build: Mutex::new(()),
            shared_tables: OnceLock::new(),
            refusal,
            stage,
            answerer,
            build_limits,
            caps,
            query_caps,
            guess_overlay: false,
            query_table_bytes: Self::default_query_table_bytes(),
            #[cfg(test)]
            search_table_bytes_limit: std::sync::atomic::AtomicU64::new(u64::MAX),
            rebuilt_damaged_cache: damaged,
            #[cfg(test)]
            plain_cache_hit,
            #[cfg(test)]
            staged_cache_hit,
            #[cfg(test)]
            plain_screen_cache_hit,
            #[cfg(test)]
            staged_screen_cache_hit,
        })
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn cached_or_build(
        limits: &BuildLimits,
        build_limits: (u64, u64),
        stage: Option<TemplateStage>,
        damaged: &mut bool,
        build: impl FnOnce() -> Result<CascadeLayers, BuildError>,
    ) -> Result<(CascadeLayers, bool), BuildError> {
        if let Some(reason) = limits.interrupt.why() {
            return Err(BuildError::Budget(Interrupt::refusal(reason, "cascade")));
        }
        #[cfg(not(target_arch = "wasm32"))]
        if let Some((cache, key)) = limits.cache.as_ref().and_then(|cache| {
            let key = cache::cache_key(&cache.grammar_sha256, build_limits, stage)?;
            Some((cache, key))
        }) {
            let decode_limits = cache::decode_limits_for(limits.bytes);
            match cache::load_entry(cache, &key, decode_limits) {
                cache::Entry::Hit(layers) => return Ok((layers, true)),
                cache::Entry::Damaged => *damaged = true,
                cache::Entry::Missing => {}
            }
            let layers = build()?;
            cache::store_entry(cache, &key, &layers);
            return Ok((layers, false));
        }
        #[cfg(target_arch = "wasm32")]
        let _ = (build_limits, stage, damaged);
        Ok((build()?, false))
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn load_cached_screen<'a>(
        limits: &'a BuildLimits,
        build_limits: (u64, u64),
        stage: Option<TemplateStage>,
        reduce_caps: ReduceCaps,
        caps: ScreenCaps,
        damaged: &mut bool,
    ) -> (
        Option<(&'a cache::CascadeCacheConfig, String)>,
        Option<cache::CachedScreen>,
    ) {
        let Some((cache, key)) = limits.cache.as_ref().and_then(|cache| {
            let key = cache::screen_cache_key(
                &cache.grammar_sha256,
                build_limits,
                stage,
                reduce_caps,
                caps.max_bytes,
            )?;
            Some((cache, key))
        }) else {
            return (None, None);
        };
        let decode_limits = cache::decode_limits_for(limits.bytes);
        match cache::load_screen_entry(cache, &key, decode_limits, caps) {
            cache::ScreenEntry::Hit(cached) => (Some((cache, key)), Some(cached)),
            cache::ScreenEntry::Damaged => {
                *damaged = true;
                (Some((cache, key)), None)
            }
            cache::ScreenEntry::Missing => (Some((cache, key)), None),
        }
    }

    /// The screen over the stage cascade when one is asked for and binds (it alone answers every word), else over the plain cascade, with the stage's status.
    #[cfg(not(target_arch = "wasm32"))]
    #[allow(clippy::too_many_arguments)]
    fn build_screen(
        grammar: &Grammar,
        analyzer: &CascadeLayers,
        shared_nets: Option<&PhonNets>,
        known_need: Option<StageStatus>,
        caps: ScreenCaps,
        limits: &BuildLimits,
        reduce_caps: ReduceCaps,
        meter: &mut BuildMeter,
        damaged: &mut bool,
    ) -> Result<BuiltScreen, InterruptReason> {
        let status = match limits.template_stage {
            StageChoice::Off => StageStatus::Off,
            choice if !choice.pays() => StageStatus::FewWords,
            _ => match Self::build_stage(
                grammar,
                shared_nets,
                known_need,
                caps,
                limits,
                reduce_caps,
                meter,
                damaged,
            )? {
                Ok((screen, _char_ids, layer_hit, screen_hit)) => {
                    return Ok(BuiltScreen {
                        screen: Ok(screen),
                        stage: StageStatus::Built,
                        staged_layer_hit: layer_hit,
                        plain_screen_hit: false,
                        staged_screen_hit: screen_hit,
                    });
                }
                Err(status) => status,
            },
        };
        let (cache_slot, cached_screen) =
            Self::load_cached_screen(limits, meter.limits(), None, reduce_caps, caps, damaged);
        if let Some(cached) = cached_screen {
            return Ok(BuiltScreen {
                screen: Ok(*cached.screen),
                stage: status,
                staged_layer_hit: false,
                plain_screen_hit: true,
                staged_screen_hit: false,
            });
        }
        // the screen reads each layer determinised, trimmed and minimised once, not the raw NFAs (#669)
        let screen = analyzer.reduced_screen(reduce_caps, caps, meter, &limits.interrupt)?;
        if screen.refusal().is_none() {
            if let Some((cache, key)) = cache_slot {
                cache::store_screen_entry(cache, &key, &screen, &analyzer.char_ids);
            }
        }
        Ok(BuiltScreen {
            screen: match screen.refusal() {
                None => Ok(screen),
                Some(reason) => Err(reason),
            },
            stage: status,
            staged_layer_hit: false,
            plain_screen_hit: false,
            staged_screen_hit: false,
        })
    }

    /// The stage's screen, char map, and cache-hit flags `(layer_hit, screen_hit)`, or why the grammar gets none.
    #[cfg(not(target_arch = "wasm32"))]
    #[allow(clippy::too_many_arguments, clippy::type_complexity)]
    fn build_stage(
        grammar: &Grammar,
        shared_nets: Option<&PhonNets>,
        known_need: Option<StageStatus>,
        caps: ScreenCaps,
        limits: &BuildLimits,
        reduce_caps: ReduceCaps,
        meter: &mut BuildMeter,
        damaged: &mut bool,
    ) -> Result<
        Result<(Screen, Arc<BTreeMap<char, Token>>, bool, bool), StageStatus>,
        InterruptReason,
    > {
        let need = match known_need {
            Some(need) => need,
            None => Self::stage_need(grammar, meter)?,
        };
        if need != StageStatus::Built {
            return Ok(Err(need));
        }
        let stage = Some(TemplateStage::default());
        let (cache_slot, cached_screen) =
            Self::load_cached_screen(limits, meter.limits(), stage, reduce_caps, caps, damaged);
        if let Some(cached) = cached_screen {
            return Ok(Ok((*cached.screen, cached.char_ids, false, true)));
        }
        let built = Self::cached_or_build(limits, meter.limits(), stage, damaged, || {
            match shared_nets {
                Some(nets) => build_cascade_with_nets(
                    grammar,
                    false,
                    meter,
                    FOMA_BUILD_UNITS,
                    stage,
                    Some(nets),
                ),
                None => build_cascade_staged(
                    grammar,
                    false,
                    meter,
                    FOMA_BUILD_UNITS,
                    OpCaps::SCREEN,
                    stage,
                ),
            }
            .map(|(layers, _)| layers)
        });
        let (layers, hit) = match built {
            Ok(built) => built,
            Err(error) => {
                return match error.interrupted() {
                    Some(reason) => Err(reason),
                    None => Ok(Err(StageStatus::Refused(refusal_of(&error).code))),
                }
            }
        };
        // the screen reads each layer determinised, trimmed and minimised once, not the raw NFAs (#669)
        let screen = layers.reduced_screen(reduce_caps, caps, meter, &limits.interrupt)?;
        if let Some(reason) = screen.refusal() {
            return Ok(Err(StageStatus::Refused(reason.code().to_string())));
        }
        if let Some((cache, key)) = cache_slot {
            cache::store_screen_entry(cache, &key, &screen, &layers.char_ids);
        }
        Ok(Ok((screen, Arc::new(layers.char_ids), hit, false)))
    }

    /// What the grammar's templates say about a stage; `Built` when one would bind.
    #[cfg(not(target_arch = "wasm32"))]
    fn stage_need(
        grammar: &Grammar,
        meter: &mut BuildMeter,
    ) -> Result<StageStatus, InterruptReason> {
        Ok(match template_stage_need_metered(grammar, meter) {
            Ok(StageNeed::None) => StageStatus::None,
            Ok(StageNeed::Vacuous) => StageStatus::Vacuous,
            Ok(StageNeed::Short) => StageStatus::ShortTemplates,
            Ok(StageNeed::Binds) => StageStatus::Built,
            Err(error) => match error.interrupted() {
                Some(reason) => return Err(reason),
                None => StageStatus::Refused(refusal_of(&error).code),
            },
        })
    }

    /// A second screen with the template stage over the plain cascade `analyzer` (if loaded), or why there is none.
    #[cfg(not(target_arch = "wasm32"))]
    fn build_stage_over(
        grammar: Arc<Grammar>,
        analyzer: Option<Arc<CascadeLayers>>,
        cache_config: Option<cache::CascadeCacheConfig>,
        limits: BuildLimits,
    ) -> Result<Result<Self, StageStatus>, InterruptReason> {
        let mut meter = BuildMeter::new(limits.bytes, BuildMeter::default_limits().limits().1)
            .with_interrupt(limits.interrupt.clone());
        let caps = ScreenCaps::default();
        let mut damaged = false;
        let built = Self::build_stage(
            &grammar,
            None,
            None,
            caps,
            &limits,
            ReduceCaps::default(),
            &mut meter,
            &mut damaged,
        )?;
        Ok(built.map(|(screen, char_ids, _hit, _screen_hit)| {
            let analyzer_cell = OnceLock::new();
            if let Some(layers) = analyzer {
                let _ = analyzer_cell.set(layers);
            }
            Self {
                grammar,
                analyzer: analyzer_cell,
                char_ids: Some(char_ids),
                cache_config,
                lazy_build: Mutex::new(()),
                shared_tables: OnceLock::new(),
                refusal: None,
                stage: StageStatus::Built,
                answerer: Answerer::Screen(Box::new(Mutex::new(screen))),
                build_limits: meter.limits(),
                caps,
                query_caps: QueryCaps::default(),
                guess_overlay: false,
                query_table_bytes: Self::default_query_table_bytes(),
                #[cfg(test)]
                search_table_bytes_limit: std::sync::atomic::AtomicU64::new(u64::MAX),
                rebuilt_damaged_cache: damaged,
                #[cfg(test)]
                plain_cache_hit: false,
                #[cfg(test)]
                staged_cache_hit: _hit,
                #[cfg(test)]
                plain_screen_cache_hit: false,
                #[cfg(test)]
                staged_screen_cache_hit: _screen_hit,
            }
        }))
    }

    /// The summary's `build` object: `refused` for a refused cascade or a refused screen.
    pub fn build_json(&self) -> Value {
        match &self.refusal {
            None if self.stage == StageStatus::Off => json!({"status": "built"}),
            None => json!({"status": "built", "templateStage": self.stage.code()}),
            Some(refusal) => {
                json!({"status": "refused", "reason": refusal.code, "detail": refusal.detail})
            }
        }
    }

    /// How the template stage stands.
    pub fn template_stage(&self) -> &StageStatus {
        &self.stage
    }

    /// Why every word is undecided before it is read: the cascade was not built, or the screen refused its layers.
    pub fn refusal(&self) -> Option<&BuildRefusal> {
        self.refusal.as_ref()
    }

    /// Did the build find a damaged or outdated `--cache-dir` entry and replace it? A host says so once.
    pub fn rebuilt_damaged_cache(&self) -> bool {
        self.rebuilt_damaged_cache
    }

    /// True when this screen admits every string as a head root because guessing is enabled with a pattern root.
    pub fn uses_guess_overlay(&self) -> bool {
        self.guess_overlay
    }

    /// The build meter's byte and step ceilings.
    pub fn build_limits(&self) -> (u64, u64) {
        self.build_limits
    }

    /// The per-word caps of the screen.
    pub fn caps(&self) -> ScreenCaps {
        self.caps
    }

    /// The grammar this screen was built over.
    pub(crate) fn grammar(&self) -> &Grammar {
        &self.grammar
    }

    /// Alphabet size of the built screen, or `None` when the screen was refused.
    pub(crate) fn universe(&self) -> Option<u32> {
        match &self.answerer {
            Answerer::Screen(screen) => {
                let s = screen
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                u32::try_from(s.universe()).ok()
            }
            Answerer::Refused(_) => None,
        }
    }

    /// Deterministic size metrics of the compiled screen's reduced tables, or `None` if refused.
    pub(crate) fn compiled_cost(&self) -> Option<pg_cascade::screen::CompiledScreenCost> {
        match &self.answerer {
            Answerer::Screen(screen) => Some(
                screen
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .compiled_cost(),
            ),
            Answerer::Refused(_) => None,
        }
    }

    /// Whether this session's base Tier-1 `SurfaceNfa` is attached.
    pub(crate) fn has_surface_nfa(&self) -> bool {
        match &self.answerer {
            Answerer::Screen(screen) => screen
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .has_surface_nfa(),
            Answerer::Refused(_) => false,
        }
    }

    /// Whether `surface` was compiled for this session's lower layers and `extra`.
    pub(crate) fn extra_surface_matches(
        &self,
        extra: &pg_cascade::ExtraTop,
        surface: &pg_cascade::ExtraSurface,
    ) -> bool {
        match &self.answerer {
            Answerer::Screen(screen) => screen
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .extra_surface_matches(extra, surface),
            Answerer::Refused(_) => false,
        }
    }

    /// Ensures `top`'s Tier-1 [`pg_cascade::ExtraSurface`] is compiled for this session's base `SurfaceNfa`.
    /// Returns `Ok(None)` when there is no base `SurfaceNfa` or the overlay acceptor exceeds build caps.
    pub(crate) fn ensure_extra_surface(
        &self,
        top: &supplied::SuppliedTop,
        interrupt: &pg_cascade::Interrupt,
    ) -> Result<Option<u64>, CompileSuppliedErr> {
        if self.refusal.is_some() {
            return Ok(None);
        }
        let Some(base_bytes) = self.compiled_cost().and_then(|c| c.surface_nfa_bytes) else {
            return Ok(None);
        };
        if let Some(cached) = top.cached_extra_surface() {
            return match cached {
                Some(es) if self.extra_surface_matches(top.extra_top(), &es) => {
                    Ok(Some(es.serialized_bytes()))
                }
                _ => Ok(None),
            };
        }
        if interrupt.why().is_some() {
            return Err(CompileSuppliedErr::Transient);
        }
        let _build_guard = top.extra_surface_build_lock();
        if let Some(cached) = top.cached_extra_surface() {
            return match cached {
                Some(es) if self.extra_surface_matches(top.extra_top(), &es) => {
                    Ok(Some(es.serialized_bytes()))
                }
                _ => Ok(None),
            };
        }
        if interrupt.why().is_some() {
            return Err(CompileSuppliedErr::Transient);
        }
        let snapshot = match &self.answerer {
            Answerer::Screen(screen) => {
                let guard = screen
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                if self.guess_overlay {
                    guard.fork_without_guess_top()
                } else {
                    guard.fork()
                }
            }
            Answerer::Refused(_) => return Ok(None),
        };
        let max_bytes = pg_cascade::screen::SurfaceBuildCaps::default()
            .max_bytes
            .saturating_sub(base_bytes);
        let caps = pg_cascade::screen::SurfaceBuildCaps {
            max_bytes,
            ..pg_cascade::screen::SurfaceBuildCaps::default()
        };
        let built = snapshot
            .build_extra_surface_nfa(top.extra_top(), caps, interrupt)
            .map_err(|_| CompileSuppliedErr::Transient)?;
        let bytes = built
            .as_ref()
            .map(pg_cascade::ExtraSurface::serialized_bytes);
        top.set_extra_surface(built);
        Ok(bytes)
    }

    /// Screens each cached NFD wordform through `TopMode::Replace(top)` on a forked screen with no locks held (#1698).
    /// Returns `Some(keep)` where `true` means `No` or `InvalidShape`; returns `None` if refused or `NoLayers`.
    pub(crate) fn screen_replace_words(
        &self,
        top: pg_cascade::ExtraTop,
        words: &[Arc<str>],
    ) -> Option<Vec<bool>> {
        if self.refusal.is_some() {
            return None;
        }
        let mut fork = match &self.answerer {
            Answerer::Screen(screen) => screen
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .fork(),
            Answerer::Refused(_) => return None,
        };
        // Reset any lowered byte budget inherited from a prior request's `begin_run`.
        fork.begin_run(None);
        fork.set_replaced_top(top).ok()?;
        let mut keep = Vec::with_capacity(words.len());
        for word in words {
            match self.tokenize(word)? {
                outcome::Tokenized::NoLayers => return None,
                outcome::Tokenized::InvalidShape(_) => keep.push(true),
                outcome::Tokenized::UnknownCharacter => keep.push(false),
                outcome::Tokenized::Tokens(tokens) => {
                    let survived = matches!(fork.screen(&tokens), pg_cascade::screen::Screened::No);
                    keep.push(survived);
                }
            }
        }
        Some(keep)
    }

    /// Content-indexed view of the session screen's `Arc<Table>` allocations for query table sharing.
    #[cfg(not(target_arch = "wasm32"))]
    pub(super) fn shared_tables(&self) -> Option<Arc<pg_cascade::screen::SharedTables>> {
        let Answerer::Screen(screen) = &self.answerer else {
            return None;
        };
        let shared = self.shared_tables.get_or_init(|| {
            let guard = screen.lock().unwrap_or_else(PoisonError::into_inner);
            Arc::new(guard.shared_tables())
        });
        Some(Arc::clone(shared))
    }

    /// The per-word query caps of the screen.
    pub fn query_caps(&self) -> QueryCaps {
        self.query_caps
    }

    fn default_query_table_bytes() -> std::sync::atomic::AtomicUsize {
        std::sync::atomic::AtomicUsize::new(
            crate::resource_profile::ResourceProfile::default().screen_query_table_bytes(),
        )
    }

    /// Takes the `QuerySet` batch byte budget of `profile` for later `--query` runs (`screen --resource-profile`). It changes batching and peak memory only; every answer is the same.
    pub fn use_resource_profile(&self, profile: crate::resource_profile::ResourceProfile) {
        self.query_table_bytes.store(
            profile.screen_query_table_bytes(),
            std::sync::atomic::Ordering::Relaxed,
        );
    }
}
