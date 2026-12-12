use crate::{
    Comparison, Direction, RunFacts, ShiftVerdict, Tier, TrialMetric, Violation, checks, stats,
};
use plectrum_model::report::{Cycle, Report, Verdict};
use serde::Serialize;
use std::collections::{BTreeMap, BTreeSet};

#[derive(Serialize)]
pub struct TrialStats {
    pub baseline_trials: usize,
    pub candidate_trials: usize,
    pub min_trials: usize,
    pub paired_by_trial_id: bool,
    pub metrics: BTreeMap<String, TrialMetric>,
}

type Clusters<'a> = BTreeMap<&'a str, Vec<&'a RunFacts>>;

fn cluster<'a>(runs: &[&'a RunFacts]) -> Clusters<'a> {
    let mut trials = Clusters::new();
    for run in runs {
        trials.entry(&run.report.trial_id).or_default().push(run);
    }
    trials
}

fn complete(c: &Cycle) -> bool {
    c.status != Verdict::Inconclusive
        && c.command.missing == 0
        && c.command.status != Verdict::Inconclusive
        && c.cross_chain
            .iter()
            .all(|r| r.status != Verdict::Inconclusive)
}

// Pool cycles first, including split recordings of the same trial. Never give
// a long recording more votes in the between-trial comparison.
fn summaries<'a>(trials: &Clusters<'a>) -> BTreeMap<String, BTreeMap<&'a str, f64>> {
    let mut by_metric = BTreeMap::new();
    for (&id, runs) in trials {
        let mut samples: BTreeMap<String, Vec<f64>> = BTreeMap::new();
        let (mut pass, mut evaluable) = (0, 0);
        for run in runs {
            pass += run.report.summary.pass;
            evaluable += run.report.summary.evaluable;
            for c in run.report.cycles.iter().filter(|c| complete(c)) {
                for (name, v) in run.metrics(c) {
                    // Absolute aperture is not an error and has no preferred direction.
                    if name != "closure_final_mm"
                        && let Some(v) = v
                    {
                        samples.entry(name).or_default().push(v);
                    }
                }
                for timing in &c.cross_chain {
                    if let Some(margin) = timing.measured_margin_ms {
                        samples
                            .entry(format!("cross_chain_margin_ms::{}", timing.name))
                            .or_default()
                            .push(margin);
                    }
                }
            }
        }
        if evaluable > 0 {
            samples.insert(
                "pass_rate_pct".into(),
                vec![pass as f64 / evaluable as f64 * 100.],
            );
        }
        for (name, mut values) in samples {
            by_metric
                .entry(name)
                .or_insert_with(BTreeMap::new)
                .insert(id, stats::median(&mut values));
        }
    }
    by_metric
}

fn compare_metrics(a: &Clusters, b: &Clusters, min_trials: usize) -> TrialStats {
    let paired = a.keys().eq(b.keys());
    let left = summaries(a);
    let right = summaries(b);
    let mut metrics = BTreeMap::new();
    let empty = BTreeMap::new();
    for name in left.keys().chain(right.keys()).collect::<BTreeSet<_>>() {
        let x = left.get(name).unwrap_or(&empty);
        let y = right.get(name).unwrap_or(&empty);
        let direction = if name == "pass_rate_pct" || name.starts_with("cross_chain_margin_ms::") {
            Direction::HigherIsBetter
        } else {
            Direction::LowerIsBetter
        };
        metrics.insert(
            name.clone(),
            stats::metric(x, y, direction, paired, min_trials),
        );
    }
    TrialStats {
        baseline_trials: a.len(),
        candidate_trials: b.len(),
        min_trials,
        paired_by_trial_id: paired,
        metrics,
    }
}

// Pool numerators and denominators within each cluster, then weight trials equally.
fn mean_rate(trials: &Clusters, counts: impl Fn(&Report) -> (f64, f64)) -> f64 {
    let mut rates = Vec::with_capacity(trials.len());
    for runs in trials.values() {
        let (mut count, mut total) = (0., 0.);
        for run in runs {
            let (n, d) = counts(&run.report);
            count += n;
            total += d;
        }
        rates.push(if total > 0. { count / total } else { 0. });
    }
    // Equal distributions in a different trial order must compare equal.
    rates.sort_unstable_by(f64::total_cmp);
    let mut mean = 0.;
    for (i, rate) in rates.into_iter().enumerate() {
        mean += (rate - mean) / (i + 1) as f64;
    }
    mean
}

