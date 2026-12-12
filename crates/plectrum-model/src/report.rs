use crate::{ClockDomain, Criteria, Phase, Stream, capture::CaptureHealth};
use serde::Serialize;
use serde_json::Value;
use std::{collections::BTreeMap, fmt::Write};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ValueOrigin {
    Observed,
    Derived,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum AssociationBasis {
    Explicit,
    Inferred,
    SingleStream,
    Unavailable,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct Evidence {
    pub value_origin: ValueOrigin,
    pub association_basis: AssociationBasis,
}

impl Evidence {
    pub const OBSERVED: Self = Self {
        value_origin: ValueOrigin::Observed,
        association_basis: AssociationBasis::SingleStream,
    };

    /// Single-stream evidence makes no assertion about association.
    pub fn weakest(self, other: Self) -> Self {
        use AssociationBasis::*;
        use ValueOrigin::*;
        let association_basis = match (self.association_basis, other.association_basis) {
            (Unavailable, _) | (_, Unavailable) => Unavailable,
            (Inferred, _) | (_, Inferred) => Inferred,
            (Explicit, _) | (_, Explicit) => Explicit,
            _ => SingleStream,
        };
        let value_origin = if self.value_origin == Derived || other.value_origin == Derived {
            Derived
        } else {
            Observed
        };
        Self {
            value_origin,
            association_basis,
        }
    }
}

#[derive(Clone, Copy, Debug, Serialize, Default, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Verdict {
    Pass,
    Fail,
    #[default]
    Inconclusive,
}

#[derive(Debug, Serialize, Default, PartialEq)]
pub struct Summary {
    pub pass: usize,
    pub fail: usize,
    pub inconclusive: usize,
    pub evaluable: usize,
    pub pass_rate: Option<f64>,
}

#[derive(Debug, Default, Serialize)]
pub struct Coverage {
    pub input_rows: usize,
    pub messages: usize,
    pub targets: usize,
    pub streams: BTreeMap<String, StreamStats>,
    pub complete_cycles: usize,
    pub interrupted_cycles: usize,
    pub executable_criteria: Vec<String>,
}

#[derive(Debug, Default, Serialize)]
pub struct StreamStats {
    pub extrema_evidence: Option<Evidence>,
    pub samples: usize,
    pub matched: usize,
    pub missing: usize,
    pub unmatched: usize,
    pub match_rate: Option<f64>,
    pub ambiguous: usize,
    pub stamp_matched: usize,
    pub tracking_samples: usize,
    pub by_design_samples: usize,
    pub contract_violations: usize,
    pub explained_by_contract: bool,
    pub interval_median_ns: Option<f64>,
    pub interval_max_ns: Option<u64>,
    pub max_jitter_ns: Option<f64>,
    pub interval_samples: usize,
    pub frozen_candidates: usize,
    pub clock_regressions: usize,
    pub max_skew_ns: Option<u64>,
    pub seq_gaps: u64,
    pub late: usize,
    pub evicted: usize,
    pub reordered: usize,
    pub min: Vec<f64>,
    pub max: Vec<f64>,
    pub peak_to_peak: Vec<f64>,
    pub peak_samples: usize,
    pub peak_bytes: usize,
    pub peak_span_ns: u64,
}

#[derive(Debug, Serialize, PartialEq)]
pub struct Crossing {
    pub delta_ms: f64,
    pub uncertainty_ns: u64,
    pub target_interval_ns: Option<u64>,
    pub output_interval_ns: Option<u64>,
    pub evidence: Evidence,
}

#[derive(Debug, Default, Serialize, PartialEq)]
pub struct Metrics {
    pub status: Verdict,
    pub approach: Verdict,
    pub closure: Verdict,
    pub hold: Verdict,
    pub release: Verdict,
    pub tracking: Verdict,
    pub matched: usize,
    pub missing: usize,
    pub max_abs_error: Vec<f64>,
    pub approach_matched: usize,
    pub approach_mae_mm: Option<f64>,
    pub approach_max_error_mm: Option<f64>,
    pub closure_min_mm: Option<f64>,
    pub closure_final_mm: Option<f64>,
    pub hold_min_mm: Option<f64>,
    pub hold_max_mm: Option<f64>,
    pub hold_peak_to_peak_mm: Option<f64>,
    pub hold_drift_mm: Option<f64>,
    pub closed_observed: bool,
    pub closure_state: Option<&'static str>,
    pub unexpected_openings: usize,
    pub sustained_violations: usize,
    pub release_final_mm: Option<f64>,
    pub closure_delay: Option<Crossing>,
    pub release_delay: Option<Crossing>,
    pub evidence: Option<Evidence>,
    pub hold_evidence: Option<Evidence>,
    pub unavailable: Vec<String>,
}

impl Metrics {
    pub fn degrade(&mut self, reason: &str) {
        self.status = Verdict::Inconclusive;
        self.unavailable.push(reason.into());
    }
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct CrossChainTiming {
    pub name: String,
    pub status: Verdict,
    pub t_first_ns: Option<i128>,
    pub t_second_ns: Option<i128>,
    pub min_margin_ns: i64,
    pub measured_margin_ms: Option<f64>,
    pub deficit_ms: Option<f64>,
    pub uncertainty_ns: Option<u64>,
}

#[derive(Debug, Serialize, PartialEq)]
pub struct Cycle {
    pub cross_chain: Vec<CrossChainTiming>,
    pub closure_state: Option<&'static str>,
    pub grasp_success: Option<bool>,
    pub cycle_id: String,
    pub first_target_ns: Option<i64>,
    pub status: Verdict,
    pub reference_valid: bool,
    pub phase_origin: Option<ValueOrigin>,
    pub command: Metrics,
    pub feedback: BTreeMap<String, Metrics>,
}

#[derive(Clone, Debug, Serialize, PartialEq)]
pub struct Interval {
    pub last_passing_stage: String,
    pub first_failing_stage: String,
    pub unobserved_stages: Vec<String>,
    pub observed: f64,
    pub target_error: f64,
    pub excess: f64,
}

#[derive(Debug, Serialize, PartialEq)]
pub struct Increment {
    pub from: String,
    pub to: String,
    pub delta_a: f64,
    pub evidence: Evidence,
}

#[derive(Debug, Serialize, PartialEq, Eq, Clone, Copy)]
pub enum EventKind {
    DeviationEntered,
    Recovered,
    ReEntered,
}
#[derive(Debug, Serialize, PartialEq)]
pub struct Event {
    pub stage: String,
    pub kind: EventKind,
}

#[derive(Debug, Serialize)]
pub struct Hypothesis {
    pub explanation: String,
    pub discriminating_check: String,
}

#[derive(Debug, Serialize)]
pub struct Finding {
    pub explained_by_contract: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cross_chain: Option<CrossChainTiming>,
    pub code: &'static str,
    pub cycle_id: String,
    pub sample_id: u64,
    pub last_sample_id: u64,
    pub sample_count: usize,
    pub phase: Option<Phase>,
    pub channel: usize,
    pub stage: String,
    pub t_source_ns: i64,
    pub reference: Option<f64>,
    pub observed: f64,
    pub limit: f64,
    pub frontier: Vec<Interval>,
    pub increments: Vec<Increment>,
    pub events: Vec<Event>,
    pub persists_to_command: Option<bool>,
    pub evidence: Evidence,
    pub source_role: &'static str,
    pub source_rows: Vec<usize>,
    pub hypotheses: Vec<Hypothesis>,
    pub root_cause: Option<()>,
}

#[derive(Debug, Serialize)]
pub struct Report {
    pub schema: &'static str,
    pub engine_version: &'static str,
    pub run_id: String,
    pub trial_id: String,
    pub provenance: Value,
    pub criteria: Option<Criteria>,
    pub contact_mode: crate::ContactMode,
    pub cross_chain_rules: Vec<crate::CrossChainRule>,
    pub tip_links: Option<[String; 2]>,
    pub urdf_sha256: Option<String>,
    pub streams: Vec<Stream>,
    pub clocks: Vec<ClockDomain>,
    pub input_sha256: BTreeMap<String, String>,
    pub capture_complete: Option<bool>,
    pub container_truncated: bool,
    pub capture_health: Option<CaptureHealth>,
    pub coverage: Coverage,
    pub summary: Summary,
    pub cycles: Vec<Cycle>,
    pub findings: Vec<Finding>,
    pub limitations: Vec<String>,
    pub hypotheses: Vec<Hypothesis>,
    pub root_cause: Option<()>,
}

impl Report {
    pub fn json(&self) -> serde_json::Result<String> {
        serde_json::to_string_pretty(self)
    }

    pub fn markdown(&self) -> String {
        let mut out = String::new();
        let s = &self.summary;
        writeln!(
            out,
            "# Plectrum · {}\n\n## Task result\n\n{} pass / {} fail / {} inconclusive\n",
            self.run_id, s.pass, s.fail, s.inconclusive
        )
        .unwrap();
        if let Some(complete) = self.capture_complete {
            writeln!(
                out,
                "Capture complete = {complete} · container truncated = {}\n",
                self.container_truncated
            )
            .unwrap();
        }
        if let Some(h) = &self.capture_health {
            writeln!(
                out,
                "Finalized = {} · unattributed drops = {} · rejected frames = {}\n",
                h.finalized, h.unattributed_drops, h.rejected_frames
            )
            .unwrap();
            writeln!(out,"| Stream | Produced | Consumed | Persisted | Drops | Gaps |\n|---|---:|---:|---:|---:|---|").unwrap();
            for v in &h.streams {
                writeln!(
                    out,
                    "| {} | {} | {} | {} | {} | {:?} |",
                    v.name,
                    v.produced_count,
                    v.consumed_count,
                    v.persisted_count,
                    v.probe_dropped_count,
                    v.seq_gaps
                )
                .unwrap();
            }
        }
        for (name, stats) in &self.coverage.streams {
            if stats.stamp_matched > 0 {
                writeln!(
                    out,
                    "- {name} · {} exact source stamp matches (inferred)",
                    stats.stamp_matched
                )
                .unwrap();
            }
            if stats.tracking_samples + stats.by_design_samples + stats.contract_violations > 0 {
                writeln!(
                    out,
                    "- {name} · tracking {} · by design {} · contract violations {} · explained_by_contract = {}",
                    stats.tracking_samples,
                    stats.by_design_samples,
                    stats.contract_violations,
                    stats.explained_by_contract
                ).unwrap();
            }
        }
        for c in &self.cycles {
            if let Some(state) = c.closure_state {
                writeln!(out, "- {} · {state} · grasp outcome unknown", c.cycle_id).unwrap();
            }
            for rule in &c.cross_chain {
                writeln!(
                    out,
                    "- {} · {} · {:?} · margin {} ms · deficit {} ms · clock uncertainty {} ns",
                    c.cycle_id,
                    rule.name,
                    rule.status,
                    show(rule.measured_margin_ms),
                    show(rule.deficit_ms),
                    rule.uncertainty_ns
                        .map_or_else(|| "unknown".into(), |v| v.to_string())
                )
                .unwrap();
            }
        }
        out.push_str("\n## First deviation and evidence\n\n");
        if let Some(f) = self.findings.first() {
            writeln!(
                out,
                "{} · {} · sample {} · {} ns · {} = {} · {:?} / {:?} · {} {:?}\n",
                f.cycle_id,
                f.code,
                f.sample_id,
                f.t_source_ns,
                f.stage,
                f.observed,
                f.evidence.value_origin,
                f.evidence.association_basis,
                f.source_role,
                f.source_rows
            )
            .unwrap();
            for i in &f.frontier {
                writeln!(
                    out,
                    "- ({}, {}] · error {:+} · excess {} · unobserved {:?}",
                    i.last_passing_stage,
                    i.first_failing_stage,
                    i.target_error,
                    i.excess,
                    i.unobserved_stages
                )
                .unwrap();
            }
            for i in &f.increments {
                writeln!(out, "- {} → {} · Δa {:+.3}", i.from, i.to, i.delta_a).unwrap();
            }
            for e in &f.events {
                writeln!(out, "- {} · {:?}", e.stage, e.kind).unwrap();
            }
        } else {
            out.push_str("No deviation reported.\n");
        }
        out.push_str("\n## Stage metrics\n\n| Cycle | Stream | Result | Tracking | Closure | Hold | Range (mm) | Release | Release Δ (ms) |\n|---|---|---|---|---|---|---:|---|---:|\n");
        for c in &self.cycles {
            for (name, m) in std::iter::once(("command", &c.command))
                .chain(c.feedback.iter().map(|(k, v)| (k.as_str(), v)))
            {
                writeln!(
                    out,
                    "| {} | {} | {:?} | {:?} | {:?} | {:?} | {} | {:?} | {} |",
                    c.cycle_id,
                    name,
                    m.status,
                    m.tracking,
                    m.closure,
                    m.hold,
                    show(m.hold_peak_to_peak_mm),
                    m.release,
                    show(m.release_delay.as_ref().map(|d| d.delta_ms))
                )
                .unwrap();
            }
        }
        writeln!(out,"\n### Coverage\n\n{} observations · {} messages · {} targets\n\n| Stream | Samples | Matched | Missing | Unmatched | Median ns | Max jitter ns | Frozen | Clock regressions | Gaps | Late | Evicted |\n|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|",self.coverage.input_rows,self.coverage.messages,self.coverage.targets).unwrap();
        for (name, v) in &self.coverage.streams {
            writeln!(
                out,
                "| {name} | {} | {} | {} | {} | {} | {} | {} | {} | {} | {} | {} |",
                v.samples,
                v.matched,
                v.missing,
                v.unmatched,
                show(v.interval_median_ns),
                show(v.max_jitter_ns),
                v.frozen_candidates,
                v.clock_regressions,
                v.seq_gaps,
                v.late,
                v.evicted
            )
            .unwrap();
        }
        writeln!(
            out,
            "\nAvailable checks · {}\n\n## Limitations\n",
            self.coverage.executable_criteria.join(", ")
        )
        .unwrap();
        for item in &self.limitations {
            writeln!(out, "- {item}").unwrap();
        }
        for c in &self.cycles {
            for item in &c.command.unavailable {
                writeln!(out, "- {} · {item}", c.cycle_id).unwrap();
            }
        }
        out.push_str("\n## Next offline check\n\nCompare parent IDs and capture gaps to distinguish a missing observation from a measured deviation.\n");
        for (role, digest) in &self.input_sha256 {
            writeln!(out, "\n{role} SHA-256 `{digest}`").unwrap();
        }
        out
    }
}
fn show(x: Option<f64>) -> String {
    x.map_or_else(|| "unavailable".into(), |v| v.to_string())
}

mod html;
pub use html::Html;
