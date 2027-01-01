//! Counts construction units while a net is built, enforces the containment bounds and stops a build that outgrows its budget.

use crate::replace::PhonologyLoweringError;
use foma::constructions::{
    fsm_compose, fsm_count, fsm_ignore, fsm_intersect, fsm_symbol, fsm_union,
};
#[cfg(test)]
use foma::constructions::{fsm_equivalent, fsm_kleene_star};
use foma::determinize::fsm_determinize;
use foma::minimize::fsm_minimize;
use foma::options::FomaOptions;
use foma::regex::fsm_parse_regex;
use foma::reverse::fsm_reverse;
use foma::types::{Fsm, Tern, OP_IGNORE_ALL};
use pg_cascade::{Interrupt, InterruptReason};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};
use std::sync::Mutex;

#[cfg(test)]
mod minimize_tests;
mod subset;
#[cfg(test)]
mod tests;

/// States and arcs of one foma network.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize)]
pub struct Size {
    pub states: usize,
    pub arcs: usize,
}

/// Why no admission net can be built for a grammar; the caller then uses the plain parse.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AdmissionRefusal {
    CharacterTables(usize),
    /// More than one stratum has phonological rules, or a rule after the phonological stratum edits its input.
    StratumLayout(String),
    /// A compounding rule cuts or deletes stem material.
    CompoundingEditsStem(String),
    Cascade(PhonologyLoweringError),
    Construction(String),
    /// Every rule is admitted for every word, so a net would add nothing; carries the affix rule count.
    NoUsablePiece(usize),
    Containment {
        structure: String,
        size: usize,
    },
    /// The build would pass its construction budget; carries the units spent when it stopped.
    ConstructionBudget {
        spent: u64,
        budget: u64,
    },
}

impl AdmissionRefusal {
    /// A short stable reason for reports.
    pub fn reason(&self) -> String {
        match self {
            Self::CharacterTables(n) => format!("character-tables:{n}"),
            Self::StratumLayout(why) => format!("stratum-layout:{why}"),
            Self::CompoundingEditsStem(rule) => format!("compounding-edits-stem:{rule}"),
            Self::Cascade(error) => format!("cascade:{error:?}"),
            Self::Construction(why) => format!("construction:{why}"),
            Self::NoUsablePiece(n) => format!("no-usable-piece:{n}"),
            Self::Containment { structure, size } => format!("containment:{structure}:{size}"),
            Self::ConstructionBudget { spent, budget } => {
                format!("construction-budget:{spent} of {budget} units")
            }
        }
    }
}

/// Bytes foma holds per construction unit an operation is charged, measured on the largest Mbugwe rule (527 MB for 2.9M units).
pub const BYTES_PER_UNIT: u64 = 185;

/// Bytes one arc of a foma net takes, for reporting a net's size.
pub const BYTES_PER_ARC: u64 = 16;

/// A budget no build reaches.
pub const UNLIMITED_UNITS: u64 = u64::MAX;

/// Instructions per `RuleAdmission::construction_units` unit; a callgrind fit on nine grammars, the cascade build and planning included, finds 526 to 1,426 instructions a unit and puts the estimate between 0.77 and 2.1 times the measured cost.
pub const ADMISSION_UNIT_WEIGHT: u64 = 1100;

/// Instructions per `Tiled::construction_units` unit; a callgrind fit on eight grammars, the cascade read from the admission, finds 224 to 973 instructions a unit and puts the estimate between 0.77 and 3.3 times the measured cost.
pub const TILED_UNIT_WEIGHT: u64 = 750;

/// Instructions per table transition counted by `RuleAdmission::admit_counted`, tokenizing included; per-grammar fits run from 21 to 74.
pub const ADMIT_STEP_WEIGHT: u64 = 26;

/// Instructions per table transition counted by `Tiled::rejects_counted` on words it applies to, the fixed tokenizing cost included; per-grammar fits run from 416 to 13,818.
pub const TILED_STEP_WEIGHT: u64 = 660;

/// Instructions foma's parser spends per replace operator, per byte of text and per distinct symbol of a rule with a replace operator; a callgrind fit on 190 rules of seven grammars, scaled up by a fifth, with every grammar's total within 0.72 to 0.98 of the fit before scaling.
const REPLACE_OPERATOR_IR: u64 = 10_000_000;
const REPLACE_BYTE_IR: u64 = 31_000;
const REPLACE_SYMBOL_IR: u64 = 490_000;