fn coverage(a: &Clusters, b: &Clusters, reference: &Report) -> Vec<String> {
    let mut issues = Vec::new();
    for run in b.values().flatten() {
        let r = &run.report;
        if r.capture_complete == Some(false) {
            issues.push(format!("candidate {}: capture_complete=false", r.run_id));
        }
        if r.container_truncated {
            issues.push(format!("candidate {}: container_truncated", r.run_id));
        }
    }
    let evaluable = |r: &Report| (r.summary.evaluable as f64, r.cycles.len() as f64);
    let (x, y) = (mean_rate(a, evaluable), mean_rate(b, evaluable));
    if y < x {
        issues.push(format!("evaluable rate: {x} -> {y}"));
    }
    for name in reference.coverage.streams.keys() {
        for field in ["match_rate", "seq_gaps", "late", "evicted"] {
            let counts = |r: &Report| {
                let s = &r.coverage.streams[name];
                let n = s.samples as f64;
                match field {
                    "match_rate" => (s.matched as f64, r.coverage.targets as f64),
                    "seq_gaps" => (s.seq_gaps as f64, n + s.seq_gaps as f64),
                    "late" => (s.late as f64, n),
                    _ => (s.evicted as f64, n),
                }
            };
            let (x, y) = (mean_rate(a, counts), mean_rate(b, counts));
            let degraded = if field == "match_rate" { y < x } else { y > x };
            if degraded {
                issues.push(format!("{name}: {field} {x} -> {y}"));
            }
        }
    }
    issues
}

fn new_types(left: &[&RunFacts], right: &[&RunFacts]) -> Vec<Violation> {
    let mut known = BTreeSet::new();
    let mut novel = Vec::new();
    for (runs, candidate) in [(left, false), (right, true)] {
        for run in runs {
            for v in checks::violations(&run.report) {
                if known.insert((v.stage.clone(), v.code, v.channel, v.rule.clone())) && candidate {
                    novel.push(v);
                }
            }
        }
    }
    novel
}

impl Comparison {
    pub(super) fn evaluate_trials(&mut self, min_trials: usize) {
        let [(_, left), (_, right)] = self.runs();
        let single = left.len() == 1 && right.len() == 1;
        let mut reasons = Vec::new();
        for (side, runs, offset) in [("baseline", &left[1..], 2), ("candidate", &right[..], 1)] {
            for (i, run) in runs.iter().enumerate() {
                for reason in checks::experimental(&self.baseline, run) {
                    reasons.push(if single {
                        reason
                    } else {
                        format!("{side} run {} vs baseline run 1: {reason}", i + offset)
                    });
                }
            }
        }
        if !reasons.is_empty() {
            reasons.retain(|r| !self.incomparability_reasons.contains(r));
            self.incomparability_reasons.extend(reasons);
            return;
        }

        let (a, b) = (cluster(&left), cluster(&right));
        let stats = compare_metrics(&a, &b, min_trials);
        let enough = a.len().min(b.len()) >= min_trials;
        let missing = left.iter().chain(&right).any(|r| {
            r.report.capture_complete == Some(false)
                || r.report.container_truncated
                || r.report.cycles.iter().any(|c| !complete(c))
        });
        let novel = new_types(&left, &right);
        let issues = coverage(&a, &b, &self.baseline.report);
        if !enough && !single {
            self.incomparability_reasons = checks::incompatible(&self.baseline, &self.candidate);
            self.coverage_issues = checks::coverage(&self.baseline.report, &self.candidate.report);
        }
        self.tier = Tier::ExperimentalTrialComparison;
        self.attribution_allowed = enough;
        self.new_hard_violations = novel;
        self.coverage_issues.extend(issues);
        self.coverage_degraded = !self.coverage_issues.is_empty();
        if enough {
            self.inconclusive = missing || !stats.metrics.values().any(|m| m.verdict.is_some());
            let worse = stats
                .metrics
                .values()
                .any(|m| m.verdict == Some(ShiftVerdict::Regressed));
            self.regression =
                Some(worse || self.coverage_degraded || !self.new_hard_violations.is_empty());
        } else {
            self.incomparability_reasons.push(format!(
                "insufficient independent trials: baseline N={}, candidate N={} < min_trials={min_trials}",
                stats.baseline_trials,stats.candidate_trials
            ));
        }
        self.trial_stats = Some(stats);
    }
}
