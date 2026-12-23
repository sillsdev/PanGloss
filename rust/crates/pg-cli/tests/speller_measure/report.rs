use std::path::{Path, PathBuf};
use std::process::Command;

use super::config::{counts_info, edit_shares_info, Config, CountsCfg, Part, DEFAULT_WEIGHTS};
use super::typos::{is_gradation_tag, is_vowel_tag, Stream, SOUND_NEIGHBOUR_SOURCES};
use super::{
    percentile, GrammarRow, MixedTiers, PerTypo, Tier, BUDGET_E1_MS, BUDGET_E2_MS, MAX_SUGGESTIONS,
};

pub(super) fn load_one_minute() -> String {
    std::fs::read_to_string("/proc/loadavg")
        .ok()
        .and_then(|l| l.split_whitespace().next().map(str::to_string))
        .unwrap_or_else(|| "n/a".to_string())
}

/// Mean 1-based rank of the target over the requests that returned it, `-` when none did.
fn mean_rank(t: &Tier) -> String {
    if t.ranked == 0 {
        "-".to_string()
    } else {
        format!("{:.2}", t.rank_sum as f64 / t.ranked as f64)
    }
}

pub(super) fn pct(a: usize, b: usize) -> String {
    format!(
        "{:.1}%",
        if b == 0 {
            0.0
        } else {
            100.0 * a as f64 / b as f64
        }
    )
}

fn main_commit() -> String {
    let git = |args: &[&str]| {
        Command::new("git")
            .args(args)
            .current_dir(env!("CARGO_MANIFEST_DIR"))
            .output()
            .ok()
            .filter(|o| o.status.success())
            .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
    };
    git(&["merge-base", "HEAD", "origin/main"])
        .and_then(|base| git(&["rev-parse", "--short=9", &base]))
        .unwrap_or_else(|| "unknown".to_string())
}

/// What marks a row that is not the main run.
fn arm_label(r: &GrammarRow) -> String {
    let arm = match (&r.table, &r.counts, r.baseline) {
        (Some(source), Some(weights), _) => format!(" [table {source}, counts, {weights}]"),
        (Some(source), None, _) => format!(" [table {source}]"),
        (None, Some(weights), _) => format!(" [counts, {weights}]"),
        (None, None, true) => " [phonetic: false]".to_string(),
        (None, None, false) => String::new(),
    };
    if r.population.is_empty() {
        arm
    } else {
        format!("{arm} ({} words)", r.population)
    }
}

/// One row of paired differences: the typos both arms answered, the mean top-1 difference with its 95% interval, each arm's top-1 standard error, top-5 typos gained and lost, and the p50 change; judged only when neither arm stopped on the deadline or the work cap for 2% or more of its requests.
fn paired_row(name: &str, stream: &str, edits: &str, a: &Tier, b: &Tier) -> String {
    let by_index: std::collections::HashMap<usize, &PerTypo> =
        a.per_typo.iter().map(|t| (t.0, t)).collect();
    let pairs: Vec<(&PerTypo, &PerTypo)> = b
        .per_typo
        .iter()
        .filter_map(|t| by_index.get(&t.0).map(|u| (*u, t)))
        .collect();
    let n = pairs.len() as f64;
    if pairs.is_empty() {
        return format!("| {name} | {stream} | {edits} | 0 | | | | | | | | no |\n");
    }
    let diffs: Vec<f64> = pairs
        .iter()
        .map(|(x, y)| 100.0 * (f64::from(u8::from(y.1)) - f64::from(u8::from(x.1))))
        .collect();
    let mean = diffs.iter().sum::<f64>() / n;
    let var = diffs.iter().map(|d| (d - mean).powi(2)).sum::<f64>() / (n - 1.0).max(1.0);
    let half = 1.96 * (var / n).sqrt();
    let se = |hits: usize, count: usize| {
        let p = hits as f64 / count.max(1) as f64;
        100.0 * (p * (1.0 - p) / count.max(1) as f64).sqrt()
    };
    let gained = pairs.iter().filter(|(x, y)| !x.2 && y.2).count();
    let lost = pairs.iter().filter(|(x, y)| x.2 && !y.2).count();
    let p50 = |t: &Tier| {
        let mut v: Vec<f64> = t.per_typo.iter().map(|t| t.3).collect();
        v.sort_by(|a, b| a.partial_cmp(b).unwrap());
        percentile(&v, 0.5)
    };
    let (p50a, p50b) = (p50(a), p50(b));
    let judged = is_judged(a, b);
    let per = |sum: u64, t: &Tier| sum / t.n.max(1) as u64;
    let tried = format!(
        "{} / {}, verified {} / {}",
        per(a.tried, a),
        per(b.tried, b),
        per(a.verified, a),
        per(b.verified, b)
    );
    format!(
        "| {name} | {stream} | {edits} | {} | {mean:+.1} ({:+.1} to {:+.1}) | {:.1} / {:.1} | {gained} / {lost} | {:+.1}% | {} / {} | {} | {} | {} |\n",
        pairs.len(),
        mean - half,
        mean + half,
        se(a.top1, a.n),
        se(b.top1, b.n),
        100.0 * (p50b - p50a) / p50a,
        pct(a.deadline + a.work_cap, a.n),
        pct(b.deadline + b.work_cap, b.n),
        b.made / b.n.max(1) as u64,
        tried,
        if judged { "yes" } else { "no" },
    )
}