/// Instructions per byte of text for a regular expression with no replace operator; the same fit on 1,228 expressions puts the total at 0.87 of the measured cost before rounding up.
const PLAIN_BYTE_IR: u64 = 7_000;

/// Instructions that one construction unit stands for when a parse is charged.
const PARSE_UNIT_IR: u64 = 1100;

/// Construction units that parsing `text` is charged, known before foma runs it.
pub(crate) fn regex_units(text: &str) -> u64 {
    let operators = text.matches("->").count() as u64;
    let instructions = if operators == 0 {
        PLAIN_BYTE_IR * text.len() as u64
    } else {
        let symbols: std::collections::HashSet<char> = text
            .chars()
            .filter(|c| !c.is_ascii_punctuation() && !c.is_whitespace())
            .collect();
        REPLACE_OPERATOR_IR * operators
            + REPLACE_BYTE_IR * text.len() as u64
            + REPLACE_SYMBOL_IR * symbols.len() as u64
    };
    instructions.div_ceil(PARSE_UNIT_IR)
}

pub(crate) fn size(net: &Fsm) -> Size {
    Size {
        states: net.statecount.max(0) as usize,
        arcs: net.arccount.max(0) as usize,
    }
}

/// States plus arcs of a net.
pub(crate) fn size_sum(net: &Fsm) -> usize {
    let size = size(net);
    size.states + size.arcs
}

fn weight(net: &Fsm) -> u64 {
    size_sum(net) as u64
}

/// Counts construction units (states plus arcs a foma operation reads or makes), checks bounds, and refuses an operation that would pass the budget before it runs.
pub(crate) struct Meter {
    units: AtomicU64,
    budget: u64,
    /// Most arcs one net a counted operation makes may hold; a bigger net refuses the build.
    arc_cap: u64,
    /// Most units one operation may be charged before it runs.
    op_cap: u64,
    refused: AtomicBool,
    /// Asked before every operation; a request that was cancelled or ran out of time stops the build here.
    interrupt: Interrupt,
    /// Set when the interrupt, not a budget or a cap, refused the build.
    interrupted: Mutex<Option<InterruptReason>>,
    /// What first stopped the build, for the refusal detail.
    stopped_by: Mutex<Option<String>>,
}

impl Default for Meter {
    fn default() -> Self {
        Self::within(UNLIMITED_UNITS)
    }
}

impl Meter {
    pub(crate) fn within(budget: u64) -> Self {
        Self {
            units: AtomicU64::new(0),
            budget,
            arc_cap: u64::MAX,
            op_cap: u64::MAX,
            refused: AtomicBool::new(false),
            interrupt: Interrupt::never(),
            interrupted: Mutex::new(None),
            stopped_by: Mutex::new(None),
        }
    }

    /// This meter refusing every operation once `interrupt` fires, and naming the reason in [`Self::interrupted`].
    pub(crate) fn with_interrupt(mut self, interrupt: Interrupt) -> Self {
        self.interrupt = interrupt;
        self
    }

    /// Why the request stopped this build, when it did.
    pub(crate) fn interrupted(&self) -> Option<InterruptReason> {
        self.interrupted.lock().ok().and_then(|g| *g)
    }

    /// This meter refusing the build as soon as one operation is charged more than `op_units` units (about [`BYTES_PER_UNIT`] bytes each, charged before it runs) or makes a net of more than `arcs` arcs (about [`BYTES_PER_ARC`] bytes each), so a build that is about to run away stops in about a second, not after it holds gigabytes.
    pub(crate) fn with_caps(mut self, op_units: u64, arcs: u64) -> Self {
        self.op_cap = op_units;
        self.arc_cap = arcs;
        self
    }

    /// What first stopped the build: the budget that ran out or the net that grew too large.
    pub(crate) fn stopped_by(&self) -> Option<String> {
        self.stopped_by.lock().ok().and_then(|g| g.clone())
    }

    fn stop(&self, why: impl FnOnce() -> String) {
        if let Ok(mut slot) = self.stopped_by.lock() {
            if slot.is_none() {
                *slot = Some(why());
            }
        }
    }

