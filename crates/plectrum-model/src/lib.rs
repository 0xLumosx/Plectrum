//! Plectrum's offline data model and file formats.
pub mod capture;
mod diagnostics;
pub use diagnostics::{ContactMode, CrossChainRule, StageContract, ThresholdDir};
pub mod legacy;
pub mod report;
pub mod wire;

use anyhow::{Result, ensure};
pub use plectrum_wire::{ClockSync as ClockDomain, ParentRef};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};
use std::io::Read;

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Role {
    Stage,
    Feedback,
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
#[repr(u16)]
pub enum PayloadKind {
    ScalarF64 = plectrum_wire::SCALAR_F64,
    TipsXyzMm = plectrum_wire::TIPS_XYZ_MM,
    F64Vector = plectrum_wire::F64_VECTOR,
    JointStateF64 = plectrum_wire::JOINT_STATE_F64,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Payload {
    ScalarF64(f64),
    TipsXyzMm([f64; 6]),
    F64Vector(Vec<f64>),
    JointStateF64 {
        q: Vec<f64>,
        dq: Vec<f64>,
        effort: Vec<f64>,
    },
}

impl Payload {
    pub fn kind(&self) -> PayloadKind {
        match self {
            Self::ScalarF64(_) => PayloadKind::ScalarF64,
            Self::TipsXyzMm(_) => PayloadKind::TipsXyzMm,
            Self::F64Vector(_) => PayloadKind::F64Vector,
            Self::JointStateF64 { .. } => PayloadKind::JointStateF64,
        }
    }

    pub fn aperture(&self) -> Option<f64> {
        match self {
            Self::ScalarF64(x) => Some(*x),
            Self::TipsXyzMm([x, y, z, u, v, w]) => {
                let (a, b, c) = (x - u, y - v, z - w);
                Some((a * a + b * b + c * c).sqrt())
            }
            _ => None,
        }
    }

    pub fn values(&self) -> Vec<f64> {
        match self {
            Self::F64Vector(v) => v.clone(),
            Self::JointStateF64 { q, dq, effort } => {
                [q, dq, effort].into_iter().flatten().copied().collect()
            }
            _ => vec![self.aperture().unwrap()],
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[repr(u16)]
#[serde(rename_all = "snake_case")]
pub enum Phase {
    Approach = 1,
    Closure,
    Hold,
    Release,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Observation {
    pub id: ParentRef,
    pub flags: u16,
    pub t_source_ns: i64,
    pub t_emit_ns: Option<i64>,
    pub t_ingest_ns: Option<i64>,
    pub phase_hint: Option<Phase>,
    pub parents: Vec<ParentRef>,
    pub payload: Payload,
    /// One-based source row or MCAP message index. Never serialized into a frame.
    pub row: usize,
}

impl Observation {
    pub fn buffered_bytes(&self) -> usize {
        size_of::<Self>()
            + self.parents.capacity() * size_of::<ParentRef>()
            + match &self.payload {
                Payload::F64Vector(v) => v.capacity() * 8,
                Payload::JointStateF64 { q, dq, effort } => {
                    (q.capacity() + dq.capacity() + effort.capacity()) * 8
                }
                _ => 0,
            }
    }
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct Window {
    pub lag_ns: i64,
    pub epsilon_minus_ns: u64,
    pub epsilon_plus_ns: u64,
    pub lateness_ns: u64,
}
impl Default for Window {
    fn default() -> Self {
        Self {
            lag_ns: 0,
            epsilon_minus_ns: 0,
            epsilon_plus_ns: 1,
            lateness_ns: 5_000_000,
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Stream {
    pub stream_id: u32,
    pub name: String,
    pub role: Role,
    pub payload_kind: PayloadKind,
    pub unit: String,
    pub frame: String,
    pub clock_domain_id: u32,
    pub clock_domain: String,
    /// Stage dependencies, always empty on physical feedback.
    #[serde(default)]
    pub upstream: Vec<u32>,
    #[serde(default)]
    pub window: Window,
    #[serde(default)]
    pub stamp_lineage: bool,
    #[serde(default)]
    pub contract: Option<StageContract>,
    #[serde(default)]
    pub joint_names: Vec<String>,
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Task {
    Pinch,
    Tracking,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Criteria {
    #[serde(alias = "tracking_max")]
    pub tracking_max_mm: f64,
    #[serde(default)]
    pub closed_max_mm: Option<f64>,
    #[serde(default)]
    pub released_min_mm: Option<f64>,
    #[serde(default)]
    pub hold_range_max_mm: Option<f64>,
    #[serde(default)]
    pub hysteresis_mm: f64,
    #[serde(default)]
    pub min_duration_ns: u64,
    #[serde(default)]
    pub phase_min_duration_ns: u64,
    #[serde(default)]
    pub max_uncertainty_ns: u64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Run {
    pub run_id: String,
    pub trial_id: String,
    pub task: Task,
    pub streams: Vec<Stream>,
    pub clocks: Vec<ClockDomain>,
    pub criteria: Criteria,
    #[serde(default)]
    pub provenance: Value,
    #[serde(default)]
    pub sample_period_ms: Option<f64>,
    /// The legacy adapter maps cycle IDs to epochs and sample IDs to sequence numbers.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub cycle_ids: BTreeMap<u32, String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub warnings: Vec<String>,
    #[serde(default)]
    pub urdf_xml: Option<String>,
    #[serde(default)]
    pub tip_links: Option<[String; 2]>,
    #[serde(default)]
    pub use_urdf_limits: bool,
    #[serde(default)]
    pub cross_chain_rules: Vec<CrossChainRule>,
    #[serde(default)]
    pub contact_mode: ContactMode,
}

impl Run {
    pub fn stream(&self, name: &str) -> Option<&Stream> {
        self.streams.iter().find(|s| s.name == name)
    }
    pub fn clock(&self, s: &Stream) -> &ClockDomain {
        self.clocks
            .iter()
            .find(|c| c.clock_domain_id == s.clock_domain_id)
            .unwrap()
    }
    pub fn uncertainty(&self, a: &Stream, b: &Stream) -> Option<u64> {
        let (a, b) = (self.clock(a), self.clock(b));
        if a.clock_domain_id == b.clock_domain_id {
            return Some(0);
        }
        let u = a.uncertainty_ns.checked_add(b.uncertainty_ns)?;
        (a.ref_domain == b.ref_domain && u <= self.criteria.max_uncertainty_ns).then_some(u)
    }

    /// Validate the external configuration and establish deterministic topological order.
    pub fn validate(&mut self) -> Result<()> {
        self.validate_with_urdf().map(|_| ())
    }

    pub fn validate_with_urdf(&mut self) -> Result<Option<plectrum_kinematics::Urdf>> {
        ensure!(
            !self.run_id.is_empty() && !self.trial_id.is_empty(),
            "run_id/trial_id required"
        );
        ensure!(
            self.sample_period_ms
                .is_none_or(|n| n.is_finite() && n > 0.),
            "sample_period_ms must be positive"
        );
        let c = &self.criteria;
        for (name, value) in [
            ("tracking_max_mm", Some(c.tracking_max_mm)),
            ("hysteresis_mm", Some(c.hysteresis_mm)),
            ("closed_max_mm", c.closed_max_mm),
            ("released_min_mm", c.released_min_mm),
            ("hold_range_max_mm", c.hold_range_max_mm),
        ] {
            if self.task == Task::Pinch || value.is_some() {
                ensure!(
                    value.is_some_and(|x| x.is_finite() && x >= 0.),
                    "criteria.{name} must be finite and nonnegative"
                );
            }
        }
        if self.task == Task::Pinch {
            ensure!(
                c.closed_max_mm < c.released_min_mm,
                "criteria.released_min_mm must exceed closed_max_mm"
            );
        }
        let mut ids = BTreeSet::new();
        for clock in &self.clocks {
            ensure!(
                ids.insert(clock.clock_domain_id)
                    && !clock.clock_domain.is_empty()
                    && !clock.ref_domain.is_empty(),
                "invalid clocks"
            );
        }
        let mut names = BTreeSet::new();
        let mut pending = BTreeMap::new();
        for s in &self.streams {
            ensure!(
                s.stream_id != 0
                    && pending.insert(s.stream_id, s.clone()).is_none()
                    && !s.name.is_empty()
                    && names.insert(&s.name),
                "invalid or duplicate stream_id/name"
            );
            ensure!(
                self.clocks
                    .iter()
                    .any(|c| c.clock_domain_id == s.clock_domain_id
                        && c.clock_domain == s.clock_domain),
                "{}: unknown clock_domain",
                s.name
            );
            ensure!(
                s.window.epsilon_plus_ns > 0,
                "{}: epsilon_plus_ns must be positive",
                s.name
            );
            ensure!(
                (s.role == Role::Feedback || s.name == "target") == s.upstream.is_empty(),
                "{}: invalid upstream",
                s.name
            );
            ensure!(
                s.upstream.iter().collect::<BTreeSet<_>>().len() == s.upstream.len(),
                "{}: duplicate upstream",
                s.name
            );
            if self.task == Task::Pinch {
                ensure!(
                    (s.payload_kind == PayloadKind::JointStateF64 && self.urdf_xml.is_some())
                        || s.unit == "mm"
                            && matches!(
                                s.payload_kind,
                                PayloadKind::ScalarF64 | PayloadKind::TipsXyzMm
                            ),
                    "{}: pinch requires mm aperture, tips or joint_state_f64 with urdf_xml",
                    s.name
                );
            }
        }
        for name in ["target", "command"] {
            ensure!(
                self.stream(name).is_some_and(|s| s.role == Role::Stage),
                "missing stage {name}"
            );
        }
        let mut stages = BTreeSet::new();
        let mut ordered = Vec::new();
        while !pending.is_empty() {
            let id = pending
                .iter()
                .find(|(_, s)| s.upstream.iter().all(|p| stages.contains(p)))
                .map(|(&id, _)| id);
            let Some(id) = id else {
                anyhow::bail!("streams: cycle, feedback or unknown upstream")
            };
            let s = pending.remove(&id).unwrap();
            if s.role == Role::Stage {
                stages.insert(id);
            }
            ordered.push(s);
        }
        // Physical outputs can cite a command even if their numeric IDs come first.
        ordered.sort_by_key(|s| s.role == Role::Feedback);
        self.streams = ordered;
        self.configure_diagnostics()
    }
}

pub fn hash_reader(mut input: impl Read) -> std::io::Result<String> {
    let mut digest = Sha256::new();
    std::io::copy(&mut input, &mut digest)?;
    Ok(format!("{:x}", digest.finalize()))
}