/// All tier slices recorded for a row: standard E1/E2, plus mixed overall and E1/E2-at-max2 when `SPELLER_MEASURE_MIXED=1`.
fn row_tiers(r: &GrammarRow) -> Vec<(String, &Tier, f64)> {
    let mut out = vec![
        ("1".to_string(), &r.e1, BUDGET_E1_MS),
        ("2".to_string(), &r.e2, BUDGET_E2_MS),
    ];
    if let Some(m) = &r.mixed {
        out.push((m.overall_label(), &m.overall, BUDGET_E2_MS));
        out.push(("E1-at-max2".to_string(), &m.e1_at_max2, BUDGET_E2_MS));
        out.push(("E2-at-max2".to_string(), &m.e2_at_max2, BUDGET_E2_MS));
    }
    out
}

/// Matching `(label, base_tier, test_tier)` tuples across two paired arms.
fn paired_tier_pairs<'a>(
    a: &'a GrammarRow,
    b: &'a GrammarRow,
) -> Vec<(String, &'a Tier, &'a Tier)> {
    let mut out = vec![
        ("1".to_string(), &a.e1, &b.e1),
        ("2".to_string(), &a.e2, &b.e2),
    ];
    if let (Some(am), Some(bm)) = (&a.mixed, &b.mixed) {
        out.push((bm.overall_label(), &am.overall, &bm.overall));
        out.push(("E1-at-max2".to_string(), &am.e1_at_max2, &bm.e1_at_max2));
        out.push(("E2-at-max2".to_string(), &am.e2_at_max2, &bm.e2_at_max2));
    }
    out
}

/// For each run with a table, its numbers beside the same grammar, stream and edits without one: top-1, top-5, p50 and the deadline rate of both arms, which the arms measured request by request.
fn table_comparison(rows: &[GrammarRow]) -> String {
    let mut out = String::new();
    for with in rows
        .iter()
        .filter(|r| r.table.is_some() && r.counts.is_none())
    {
        let Some(without) = rows.iter().find(|r| {
            r.name == with.name
                && r.stream == with.stream
                && r.population == with.population
                && r.table.is_none()
                && r.counts.is_none()
                && !r.baseline
        }) else {
            continue;
        };
        for (label, a, b) in paired_tier_pairs(without, with) {
            if a.n == 0 && b.n == 0 {
                continue;
            }
            let p50 = |t: &Tier| percentile(&t.latencies_ms, 0.5);
            let (p50a, p50b) = (p50(a), p50(b));
            out += &format!(
                "| {} | {} | {} | {} | {} | {} | {} | {} | {:.0} | {:.0} | {:+.1}% | {} | {} |\n",
                with.name,
                with.stream.label(),
                label,
                b.n,
                pct(a.top1, a.n),
                pct(b.top1, b.n),
                pct(a.top5, a.n),
                pct(b.top5, b.n),
                p50a,
                p50b,
                100.0 * (p50b - p50a) / p50a,
                pct(a.deadline, a.n),
                pct(b.deadline, b.n),
            );
        }
    }
    if out.is_empty() {
        return out;
    }
    out += "\n### Paired differences, with table minus without\n\n| grammar | stream | edits | paired typos | top-1 diff pts (95% CI) | top-1 SE of each arm | top-5 gained / lost | p50 change | stopped on deadline or work cap (without / with) | edits made per request (with) | tried per request (without / with) | judged |\n|---|---|---|---|---|---|---|---|---|---|---|---|\n";
    for with in rows
        .iter()
        .filter(|r| r.table.is_some() && r.counts.is_none())
    {
        let Some(without) = rows.iter().find(|r| {
            r.name == with.name
                && r.stream == with.stream
                && r.population == with.population
                && r.table.is_none()
                && r.counts.is_none()
                && !r.baseline
        }) else {
            continue;
        };
        for (label, a, b) in paired_tier_pairs(without, with) {
            if a.n == 0 && b.n == 0 {
                continue;
            }
            out += &paired_row(
                &format!("{} {}", with.name, with.table.as_deref().unwrap_or("")),
                &with.stream.label(),
                &label,
                a,
                b,
            );
        }
    }
    format!(
        "\n## Keyboard cost table against none\n\nEach typo was asked of every arm back to back, in rotating order, each arm in its own `serve` session (a shared session lets the arm that asks first pay for every verification and the rest read them from the verdict cache), once without a `costTable` and once with the table of the layout the `keyboard` stream types on (QWERTY: en-windows; AZERTY: fr-windows; Northern Sami: se-windows; no table for Tamil99). Judge a row only when both deadline rates are about 0%: a search the deadline cut short loses candidates in a load-dependent way.\n\n| grammar | stream | edits | typos | top-1 without | top-1 with | top-5 without | top-5 with | p50 ms without | p50 ms with | p50 change | deadline without | deadline with |\n|---|---|---|---|---|---|---|---|---|---|---|---|---|\n{out}"
    )
}