    /// Whether `next` more units fit; a build that is refused answers false to every operation after.
    pub(crate) fn allows(&self, next: u64) -> bool {
        if self.refused.load(Relaxed) {
            return false;
        }
        if let Some(reason) = self.interrupt.why() {
            if let Ok(mut slot) = self.interrupted.lock() {
                slot.get_or_insert(reason);
            }
            self.stop(|| format!("the request was stopped ({reason:?})"));
            self.refused.store(true, Relaxed);
            return false;
        }
        let spent = self.units.load(Relaxed);
        if next > self.op_cap {
            self.stop(|| {
                format!(
                    "one operation is charged {next} foma construction units (about {} MB), over the per-operation cap of {}",
                    next * BYTES_PER_UNIT / 1_000_000,
                    self.op_cap
                )
            });
            self.refused.store(true, Relaxed);
            return false;
        }
        let fits = spent.saturating_add(next) <= self.budget;
        if !fits {
            self.stop(|| {
                format!(
                    "{spent} foma construction units spent and an operation needing {next} more passes the budget of {}",
                    self.budget
                )
            });
        }
        self.refused.store(!fits, Relaxed);
        fits
    }

    /// Whether an operation has already been refused.
    #[cfg(test)]
    pub(crate) fn refused(&self) -> bool {
        self.refused.load(Relaxed)
    }

    /// Foma construction units spent so far on this meter.
    pub(crate) fn units(&self) -> u64 {
        self.units.load(Relaxed)
    }

    /// Units left in the budget before a refusal; 0 once refused.
    pub(crate) fn remaining(&self) -> u64 {
        if self.refused.load(Relaxed) {
            return 0;
        }
        self.budget.saturating_sub(self.units.load(Relaxed))
    }

    /// Maximum batch size to flush at once so multi-state chunks stay within `op_cap`.
    pub(crate) fn flush_limit(&self, cap: u64) -> u64 {
        cap.min(self.op_cap)
    }

    /// Charges `next` units before running an operation; returns `Err` without spending if it does not fit.
    pub(crate) fn charge_before(&self, next: u64) -> Result<(), AdmissionRefusal> {
        if !self.allows(next) {
            return Err(self.exhausted());
        }
        self.units
            .store(self.units.load(Relaxed).saturating_add(next), Relaxed);
        Ok(())
    }

    /// Charges `out` units after running an operation; returns `Err` if total spend passes the budget.
    pub(crate) fn charge_made(&self, out: u64) -> Result<(), AdmissionRefusal> {
        if self.refused.load(Relaxed) {
            return Err(self.exhausted());
        }
        let spent = self.units.load(Relaxed).saturating_add(out);
        self.units.store(spent, Relaxed);
        if spent > self.budget {
            self.stop(|| {
                format!(
                    "{spent} foma construction units spent after an operation made {out} more, passing the budget of {}",
                    self.budget
                )
            });
            self.refused.store(true, Relaxed);
            return Err(self.exhausted());
        }
        Ok(())
    }

    /// The refusal for a build that has run out of budget, with the units spent so far.
    pub(crate) fn exhausted(&self) -> AdmissionRefusal {
        AdmissionRefusal::ConstructionBudget {
            spent: self.units.load(Relaxed),
            budget: self.budget,
        }
    }

    /// Stops the build when what is spent plus `next` more passes the budget.
    #[cfg(test)]
    pub(crate) fn check(&self, next: usize) -> Result<(), AdmissionRefusal> {
        match self.allows(next as u64) {
            true => Ok(()),
            false => Err(self.exhausted()),
        }
    }

    /// Counts a net made by a foma operation in this meter, refusing immediately if it exceeds the arc cap or budget.
    pub(crate) fn made(&self, net: Fsm) -> Result<Fsm, AdmissionRefusal> {
        if self.refused.load(Relaxed) {
            return Err(self.exhausted());
        }
        let arcs = net.arccount.max(0) as u64;
        if arcs > self.arc_cap {
            if !self.refused.swap(true, Relaxed) {
                self.stop(|| {
                    format!(
                        "an operation made a net of {arcs} arcs (about {} MB), over the cap of {} arcs",
                        arcs * BYTES_PER_ARC / 1_000_000,
                        self.arc_cap
                    )
                });
            }
            return Err(self.exhausted());
        }
        self.charge_made(weight(&net))?;
        Ok(net)
    }

