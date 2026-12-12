use crate::{PayloadKind, Run, Stream, Task};
use anyhow::{Context, Result, ensure};
use plectrum_kinematics::Urdf;
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct StageContract {
    pub r_max: Option<Vec<f64>>,
    pub bounds: Option<Vec<[f64; 2]>>,
    pub tol: f64,
    pub max_lag_ns: Option<u64>,
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ThresholdDir {
    AtMost,
    AtLeast,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct CrossChainRule {
    pub name: String,
    pub first_stream: String,
    #[serde(default)]
    pub first_channel: usize,
    pub first_threshold: f64,
    pub first_dir: ThresholdDir,
    pub second_stream: String,
    #[serde(default)]
    pub second_channel: usize,
    pub second_threshold: f64,
    pub second_dir: ThresholdDir,
    #[serde(default)]
    pub min_margin_ns: i64,
}

#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum ContactMode {
    #[default]
    Free,
    Object {
        #[serde(default)]
        width_mm: Option<[f64; 2]>,
        #[serde(default)]
        min_load_delta: Option<f64>,
        #[serde(default)]
        stall_vel_eps: Option<f64>,
    },
}

fn nonnegative(x: f64) -> bool {
    x.is_finite() && x >= 0.
}

impl Stream {
    fn configure_joints(
        &mut self,
        model: Option<&Urdf>,
        task: Task,
        use_limits: bool,
        tips: Option<&[String; 2]>,
    ) -> Result<()> {
        let pinch = task == Task::Pinch && self.payload_kind == PayloadKind::JointStateF64;
        if pinch || use_limits {
            ensure!(
                !self.joint_names.is_empty(),
                "{} requires joint_names",
                self.name
            );
        }
        ensure!(
            self.joint_names.iter().collect::<BTreeSet<_>>().len() == self.joint_names.len(),
            "{} duplicate joint_names",
            self.name
        );
        let Some(model) = model else { return Ok(()) };
        let limits = self
            .joint_names
            .iter()
            .map(|name| {
                model
                    .active_joints
                    .get(name)
                    .with_context(|| format!("{} unknown active joint {name}", self.name))
            })
            .collect::<Result<Vec<_>>>()?;
        if pinch {
            let [a, b] = tips.context("joint pinch requires tip_links")?;
            let zero = self.joint_names.iter().map(|n| (n.as_str(), 0.)).collect();
            model.tips([a, b], &zero)?;
        }
        if use_limits {
            // A continuous axis must not erase the bounds of its neighbours.
            // The full finite input domain is lossless in JSON, unlike infinity.
            let bounds = limits.iter().any(|l| l.bounds.is_some()).then(|| {
                limits
                    .iter()
                    .map(|l| l.bounds.unwrap_or([f64::MIN, f64::MAX]))
                    .collect()
            });
            let rates = limits
                .iter()
                .map(|l| l.velocity)
                .collect::<Option<Vec<_>>>();
            if bounds.is_some() || rates.is_some() {
                let c = self.contract.get_or_insert_with(StageContract::default);
                c.bounds = c.bounds.take().or(bounds);
                c.r_max = c.r_max.take().or(rates);
            }
        }
        Ok(())
    }

    /// Vector lengths may only become known on the first observation.
    pub fn validate_channels(&self, count: usize) -> Result<()> {
        ensure!(
            count > 0 && (self.joint_names.is_empty() || self.joint_names.len() == count),
            "{} channel count differs from joint_names",
            self.name
        );
        if let Some(c) = &self.contract {
            ensure!(
                c.r_max.as_ref().is_none_or(|r| r.len() == count)
                    && c.bounds.as_ref().is_none_or(|b| b.len() == count),
                "{} contract channel count mismatch",
                self.name
            );
        }
        Ok(())
    }

    fn channels(&self) -> Option<usize> {
        match self.payload_kind {
            PayloadKind::ScalarF64 | PayloadKind::TipsXyzMm => Some(1),
            PayloadKind::F64Vector | PayloadKind::JointStateF64 if !self.joint_names.is_empty() => {
                Some(self.joint_names.len())
            }
            _ => self.contract.as_ref().and_then(|c| {
                c.r_max
                    .as_ref()
                    .map(Vec::len)
                    .or_else(|| c.bounds.as_ref().map(Vec::len))
            }),
        }
    }
}

impl Run {
    /// Auxiliary chains can use independent coordinates. Only compare command
    /// ancestors and physical tracking outputs to the reference trajectory.
    pub fn tracking_streams(&self) -> BTreeSet<u32> {
        if self.task != Task::Tracking || self.cross_chain_rules.is_empty() {
            return self.streams.iter().map(|s| s.stream_id).collect();
        }
        let mut ids = BTreeSet::new();
        for s in self.streams.iter().rev() {
            if s.name == "command" || s.role == crate::Role::Feedback || ids.contains(&s.stream_id)
            {
                ids.insert(s.stream_id);
                ids.extend(&s.upstream);
            }
        }
        ids
    }

    pub(crate) fn configure_diagnostics(&mut self) -> Result<Option<Urdf>> {
        let model = self.urdf_xml.as_deref().map(Urdf::parse).transpose()?;
        ensure!(
            !self.use_urdf_limits || model.is_some(),
            "use_urdf_limits requires urdf_xml"
        );
        if let Some([a, b]) = &self.tip_links {
            let model = model.as_ref().context("tip_links requires urdf_xml")?;
            ensure!(a != b, "tip_links must differ");
            let zero = model
                .active_joints
                .keys()
                .map(|n| (n.as_str(), 0.))
                .collect();
            model.tips([a, b], &zero)?;
        }
        if let ContactMode::Object {
            width_mm,
            min_load_delta,
            stall_vel_eps,
        } = self.contact_mode
        {
            ensure!(
                width_mm.is_none_or(|[lo, hi]| nonnegative(lo) && hi.is_finite() && lo <= hi)
                    && min_load_delta.is_none_or(nonnegative)
                    && stall_vel_eps.is_none_or(nonnegative),
                "invalid contact_mode thresholds"
            );
        }
        let tracked = self.tracking_streams();
        let target = self.stream("target").unwrap();
        let target_unit = target.unit.clone();
        let target_count = target.channels();
        for s in &mut self.streams {
            ensure!(
                s.joint_names.is_empty() || s.payload_kind != PayloadKind::TipsXyzMm,
                "{} tips_xyz_mm cannot carry joint_names",
                s.name
            );
            if s.payload_kind == PayloadKind::JointStateF64 || !s.joint_names.is_empty() {
                s.configure_joints(
                    model.as_ref(),
                    self.task,
                    self.use_urdf_limits,
                    self.tip_links.as_ref(),
                )?;
            }
            if self.task == Task::Tracking {
                ensure!(
                    !s.unit.is_empty()
                        && (!tracked.contains(&s.stream_id)
                            || (s.unit == target_unit
                                && s.channels().zip(target_count).is_none_or(|(a, b)| a == b))),
                    "{} tracking requires compatible stream units and channel counts",
                    s.name
                );
            }
            if let Some(c) = &s.contract {
                ensure!(
                    nonnegative(c.tol)
                        && c.r_max
                            .as_ref()
                            .is_none_or(|r| r.iter().copied().all(nonnegative))
                        && c.bounds.as_ref().is_none_or(|b| b
                            .iter()
                            .all(|[lo, hi]| lo.is_finite() && hi.is_finite() && lo <= hi)),
                    "{} invalid contract",
                    s.name
                );
            }
            if let Some(n) = s.channels() {
                s.validate_channels(n)?;
            }
        }
        let mut names = BTreeSet::new();
        for rule in &self.cross_chain_rules {
            ensure!(
                !rule.name.is_empty() && names.insert(&rule.name),
                "invalid or duplicate cross_chain_rules name"
            );
            for (name, ch, x) in [
                (&rule.first_stream, rule.first_channel, rule.first_threshold),
                (
                    &rule.second_stream,
                    rule.second_channel,
                    rule.second_threshold,
                ),
            ] {
                let s = self
                    .stream(name)
                    .with_context(|| format!("{} unknown stream {name}", rule.name))?;
                let count = if self.task == Task::Pinch {
                    Some(1)
                } else {
                    s.channels()
                };
                ensure!(
                    x.is_finite() && count.is_none_or(|n| ch < n),
                    "{} invalid threshold or channel on {name}",
                    rule.name
                );
            }
        }
        Ok(model)
    }
}