/// Hits of one arm per typo index: `(top-1, top-5)`.
fn hits(t: &Tier) -> std::collections::HashMap<usize, (bool, bool)> {
    t.per_typo.iter().map(|p| (p.0, (p.1, p.2))).collect()
}

/// A paired comparison of one hit measure over the typos both arms answered: how many got better, how many worse, the mean difference in points with its 95% interval (normal, from the paired differences), and the smallest true difference this sample could show at 95% confidence and 80% power, `(1.96 + 0.84) * sqrt(discordant share / n)`.
pub(super) fn paired_counts(a: &[bool], b: &[bool]) -> (usize, usize, f64, f64, f64, f64) {
    let n = a.len() as f64;
    let better = a.iter().zip(b).filter(|(x, y)| !**x && **y).count();
    let worse = a.iter().zip(b).filter(|(x, y)| **x && !**y).count();
    let mean = 100.0 * (better as f64 - worse as f64) / n.max(1.0);
    // Variance of the paired difference: E[d^2] - mean^2, with d in {-1, 0, 1}.
    let var = ((better + worse) as f64 / n.max(1.0)
        - ((better as f64 - worse as f64) / n.max(1.0)).powi(2))
        * n
        / (n - 1.0).max(1.0);
    let half = 196.0 * (var / n.max(1.0)).sqrt();
    let mdd = 280.0 * (((better + worse) as f64 / n.max(1.0)) / n.max(1.0)).sqrt();
    (better, worse, mean, mean - half, mean + half, mdd)
}

/// For each counts run, its numbers beside the same grammar, stream, population and edits without counts, both arms asked each typo back to back: top-1 and top-5 as counts and percentages, the paired comparison, requests with no suggestion, and time per request p50 and p95.
fn counts_comparison(rows: &[GrammarRow]) -> String {
    let mut lines = String::new();
    let mut detectable = String::new();
    for with in rows.iter().filter(|r| r.counts.is_some()) {
        let Some(without) = rows.iter().find(|r| {
            r.name == with.name
                && r.stream == with.stream
                && r.population == with.population
                && r.table.is_none()
                && r.counts.is_none()
                && !r.baseline
        }) else {
            continue;
        };
        let stream = format!(
            "{}{}{}",
            with.stream.label(),
            match &with.table {
                Some(source) => format!(" [table {source}, {}]", with.counts.as_deref().unwrap()),
                None => format!(" [{}]", with.counts.as_deref().unwrap()),
            },
            if with.population.is_empty() {
                String::new()
            } else {
                format!(" ({} words)", with.population)
            }
        );
        for (label, a, b) in paired_tier_pairs(without, with) {
            if a.n == 0 && b.n == 0 {
                continue;
            }
            let (ha, hb) = (hits(a), hits(b));
            let mut idx: Vec<usize> = ha.keys().filter(|k| hb.contains_key(k)).copied().collect();
            idx.sort_unstable();
            let n = idx.len();
            let top1 = paired_counts(
                &idx.iter().map(|i| ha[i].0).collect::<Vec<_>>(),
                &idx.iter().map(|i| hb[i].0).collect::<Vec<_>>(),
            );
            let top5 = paired_counts(
                &idx.iter().map(|i| ha[i].1).collect::<Vec<_>>(),
                &idx.iter().map(|i| hb[i].1).collect::<Vec<_>>(),
            );
            let ms = |t: &Tier, p: f64| {
                let mut v: Vec<f64> = t.per_typo.iter().map(|x| x.3).collect();
                v.sort_by(|x, y| x.partial_cmp(y).unwrap());
                percentile(&v, p)
            };
            let cell = |hits: usize, t: &Tier| format!("{hits} ({})", pct(hits, t.n));
            let paired = |p: (usize, usize, f64, f64, f64, f64)| {
                format!(
                    "{} / {} ({:+.1} to {:+.1}), {:+.1}",
                    p.0, p.1, p.3, p.4, p.2
                )
            };
            lines += &format!(
                "| {} | {stream} | {label} | {n} | {} | {} | {} | {} | {} | {} | {} / {} | {:.0} / {:.0} | {:.0} / {:.0} |\n",
                with.name,
                cell(a.top1, a),
                cell(b.top1, b),
                cell(a.top5, a),
                cell(b.top5, b),
                paired(top1),
                paired(top5),
                a.no_answer,
                b.no_answer,
                ms(a, 0.5),
                ms(b, 0.5),
                ms(a, 0.95),
                ms(b, 0.95),
            );
            detectable += &format!(
                "| {} | {stream} | {label} | {n} | {:.1} | {:.1} |\n",
                with.name, top1.5, top5.5
            );
        }
    }
    if lines.is_empty() {
        return String::new();
    }
    format!(
        "\n## Counts against none (#1389)\n\nArm A has no counts and no keyboard cost table. Arm B holds the counts document, any named weights file, and (when `SPELLER_MEASURE_COUNTS_TABLE=1`) the keyboard `costTable`; every other request field is the same. Each typo was asked of every arm back to back, in rotating order, each arm in its own `serve` session started and warmed before the first measured request. `top-1` and `top-5` are counts of typos with the target at rank 1 or in the first 5, with the percentage of that arm's answered typos. In the paired columns the first number is the typos that hit with counts and missed without (better), the second the reverse (worse), then the 95% interval of the mean difference in points (B minus A), then the mean. `no answer` is requests that returned no suggestion. Times are per request.\n\n| grammar | stream | edits | paired typos | A top-1 | B top-1 | A top-5 | B top-5 | top-1 better / worse (95% CI), diff | top-5 better / worse (95% CI), diff | no answer A / B | p50 ms A / B | p95 ms A / B |\n|---|---|---|---|---|---|---|---|---|---|---|---|---|\n{lines}\n### Smallest difference each sample could show\n\nPoints of true top-1 or top-5 difference that a paired sample of this size and this discordance would detect with 95% confidence and 80% power: `2.8 * sqrt(discordant share / n)`.\n\n| grammar | stream | edits | paired typos | top-1 | top-5 |\n|---|---|---|---|---|---|\n{detectable}"
    )
}