    pub(crate) fn unary(
        &self,
        net: Fsm,
        op: impl FnOnce(Fsm) -> Fsm,
    ) -> Result<Fsm, AdmissionRefusal> {
        self.charge_before(weight(&net))?;
        self.made(op(net))
    }

    pub(crate) fn binary(
        &self,
        left: Fsm,
        right: Fsm,
        op: impl FnOnce(Fsm, Fsm) -> Fsm,
    ) -> Result<Fsm, AdmissionRefusal> {
        self.charge_before(weight(&left).saturating_add(weight(&right)))?;
        self.made(op(left, right))
    }

    /// Parses a regular expression into a counted net, charging what foma's parser is expected to spend before it runs; `Ok(None)` when it does not compile, `Err` when refused.
    pub(crate) fn regex(
        &self,
        opts: &FomaOptions,
        text: &str,
    ) -> Result<Option<Fsm>, AdmissionRefusal> {
        self.charge_before(regex_units(text))?;
        match fsm_parse_regex(opts, text, None, None) {
            Some(net) => self.made(net).map(Some),
            None => Ok(None),
        }
    }

    pub(crate) fn symbol(&self, text: &str) -> Result<Fsm, AdmissionRefusal> {
        self.made(fsm_symbol(text))
    }

    pub(crate) fn union(
        &self,
        opts: &FomaOptions,
        left: Fsm,
        right: Fsm,
    ) -> Result<Fsm, AdmissionRefusal> {
        self.binary(left, right, |l, r| fsm_union(opts, l, r))
    }

    pub(crate) fn intersect(
        &self,
        opts: &FomaOptions,
        left: Fsm,
        right: Fsm,
    ) -> Result<Fsm, AdmissionRefusal> {
        self.binary(left, right, |l, r| fsm_intersect(opts, l, r))
    }

    pub(crate) fn compose(
        &self,
        opts: &FomaOptions,
        left: Fsm,
        right: Fsm,
    ) -> Result<Fsm, AdmissionRefusal> {
        self.binary(left, right, |l, r| fsm_compose(opts, l, r))
    }

    #[cfg(test)]
    pub(crate) fn star(&self, opts: &FomaOptions, net: Fsm) -> Result<Fsm, AdmissionRefusal> {
        self.unary(net, |n| fsm_kleene_star(opts, n))
    }

    pub(crate) fn reverse(&self, net: Fsm) -> Result<Fsm, AdmissionRefusal> {
        self.unary(net, fsm_reverse)
    }

    /// `net` with `ignored` allowed between any two of its symbols.
    pub(crate) fn ignore(
        &self,
        opts: &FomaOptions,
        net: Fsm,
        ignored: Fsm,
    ) -> Result<Fsm, AdmissionRefusal> {
        self.binary(net, ignored, |n, i| fsm_ignore(opts, n, i, OP_IGNORE_ALL))
    }

    /// Minimization, counting the determinized net it works on, which can be far larger than the net it starts from or ends with.
    ///
    /// The determinized net is held in the compact tables of [`subset`], not as a foma net.
    pub(crate) fn minimize(
        &self,
        opts: &FomaOptions,
        mut net: Fsm,
    ) -> Result<Fsm, AdmissionRefusal> {
        self.charge_before(weight(&net))?;
        let min = if net.is_deterministic == Tern::Yes {
            fsm_minimize(opts, net)
        } else if opts.minimal {
            fsm_count(&mut net);
            subset::minimize(self, net)?
        } else {
            let mut determinized = fsm_determinize(net);
            fsm_count(&mut determinized);
            self.charge_made(weight(&determinized))?;
            fsm_minimize(opts, determinized)
        };
        self.made(min)
    }

    /// Whether two nets accept the same strings; `Err` once the build is refused.
    #[cfg(test)]
    pub(crate) fn equivalent(
        &self,
        opts: &FomaOptions,
        left: &Fsm,
        right: &Fsm,
    ) -> Result<bool, AdmissionRefusal> {
        self.charge_before(weight(left).saturating_add(weight(right)))?;
        Ok(fsm_equivalent(opts, left.clone(), right.clone()))
    }
}
