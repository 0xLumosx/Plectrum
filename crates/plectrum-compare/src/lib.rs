//! Stateless comparisons of two runs. Only strict replay can produce attributed deltas.
mod checks;
mod input;
mod render;

use anyhow::{Context, Result};
pub use input::analyze;
use plectrum_model::{
    Task,
    report::{Cycle, Report, Verdict},
};
use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, path::Path};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Tier {
    StrictReplay,
    DescriptiveComparison,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum FailOn {
    Regression,
    CoverageDrop,
    NewHardViolation,
    Inconclusive,
}

#[derive(Serialize)]
pub struct RunFacts {
    #[serde(flatten)]
    pub report: Report,
    pub task: Task,
    pub root_input_sha256: String,
    pub cycle_input_sha256: BTreeMap<String, String>,
    /// Absolute error, distinct from the command's actual closure_final_mm.
    pub closure_final_error_mm: BTreeMap<String, f64>,
    #[serde(skip)]
    stages: BTreeMap<String, [u8; 32]>,
    #[serde(skip)]
    ordered: bool,
    #[serde(skip)]
    geometry: Option<serde_json::Value>,
}

#[derive(Serialize)]
pub struct Comparison {
    pub schema: &'static str,
    pub tier: Tier,
    pub attribution_allowed: bool,
    pub incomparability_reasons: Vec<String>,
    pub baseline: RunFacts,
    pub candidate: RunFacts,
    pub pass_rate_delta_pp: Option<f64>,
    pub common_evaluable: usize,
    pub common_pass_rate_delta_pp: Option<f64>,
    pub paired_cycles: Vec<CycleDelta>,
    pub earliest_differing_stage: Option<String>,
    pub new_hard_violations: Vec<Violation>,
    pub resolved_violations: Vec<Violation>,
    pub coverage_degraded: bool,
    pub coverage_issues: Vec<String>,
    pub inconclusive: bool,
    pub regression: Option<bool>,
    pub fail_on: Option<FailOn>,
    pub gate_failed: bool,
}

#[derive(Clone, Serialize, PartialEq, Eq, PartialOrd, Ord)]
pub struct Violation {
    pub cycle_id: String,
    pub stage: String,
    pub code: &'static str,
    pub channel: usize,
    pub sample_id: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rule: Option<String>,
}

#[derive(Serialize)]
pub struct CycleDelta {
    pub trial_id: String,
    pub cycle_id: String,
    pub baseline_status: Verdict,
    pub candidate_status: Verdict,
    pub transition: String,
    pub metrics: BTreeMap<String, MetricDelta>,
}

#[derive(Serialize)]
pub struct MetricDelta {
    pub baseline: Option<f64>,
    pub candidate: Option<f64>,
    pub delta: Option<f64>,
}

impl RunFacts {
    fn metrics(&self, c: &Cycle) -> BTreeMap<String, Option<f64>> {
        let m = &c.command;
        let mut values = BTreeMap::new();
        for (i, x) in m.max_abs_error.iter().enumerate() {
            let key = if m.max_abs_error.len() == 1 {
                "max_abs_error".into()
            } else {
                format!("max_abs_error[{i}]")
            };
            values.insert(key, Some(*x));
        }
        if self.task == Task::Pinch {
            for (name, value) in [
                ("approach_mae_mm", m.approach_mae_mm),
                ("closure_final_mm", m.closure_final_mm),
                (
                    "closure_final_error_mm",
                    self.closure_final_error_mm.get(&c.cycle_id).copied(),
                ),
                ("hold_peak_to_peak_mm", m.hold_peak_to_peak_mm),
                (
                    "closure_delay",
                    m.closure_delay.as_ref().map(|x| x.delta_ms),
                ),
                (
                    "release_delay",
                    m.release_delay.as_ref().map(|x| x.delta_ms),
                ),
            ] {
                values.insert(name.into(), value);
            }
        }
        values
    }

    fn cycles(&self) -> BTreeMap<&str, &Cycle> {
        self.report
            .cycles
            .iter()
            .map(|c| (c.cycle_id.as_str(), c))
            .collect()
    }
}

pub fn compare(
    baseline: &Path,
    candidate: &Path,
    baseline_config: Option<&Path>,
    candidate_config: Option<&Path>,
    fail_on: Option<FailOn>,
) -> Result<Comparison> {
    let a = input::load(baseline, baseline_config).context("baseline")?;
    let b = input::load(candidate, candidate_config).context("candidate")?;
    let reasons = checks::incompatible(&a, &b);
    let strict = reasons.is_empty();
    let coverage = checks::coverage(&a.report, &b.report);
    let mut comparison = Comparison {
        schema: "plectrum.compare.v1",
        tier: if strict {
            Tier::StrictReplay
        } else {
            Tier::DescriptiveComparison
        },
        attribution_allowed: strict,
        incomparability_reasons: reasons,
        baseline: a,
        candidate: b,
        pass_rate_delta_pp: None,
        common_evaluable: 0,
        common_pass_rate_delta_pp: None,
        paired_cycles: Vec::new(),
        earliest_differing_stage: None,
        new_hard_violations: Vec::new(),
        resolved_violations: Vec::new(),
        coverage_degraded: !coverage.is_empty(),
        coverage_issues: coverage,
        inconclusive: !strict,
        regression: None,
        fail_on,
        gate_failed: false,
    };
    if strict {
        comparison.pair();
    }
    comparison.gate_failed = match fail_on {
        Some(FailOn::Regression) => comparison.inconclusive || comparison.regression == Some(true),
        Some(FailOn::CoverageDrop) => comparison.coverage_degraded,
        Some(FailOn::NewHardViolation) => !comparison.new_hard_violations.is_empty(),
        Some(FailOn::Inconclusive) => comparison.inconclusive,
        None => false,
    };
    Ok(comparison)
}

impl Comparison {
    fn pair(&mut self) {
        let (a, b) = (&self.baseline, &self.candidate);
        let (left, right) = (&a.report, &b.report);
        self.pass_rate_delta_pp = left
            .summary
            .pass_rate
            .zip(right.summary.pass_rate)
            .map(|(x, y)| (y - x) * 100.);
        self.earliest_differing_stage = left
            .streams
            .iter()
            .find(|s| a.stages.get(&s.name) != b.stages.get(&s.name))
            .map(|s| s.name.clone());
        let before = checks::violations(left);
        let after = checks::violations(right);
        let candidates = b.cycles();
        let mut pass_change = 0.;
        let mut worse = false;
        for x in &left.cycles {
            let y = candidates[x.cycle_id.as_str()];
            let evaluable = x.status != Verdict::Inconclusive && y.status != Verdict::Inconclusive;
            // A certain failure can coexist with missing samples. Keep the verdict,
            // but do not certify aggregate error deltas on unequal sample sets.
            let complete = x.command.missing == 0 && y.command.missing == 0;
            self.inconclusive |= !evaluable || !complete;
            if y.command.missing > x.command.missing {
                self.coverage_issues.push(format!(
                    "cycle {}: command missing {} -> {}",
                    x.cycle_id, x.command.missing, y.command.missing
                ));
                self.coverage_degraded = true;
            }
            if evaluable {
                self.common_evaluable += 1;
                pass_change +=
                    f64::from(y.status == Verdict::Pass) - f64::from(x.status == Verdict::Pass);
                worse |= x.status == Verdict::Pass && y.status == Verdict::Fail;
            }
            let mut metrics = BTreeMap::new();
            let base = a.metrics(x);
            let cand = b.metrics(y);
            for key in base.keys().chain(cand.keys()) {
                if metrics.contains_key(key) {
                    continue;
                }
                let baseline = base.get(key).copied().flatten();
                let candidate = cand.get(key).copied().flatten();
                let delta = if evaluable && complete {
                    baseline.zip(candidate).map(|(x, y)| y - x)
                } else {
                    None
                };
                worse |= delta.is_some_and(|d| d > 0.);
                metrics.insert(
                    key.clone(),
                    MetricDelta {
                        baseline,
                        candidate,
                        delta,
                    },
                );
            }
            self.paired_cycles.push(CycleDelta {
                trial_id: left.trial_id.clone(),
                cycle_id: x.cycle_id.clone(),
                baseline_status: x.status,
                candidate_status: y.status,
                transition: format!("{:?} -> {:?}", x.status, y.status).to_lowercase(),
                metrics,
            });
        }
        if self.common_evaluable > 0 {
            self.common_pass_rate_delta_pp =
                Some(pass_change * 100. / self.common_evaluable as f64);
        }
        self.new_hard_violations = after.difference(&before).cloned().collect();
        // Missing evidence is not evidence that a violation was resolved.
        if !self.coverage_degraded {
            self.resolved_violations = before
                .difference(&after)
                .filter(|v| candidates[v.cycle_id.as_str()].status != Verdict::Inconclusive)
                .cloned()
                .collect();
        }
        self.regression = Some(
            self.coverage_degraded
                || worse
                || self.pass_rate_delta_pp.is_some_and(|v| v < 0.)
                || !self.new_hard_violations.is_empty(),
        );
    }
}