/// The one-edit and two-edit shares of the recorded misspellings that were drawn, as a table: figures only. They set the mix of a mixed-tier test of `edit2_offset` (#1384).
fn edit_shares_table() -> String {
    let info = edit_shares_info().lock().unwrap();
    if info.is_empty() {
        return String::new();
    }
    format!(
        "\n## Edit tiers of the recorded misspellings (#1384)\n\nRecorded misspellings drawn for the run, by optimal-string-alignment distance from the correct word.\n\n| grammar | population | recorded | one edit | two edits | three or more |\n|---|---|---|---|---|---|\n{}\n",
        info.join("\n")
    )
}

/// True when neither arm stopped on deadline or work cap for 2% or more of its requests.
fn is_judged(a: &Tier, b: &Tier) -> bool {
    let stopped = |t: &Tier| (t.deadline + t.work_cap) as f64 / t.n.max(1) as f64;
    stopped(a) < 0.02 && stopped(b) < 0.02
}

type PairedStats = (usize, usize, f64, f64, f64, f64);

/// Paired `(top1, top5, count)` over typos answered by both `a` and `b`.
fn paired_tier_stats(a: &Tier, b: &Tier) -> Option<(PairedStats, PairedStats, usize)> {
    if a.n == 0 || b.n == 0 {
        return None;
    }
    let (ha, hb) = (hits(a), hits(b));
    let mut idx: Vec<usize> = ha.keys().filter(|k| hb.contains_key(k)).copied().collect();
    if idx.is_empty() {
        return None;
    }
    idx.sort_unstable();
    let col = |h: &std::collections::HashMap<usize, (bool, bool)>, five: bool| {
        idx.iter()
            .map(|i| if five { h[i].1 } else { h[i].0 })
            .collect::<Vec<_>>()
    };
    let top1 = paired_counts(&col(&ha, false), &col(&hb, false));
    let top5 = paired_counts(&col(&ha, true), &col(&hb, true));
    Some((top1, top5, idx.len()))
}

/// Inputs to the #1384 `edit2_offset` mixed-tier decision rule.
pub(super) struct MixedVerdictInput {
    pub(super) e1_top1_mean: f64,
    pub(super) e1_top1_mdd: f64,
    pub(super) e2_top1_mean: f64,
    pub(super) e2_top1_ci_lo: f64,
    pub(super) e2_top1_mdd: f64,
    pub(super) overall_top5_mean: f64,
    pub(super) overall_top5_mdd: f64,
    pub(super) judged: bool,
}

fn split_label(part: Part) -> &'static str {
    if part == Part::Report {
        "report"
    } else {
        "tune"
    }
}

/// Evaluates the #1384 mixed rule: accept a low `edit2_offset` only when `< 2%` stopped on deadline/work-cap, `E2-at-max2` top-1 rises by >= 1 MDD (CI > 0), `E1-at-max2` top-1 falls by < its MDD, and overall top-5 does not fall by > its MDD.
pub(super) fn evaluate_mixed_verdict(
    part: Part,
    input: MixedVerdictInput,
) -> (&'static str, &'static str) {
    let split = split_label(part);
    if !input.judged {
        return (split, "INCONCLUSIVE (deadline/work cap >= 2%)");
    }
    let e1_regressed = input.e1_top1_mean < 0.0 && -input.e1_top1_mean >= input.e1_top1_mdd;
    if e1_regressed {
        return (
            split,
            if part == Part::Report {
                "VERDICT HOLD (E1-at-max2 regression >= MDD)"
            } else {
                "rejected (E1-at-max2 regression >= MDD)"
            },
        );
    }
    let e2_rises = input.e2_top1_mean > 0.0
        && input.e2_top1_ci_lo > 0.0
        && input.e2_top1_mean >= input.e2_top1_mdd;
    if !e2_rises {
        return (
            split,
            if part == Part::Report {
                "VERDICT HOLD (no E2 gain of one MDD)"
            } else {
                "no E2 gain of one MDD"
            },
        );
    }
    let top5_ok = input.overall_top5_mean >= -input.overall_top5_mdd;
    if !top5_ok {
        return (
            split,
            if part == Part::Report {
                "VERDICT HOLD (overall top-5 loss > MDD)"
            } else {
                "rejected (overall top-5 loss > MDD)"
            },
        );
    }
    (
        split,
        if part == Part::Report {
            "VERDICT SHIP"
        } else {
            "candidate (decide on report)"
        },
    )
}

/// Aggregated mixed-tier verdict table applying the `design-1384.md` `edit2_offset` rule across `(overall, E1-at-max2, E2-at-max2)`.
fn mixed_verdicts(rows: &[GrammarRow], part: Part) -> String {
    let mut out = String::new();
    let cell = |p: PairedStats| format!("{:+.1} [{:.1}]", p.2, p.5);
    let stopped_pct = |t: &Tier| 100.0 * (t.deadline + t.work_cap) as f64 / t.n.max(1) as f64;
    let max_stopped = |m: &MixedTiers| {
        stopped_pct(&m.overall)
            .max(stopped_pct(&m.e1_at_max2))
            .max(stopped_pct(&m.e2_at_max2))
    };
    for with in rows
        .iter()
        .filter(|r| r.counts.as_deref().is_some_and(|c| c != DEFAULT_WEIGHTS))
    {
        let Some(wm) = &with.mixed else {
            continue;
        };
        let Some(base) = rows.iter().find(|r| {
            r.name == with.name
                && r.stream == with.stream
                && r.population == with.population
                && r.table == with.table
                && r.counts.as_deref() == Some(DEFAULT_WEIGHTS)
        }) else {
            continue;
        };
        let Some(bm) = &base.mixed else {
            continue;
        };
        let pop = if with.population.is_empty() {
            String::new()
        } else {
            format!(" ({} words)", with.population)
        };
        let stream = format!("{}{pop}", with.stream.label());
        let arm = with.counts.as_deref().unwrap();
        let max_stop = format!("{:.1}% / {:.1}%", max_stopped(bm), max_stopped(wm));
        let (Some((ov_t1, ov_t5, _)), Some((e1_t1, _, e1_n)), Some((e2_t1, _, e2_n))) = (
            paired_tier_stats(&bm.overall, &wm.overall),
            paired_tier_stats(&bm.e1_at_max2, &wm.e1_at_max2),
            paired_tier_stats(&bm.e2_at_max2, &wm.e2_at_max2),
        ) else {
            out += &format!(
                "| {} | {stream} | {arm} | {} / {} | - | - | - | {max_stop} | {} | INCONCLUSIVE (missing E1 or E2 paired typos) |\n",
                with.name,
                bm.e1_at_max2.n,
                bm.e2_at_max2.n,
                split_label(part),
            );
            continue;
        };
        let judged = is_judged(&bm.overall, &wm.overall)
            && is_judged(&bm.e1_at_max2, &wm.e1_at_max2)
            && is_judged(&bm.e2_at_max2, &wm.e2_at_max2);
        let (decision, verdict_text) = evaluate_mixed_verdict(
            part,
            MixedVerdictInput {
                e1_top1_mean: e1_t1.2,
                e1_top1_mdd: e1_t1.5,
                e2_top1_mean: e2_t1.2,
                e2_top1_ci_lo: e2_t1.3,
                e2_top1_mdd: e2_t1.5,
                overall_top5_mean: ov_t5.2,
                overall_top5_mdd: ov_t5.5,
                judged,
            },
        );
        out += &format!(
            "| {} | {stream} | {arm} | {e1_n} / {e2_n} | {} | {} | {} | {max_stop} | {decision} | {verdict_text} |\n",
            with.name,
            cell(ov_t1),
            cell(e1_t1),
            cell(e2_t1),
        );
    }
    if out.is_empty() {
        return out;
    }
    format!(
        "\n### Mixed-tier edit2_offset verdicts (#1384)\n\nRule: accept only when neither arm stopped on deadline or work cap for 2% or more of requests (overall, E1-at-max2, or E2-at-max2), `E2-at-max2` top-1 rises by >= 1 MDD (95% CI excludes 0), `E1-at-max2` top-1 falls by < its MDD, and overall top-5 is not worse by > 1 MDD.\n\n| grammar | stream | arm | paired typos (E1 / E2) | overall top-1 diff [MDD] | E1-at-max2 top-1 diff [MDD] | E2-at-max2 top-1 diff [MDD] | stopped max (base / arm) | split | verdict |\n|---|---|---|---|---|---|---|---|---|---|\n{out}"
    )
}

/// The per-row weights verdicts (#1384): each weights file against the counts arm with the default weights, same typos, same table.
pub(super) fn weights_verdicts(rows: &[GrammarRow], part: Part) -> String {
    let mut out = String::new();
    let paired_cell = |p: PairedStats| {
        format!(
            "{} / {} ({:+.1} to {:+.1}), {:+.1} [{:.1}]",
            p.0, p.1, p.3, p.4, p.2, p.5
        )
    };
    for with in rows
        .iter()
        .filter(|r| r.counts.as_deref().is_some_and(|c| c != DEFAULT_WEIGHTS))
    {
        let Some(base) = rows.iter().find(|r| {
            r.name == with.name
                && r.stream == with.stream
                && r.population == with.population
                && r.table == with.table
                && r.counts.as_deref() == Some(DEFAULT_WEIGHTS)
        }) else {
            continue;
        };
        for (label, a, b) in paired_tier_pairs(base, with) {
            let Some((top1, top5, n)) = paired_tier_stats(a, b) else {
                continue;
            };
            let mixed_subs_judged = match (&base.mixed, &with.mixed) {
                (Some(bm), Some(wm)) if label == wm.overall_label() => {
                    is_judged(&bm.e1_at_max2, &wm.e1_at_max2)
                        && is_judged(&bm.e2_at_max2, &wm.e2_at_max2)
                }
                _ => true,
            };
            let (decision, verdict) = if is_judged(a, b) && mixed_subs_judged {
                verdict(part, top1.2, top1.3, top1.5, top5.2, top5.5)
            } else {
                (split_label(part), "INCONCLUSIVE (deadline/work cap >= 2%)")
            };
            out += &format!(
                "| {} | {}{} | {label} | {} | {n} | {} | {} | {decision} | {verdict} |\n",
                with.name,
                with.stream.label(),
                if with.population.is_empty() {
                    String::new()
                } else {
                    format!(" ({} words)", with.population)
                },
                with.counts.as_deref().unwrap(),
                paired_cell(top1),
                paired_cell(top5),
            );
        }
    }
    if out.is_empty() {
        return out;
    }
    let mixed = mixed_verdicts(rows, part);
    format!(
        "\n## Weights verdicts (#1384)\n\nPer-row comparison of each weights file against the counts arm with the default weights (same typos, same table). Each paired column gives better / worse, the 95% interval of the mean difference in points, the mean, and the row's smallest detectable difference `[MDD]`. **Rule (per row): a row emits `VERDICT SHIP` only on the report split when neither arm stopped on deadline or work cap for 2% or more of its requests (else `INCONCLUSIVE`), its top-1 gain is at least one MDD (95% paired interval excludes 0), and its top-5 is not worse by more than one top-5 MDD.** On the tune split a row only names a candidate. Cross-cell tie-breaking nearest the default (within one MDD of the best) and the `keyboard` + `real` gate are applied when comparing rows in the sweep report.\n\n| grammar | stream | edits | arm | paired typos | top-1 better / worse (95% CI), diff [MDD] | top-5 better / worse (95% CI), diff [MDD] | split | verdict |\n|---|---|---|---|---|---|---|---|---|\n{out}{mixed}"
    )
}

/// The verdict of one row: the split it was read on, and ship/hold on report or candidate/no-gain on tune.
pub(super) fn verdict(
    part: Part,
    top1: f64,
    ci_lo1: f64,
    mdd1: f64,
    top5: f64,
    mdd5: f64,
) -> (&'static str, &'static str) {
    let clears = top1 > 0.0 && ci_lo1 > 0.0 && top1 >= mdd1 && top5 >= -mdd5;
    match (part, clears) {
        (Part::Report, true) => ("report", "VERDICT SHIP"),
        (Part::Report, false) => ("report", "VERDICT HOLD"),
        (Part::Tune, true) => ("tune", "candidate (decide on report)"),
        (Part::Tune, false) => ("tune", "no gain of one MDD"),
    }
}

/// The split figures the counts runs recorded, as a table: figures only.
fn counts_header(cfg: &CountsCfg) -> String {
    let info = counts_info().lock().unwrap();
    if info.is_empty() {
        return String::new();
    }
    format!(
        "\n## Split behind the counts runs (#1389)\n\nEvery word type of the language's list has its tokens dealt to training or held out by a seed and the word alone; typo targets are drawn from held-out words only, `unseen` when no token of the word is in training and `seen` when some are. Held-out types are dealt to a tuning part or the report part; the targets of this run are from the part named. Seed {}, {}% of tokens held out, {}% of held-out types in the tuning part.\n\n| grammar | training tokens | training types / held-out types | held-out tokens | targets from | held-out types in tune part / report part | accepted targets |\n|---|---|---|---|---|---|---|\n{}\n",
        cfg.split_seed,
        cfg.held_out_pct,
        cfg.tune_pct,
        info.join("\n")
    )
}

/// Dedicated mixed-tier summary table showing overall, `E1-at-max2`, and `E2-at-max2` top-1, top-5, count, and deadline/work-cap rates (#1384).
fn mixed_breakdown(rows: &[GrammarRow], stream_label: &dyn Fn(&GrammarRow) -> String) -> String {
    let mut out = String::new();
    for r in rows {
        let Some(m) = &r.mixed else {
            continue;
        };
        for (label, t) in [
            (m.overall_label(), &m.overall),
            ("E1-at-max2".to_string(), &m.e1_at_max2),
            ("E2-at-max2".to_string(), &m.e2_at_max2),
        ] {
            let p50 = percentile(&t.latencies_ms, 0.5);
            out += &format!(
                "| {} | {} | {label} | {} | {} | {} | {:.0} | {} | {} | {} |\n",
                r.name,
                stream_label(r),
                t.n,
                pct(t.top1, t.n),
                pct(t.top5, t.n),
                p50,
                pct(t.deadline, t.n),
                pct(t.work_cap, t.n),
                pct(t.deadline + t.work_cap, t.n),
            );
        }
    }
    if out.is_empty() {
        return out;
    }
    format!(
        "\n## Mixed-tier breakdown (#1384)\n\nMixed 1-edit and 2-edit targets where every request asks `maxEdits=2`, broken down into overall, `E1-at-max2`, and `E2-at-max2`.\n\n| grammar | stream | edits | typos | top-1 | top-5 | p50 ms | deadline | work cap | deadline/work cap |\n|---|---|---|---|---|---|---|---|---|---|\n{out}"
    )
}

pub(super) fn render(rows: &[GrammarRow], cfg: &Config) -> String {
    let cores = std::thread::available_parallelism().map_or(0, |n| n.get());
    let mut out = format!(
        "# Speller measurement (#1059)\n\nTimed with a {profile} build; only a release build is judged against a budget. Counts and timings only; no word forms. Measured on the PanGloss main commit `{}` (this branch's merge base). Grammars are measured one at a time against `pangloss serve` defaults, on a {cores}-core host that was not idle: the `load` column is the 1-minute load average when that grammar started and finished, and absolute ms are inflated by it. Seed {}, request timeout {} ms, at most {MAX_SUGGESTIONS} suggestions, one warm-up request per grammar so the screen is built, uniform typo weights except the `keyboard` stream. An edit is one unit, a base letter with its marks (a Tamil consonant with its pulli is one unit), and the distance is counted over units (#1351). `mean rank` is the mean 1-based rank of the target over the requests that returned it.\n\n- Streams: `keyboard` slips a key for a neighbour on a hand-written QWERTY, AZERTY, Tamil99 or Northern Sami (`se`) adjacency fixture (Tamil99 for a `tam` grammar, `se` for `sme`, else QWERTY, or `SPELLER_MEASURE_KEYBOARD`), written independently of any cost-table builder (Tamil99 slips cover consonants, vowels, the vowel signs ா ி ீ ு ூ ெ ே ை and the length mark ௗ, which with them also stand for the two-part vowels ொ ோ ௌ, each an NFD pair of units); `uniform` is the control; `own-pairs` swaps by the grammar's own phonetic pairs (a coverage ceiling); `phonetic` swaps by a test-only table of sound neighbours whose digraph and doubled-vowel rows (sh, ch, ph, th, kh, ng, aa, ee, oo) overlap the grammar's multigraph and geminate pair sources and whose sources are: {SOUND_NEIGHBOUR_SOURCES}; `mixed` is a phonetic swap, half the time plus a uniform edit; `real` replays recorded North Sami misspellings and runs only on a grammar tagged `sme`. A multigraph swap is two character edits, so at edits 1 the `phonetic`, `own-pairs` and `mixed` rows hold only single-character swaps. `no swap` counts words the stream had no applicable change for (no typo made); it is the part of the sample that did not shrink silently.\n- `deadline`: the search stopped on the request timeout. `more behind`: it stopped incomplete for another reason, in practice a full suggestion list with more candidates behind it. A search that neither stopped is complete.\n- `screen rejection` is screened-out over candidates reached before the search stopped, including case and diacritic candidates; on a search the deadline cut short it describes the cheap prefix of the candidate order.\n- `budget p50` compares the p50 with the #919 budget (E1 0.3 s, E2 1 s); with the timeout above the budget, a deadline-bound search is distinguishable from a slow one.\n\n",
        main_commit(), cfg.seed, cfg.timeout_ms,
        profile = if cfg!(debug_assertions) { "dev" } else { "release" }
    );
    out += "| grammar | stream | edits | accepted words (corpus/stem) | typos | no swap | top-1 | top-5 | mean rank | p50 ms | p99 ms | deadline | more behind | skipped | screen used | screen unavailable | screen refused | screen rejection | budget p50 | load |\n|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|\n";
    let stream_label = |r: &GrammarRow| format!("{}{}", r.stream.label(), arm_label(r));
    for r in rows {
        for (label, t, budget) in row_tiers(r) {
            let p50 = percentile(&t.latencies_ms, 0.5);
            out += &format!(
                "| {} | {} | {} | {} ({}/{}) | {} | {} | {} | {} | {} | {:.0} | {:.0} | {} | {} | {} | {}/{} | {} | {} | {} | {} (<= {:.0}) | {} to {} |\n",
                r.name, stream_label(r), label, r.accepted_corpus + r.accepted_stem, r.accepted_corpus, r.accepted_stem, t.n, t.no_swap,
                pct(t.top1, t.n), pct(t.top5, t.n), mean_rank(t), p50, percentile(&t.latencies_ms, 0.99),
                pct(t.deadline, t.n), pct(t.more_behind, t.n), t.skipped, t.screen_used, t.n, t.unavailable_at.len(), t.screen_refused,
                pct(t.screened_out as usize, t.tried as usize),
                if cfg!(debug_assertions) { "not judged" } else if p50 <= budget { "pass" } else { "miss" }, budget, r.load_start, r.load_end
            );
        }
    }
    out += "\n## Tier counters and the tier that found the word\n\nPer request totals: candidates tried, screened out, verified (from the suggest reply); `found by` counts top-5 hits by the kind and edits of the suggestion that matched.\n\n| grammar | stream | edits | tried | screened out | verified | found by |\n|---|---|---|---|---|---|---|\n";
    for r in rows {
        for (label, t, _) in row_tiers(r) {
            let found: Vec<String> = t.found_by.iter().map(|(k, n)| format!("{k} {n}")).collect();
            out += &format!(
                "| {} | {} | {label} | {} | {} | {} | {} |\n",
                r.name,
                stream_label(r),
                t.tried,
                t.screened_out,
                t.verified,
                found.join(", ")
            );
        }
    }
    for r in rows.iter().filter(|r| r.stream == Stream::Real) {
        out += &format!("\n## Real misspellings by error group: {}{}\n\nGradation is consonant gradation (kpt/gbd and double-consonant tags); vowel substitution is the `_vowel` tags. Both are also in the per-tag table below.\n\n| edits | group | typos | top-1 | top-5 |\n|---|---|---|---|---|\n", r.name, arm_label(r));
        for (label, t) in [("1", &r.e1), ("2", &r.e2)] {
            for (group, test) in [
                ("gradation", is_gradation_tag as fn(&str) -> bool),
                ("vowel substitution", is_vowel_tag as fn(&str) -> bool),
            ] {
                let mut c = [0usize; 3];
                for (_, v) in t.by_tag.iter().filter(|(k, _)| test(k)) {
                    c.iter_mut().zip(v).for_each(|(a, b)| *a += b);
                }
                out += &format!(
                    "| {label} | {group} | {} | {} | {} |\n",
                    c[0],
                    pct(c[1], c[0]),
                    pct(c[2], c[0])
                );
            }
        }
        out += &format!("\n## Real misspellings by error tag: {}{}\n\n| edits | tag | typos | top-1 | top-5 |\n|---|---|---|---|---|\n", r.name, arm_label(r));
        for (label, t) in [("1", &r.e1), ("2", &r.e2)] {
            for (tag, [n, top1, top5]) in &t.by_tag {
                out += &format!(
                    "| {label} | {tag} | {n} | {} | {} |\n",
                    pct(*top1, *n),
                    pct(*top5, *n)
                );
            }
        }
    }
    out += &mixed_breakdown(rows, &stream_label);
    out += &table_comparison(rows);
    out += &counts_comparison(rows);
    out += &weights_verdicts(rows, cfg.counts.part);
    out += &edit_shares_table();
    out += &counts_header(&cfg.counts);
    out
}

pub(super) fn out_dir() -> PathBuf {
    std::env::var("SPELLER_MEASURE_OUT")
        .map(PathBuf::from)
        .unwrap_or_else(|_| {
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../receipts/speller-measure")
        })
}

/// The gate: after the warm-up request the screen backed every request of the grammar, no request went unanswered, and the screen rejected candidates at both edit distances.
pub(super) fn screen_works(r: &GrammarRow, edit_one: bool, edit_two: bool) -> bool {
    if r.stream != Stream::Uniform {
        return true;
    }
    let mixed = r.mixed.as_ref().map(|m| (&m.overall, true));
    [(&r.e1, edit_one), (&r.e2, edit_two)]
        .into_iter()
        .chain(mixed)
        .filter(|(_, run)| *run)
        .map(|(t, _)| t)
        .all(|t| {
            t.n > 0
                && t.skipped == 0
                && t.screen_used == t.n
                && t.screen_refused == 0
                && t.unavailable_at.is_empty()
                && t.screened_out > 0
        })
}
