//! Streaming diagnostics. Files feed the same engine as incremental callers.
mod align;
mod buffer;
mod contact;
mod contract;
mod frontier;
mod task;
mod timing;
use anyhow::{Context, Result, ensure};
pub use buffer::Limits;
use buffer::{Frame, Lane};
use plectrum_kinematics::Urdf;
use plectrum_model::{capture::Manifest, report::*, *};
use std::collections::{BTreeMap, HashMap};
use task::{Evaluation, Phases, evaluated};

#[derive(Clone)]
struct Point {
    id: ParentRef,
    t: i64,
    time: i128,
    row: usize,
    values: Vec<f64>,
    evidence: Evidence,
    by_design: bool,
}
impl Point {
    fn new(frame: &Frame, time: i128, basis: AssociationBasis) -> Self {
        let o = &frame.obs;
        Self {
            id: o.id,
            t: o.t_source_ns,
            time,
            row: o.row,
            values: match (&o.payload, frame.fk_mm) {
                (_, Some(mm)) => vec![mm],
                (Payload::JointStateF64 { q, .. }, None) if !q.is_empty() => q.clone(),
                _ => o.payload.values(),
            },
            evidence: frame.evidence(basis),
            by_design: false,
        }
    }
    fn finding(
        &self,
        code: &'static str,
        cycle: &str,
        stream: &Stream,
        phase: Option<Phase>,
        channel: usize,
    ) -> Finding {
        Finding {
            code,
            cycle_id: cycle.into(),
            phase,
            channel,
            stage: stream.name.clone(),
            t_source_ns: self.t,
            sample_id: self.id.seq,
            last_sample_id: self.id.seq,
            sample_count: 1,
            reference: None,
            observed: self.values[channel],
            limit: 0.,
            frontier: vec![],
            increments: vec![],
            events: vec![],
            persists_to_command: None,
            evidence: self.evidence,
            source_role: "trace",
            source_rows: vec![self.row],
            hypotheses: vec![],
            root_cause: None,
            explained_by_contract: false,
            cross_chain: None,
        }
    }
}

struct Active {
    epoch: u32,
    id: String,
    first_target_ns: Option<i64>,
    phases: Phases,
    outputs: Vec<Evaluation>,
    first_finding: usize,
    last_findings: Vec<usize>,
    timing: Vec<timing::Milestones>,
    contract_failed: bool,
}

/// Per-target context for native-rate checks. Keep parent samples only until
/// their downstream contracts have been evaluated in topological order.
struct Scan<'a> {
    run: &'a Run,
    active: &'a mut Active,
    phase: Option<Phase>,
    indices: &'a HashMap<u32, usize>,
    contracts: &'a mut [contract::State],
    requests: Vec<Option<Vec<Point>>>,
    findings: &'a mut Vec<Finding>,
}

impl<'a> Scan<'a> {
    fn new(
        run: &'a Run,
        active: &'a mut Active,
        phase: Option<Phase>,
        indices: &'a HashMap<u32, usize>,
        contracts: &'a mut [contract::State],
        findings: &'a mut Vec<Finding>,
    ) -> Self {
        let mut requests = vec![None; run.streams.len()];
        for s in &run.streams {
            if s.contract.is_some()
                && let [id] = s.upstream.as_slice()
            {
                requests[indices[id]] = Some(Vec::new());
            }
        }
        Self {
            run,
            active,
            phase,
            indices,
            contracts,
            requests,
            findings,
        }
    }

    fn enabled(&self, i: usize) -> bool {
        self.requests[i].is_some()
            || self.run.streams[i].contract.is_some()
            || !self.active.timing.is_empty()
    }

    fn raw(
        &mut self,
        i: usize,
        frame: &Frame,
        time: i128,
        stats: &mut StreamStats,
    ) -> Result<bool> {
        let s = &self.run.streams[i];
        let mut p = Point::new(frame, time, AssociationBasis::SingleStream);
        for (state, rule) in self
            .active
            .timing
            .iter_mut()
            .zip(&self.run.cross_chain_rules)
        {
            state.observe(rule, &s.name, &p)?;
        }
        if frame.fk_mm.is_some()
            && let Payload::JointStateF64 { q, .. } = &frame.obs.payload
        {
            p.values.clone_from(q);
            p.evidence = Evidence::OBSERVED;
        }
        if let Some(samples) = &mut self.requests[i] {
            samples.push(p.clone());
        }
        if s.contract.is_none() {
            return Ok(false);
        }
        let mut input = None;
        if let [id] = s.upstream.as_slice() {
            let j = self.indices[id];
            let parent = &self.run.streams[j];
            if s.unit == parent.unit && !frame.stamp_ambiguous {
                input = contract::request(
                    self.requests[j].as_ref().unwrap(),
                    &frame.obs.parents,
                    &p,
                    s.stamp_lineage,
                    self.run.uncertainty(s, parent).is_some(),
                )
                .filter(|u| u.values.len() == p.values.len())
                .cloned();
                if let Some(u) = &mut input {
                    u.evidence.association_basis = if frame.obs.parents.is_empty() {
                        AssociationBasis::Inferred
                    } else {
                        AssociationBasis::Explicit
                    };
                }
            }
        }
        let before = stats.contract_violations;
        let explained = self.contracts[i].check(
            contract::Sample {
                stream: s,
                point: p,
                input: input.as_ref(),
                min_duration_ns: self.run.criteria.min_duration_ns,
                cycle: &self.active.id,
                phase: self.phase,
            },
            stats,
            self.findings,
        );
        self.active.contract_failed |= before != stats.contract_violations;
        Ok(explained)
    }
}

pub struct Engine {
    run: Run,
    urdf: Option<Urdf>,
    tracked: Vec<bool>,
    contracts: Vec<contract::State>,
    limits: Limits,
    target: usize,
    command: usize,
    indices: HashMap<u32, usize>,
    lanes: Vec<Lane>,
    current: Option<Active>,
    aligned_key: Option<(u32, u64)>,
    cycles: Vec<Cycle>,
    findings: Vec<Finding>,
    targets: usize,
    inspect: bool,
}
impl Engine {
    pub fn new(mut run: Run, limits: Limits, inspect: bool) -> Result<Self> {
        let urdf = run.validate_with_urdf()?;
        let tracked = run.tracking_streams();
        let tracked = run
            .streams
            .iter()
            .map(|s| tracked.contains(&s.stream_id))
            .collect();
        let contracts = run
            .streams
            .iter()
            .map(|_| contract::State::default())
            .collect();
        ensure!(
            limits.max_samples > 0 && limits.max_bytes > 0 && limits.max_span_ns > 0,
            "limits must be positive"
        );
        let target = run.streams.iter().position(|s| s.name == "target").unwrap();
        let command = run
            .streams
            .iter()
            .position(|s| s.name == "command")
            .unwrap();
        let indices = run
            .streams
            .iter()
            .enumerate()
            .map(|(i, s)| (s.stream_id, i))
            .collect();
        let lanes = run.streams.iter().map(|_| Lane::default()).collect();
        Ok(Self {
            run,
            urdf,
            tracked,
            contracts,
            limits,
            target,
            command,
            indices,
            lanes,
            current: None,
            aligned_key: None,
            cycles: vec![],
            findings: vec![],
            targets: 0,
            inspect,
        })
    }
    fn aligned(&self) -> bool {
        !self.run.cycle_ids.is_empty()
    }
    fn watermark(&self, i: usize) -> Option<i128> {
        let s = &self.run.streams[i];
        self.lanes[i].watermark(s, self.run.clock(s).uncertainty_ns)
    }
    pub fn stream_watermark(&self, id: u32) -> Option<i128> {
        self.watermark(*self.indices.get(&id)?)
    }
    pub fn rule_watermark(&self, dependencies: &[u32]) -> Option<i128> {
        dependencies
            .iter()
            .try_fold(i128::MAX, |m, &id| Some(m.min(self.stream_watermark(id)?)))
    }

    pub fn push(&mut self, o: Observation) -> Result<()> {
        let &i = self
            .indices
            .get(&o.id.stream_id)
            .context("unknown stream_id")?;
        let aligned = self.aligned();
        if aligned {
            let key = (o.id.epoch, o.id.seq);
            if self.aligned_key.replace(key).is_some_and(|k| k != key) {
                self.drain(true)?;
            }
        }
        let s = &self.run.streams[i];
        ensure!(
            o.payload.kind() == s.payload_kind,
            "{} payload_kind mismatch",
            s.name
        );
        let mut fk_mm = None;
        let channels = match &o.payload {
            Payload::JointStateF64 { q, dq, effort } => {
                let n = q.len().max(dq.len()).max(effort.len());
                ensure!(
                    [q, dq, effort].iter().all(|v| v.is_empty() || v.len() == n),
                    "{} joint_count mismatch",
                    s.name
                );
                if self.run.task == Task::Pinch {
                    let [a, b] = self.run.tip_links.as_ref().unwrap();
                    let positions = s
                        .joint_names
                        .iter()
                        .map(String::as_str)
                        .zip(q.iter().copied())
                        .collect();
                    fk_mm = Some(
                        self.urdf
                            .as_ref()
                            .unwrap()
                            .tips([a, b], &positions)?
                            .aperture_mm,
                    );
                }
                if q.is_empty() && s.contract.is_none() && s.joint_names.is_empty() {
                    o.payload.values().len()
                } else {
                    q.len()
                }
            }
            Payload::F64Vector(v) => v.len(),
            _ => 1,
        };
        s.validate_channels(channels)?;
        if self.run.task == Task::Pinch {
            ensure!(
                fk_mm
                    .or_else(|| o.payload.aperture())
                    .is_some_and(|x| x.is_finite() && x >= 0.),
                "negative aperture or invalid geometry at trace row {}",
                o.row
            );
        }
        let t = i128::from(o.t_source_ns) + i128::from(self.run.clock(s).offset_ns);
        let wm = if aligned { None } else { self.watermark(i) };
        let is_late = wm.is_some_and(|w| t < w);
        let prior_loss = self.lanes[i].degraded;
        self.lanes[i].push(o, t, wm, self.limits, fk_mm)?;
        if is_late
            && self
                .run
                .uncertainty(&self.run.streams[self.target], s)
                .is_some()
        {
            let event = t
                - i128::from(s.window.lag_ns)
                - i128::from(self.run.clock(&self.run.streams[self.target]).offset_ns);
            if self
                .current
                .as_ref()
                .and_then(|a| a.first_target_ns)
                .is_some_and(|start| event < i128::from(start))
                && let Some(c) = self.cycles.iter_mut().rev().find(|c| {
                    c.first_target_ns
                        .is_some_and(|start| event >= i128::from(start))
                })
            {
                self.lanes[i].degraded = prior_loss;
                if i == self.target || i == self.command {
                    c.status = Verdict::Inconclusive;
                    c.command.degrade("late observation");
                }
                for (result, rule) in c.cross_chain.iter_mut().zip(&self.run.cross_chain_rules) {
                    if i == self.target
                        || s.name == rule.first_stream
                        || s.name == rule.second_stream
                    {
                        result.status = Verdict::Inconclusive;
                        c.status = Verdict::Inconclusive;
                    }
                }
                for (name, m) in &mut c.feedback {
                    if i == self.target || name == &s.name {
                        m.degrade("late observation");
                    }
                }
            }
        }
        if !aligned {
            self.drain(false)?;
        }
        Ok(())
    }

    fn ready(&self, start: i128, next: i128) -> bool {
        let newest = self.lanes.iter().filter_map(|l| l.high).max().unwrap();
        let mut wm = i128::MAX;
        let mut right = next;
        let target = &self.run.streams[self.target];
        for (i, s) in self.run.streams.iter().enumerate() {
            let Some(w) = self.watermark(i) else {
                if newest - start < i128::from(self.limits.max_span_ns) {
                    return false;
                }
                continue;
            };
            // An idle dependency cannot pin every other rule indefinitely.
            if newest - w > i128::from(self.limits.max_span_ns) && i != self.target {
                continue;
            }
            if self.run.uncertainty(target, s).is_none() {
                continue;
            }
            wm = wm.min(w);
            let lag = i128::from(s.window.lag_ns);
            right = right.max((start + i128::from(s.window.epsilon_plus_ns)).max(next) + lag);
        }
        wm >= right
    }

    fn drain(&mut self, eof: bool) -> Result<()> {
        let aligned = self.aligned();
        loop {
            let mut keys = self.lanes[self.target].frames.keys();
            let Some(&(start, _, _)) = keys.next() else {
                break;
            };
            let next = keys.next().map(|k| k.0);
            if !eof && !next.is_some_and(|n| self.ready(start, n)) {
                break;
            }
            let mut stamps = HashMap::new();
            if self.run.streams.iter().any(|s| s.stamp_lineage) {
                for frame in self.lanes.iter().flat_map(|l| l.frames.values()) {
                    let o = &frame.obs;
                    stamps
                        .entry((o.id.stream_id, o.t_source_ns))
                        .and_modify(|v| *v = None)
                        .or_insert(Some(o.id));
                }
            }
            let lane = &mut self.lanes[self.target];
            lane.frames.first_entry().unwrap().get_mut().matched = true;
            let (_, f) = lane.pop().unwrap();
            lane.scan_stats(&f, self.limits.max_samples, aligned);
            lane.stats.matched += 1;
            self.targets += 1;
            let mut target = Point::new(&f, start, AssociationBasis::SingleStream);
            let hint = f.obs.phase_hint;
            self.start_cycle(target.id.epoch, Some((&target, hint)));
            let active = self.current.as_mut().unwrap();
            active.first_target_ns.get_or_insert(target.t);
            let phase = if self.run.task == Task::Pinch {
                if hint.is_none() {
                    target.evidence.value_origin = ValueOrigin::Derived;
                }
                Some(active.phases.advance(&target, hint, &self.run.criteria))
            } else {
                None
            };
            let mut scan = Scan::new(
                &self.run,
                active,
                phase,
                &self.indices,
                &mut self.contracts,
                &mut self.findings,
            );
            if !self.inspect && scan.enabled(self.target) {
                scan.raw(self.target, &f, start, &mut self.lanes[self.target].stats)?;
            }
            let mut points: Vec<Option<Point>> = (0..self.lanes.len()).map(|_| None).collect();
            let mut links = align::Lineage {
                stamps,
                current: HashMap::from([(target.id, target.evidence)]),
                future: self.lanes[self.target]
                    .frames
                    .values()
                    .map(|f| f.obs.id)
                    .collect(),
            };
            for (i, s) in self.run.streams.iter().enumerate() {
                if i == self.target {
                    continue;
                }
                let lane = &mut self.lanes[i];
                let comparable = self
                    .run
                    .uncertainty(&self.run.streams[self.target], s)
                    .is_some();
                let window = align::Window::new(start, next, s, comparable, aligned);
                let mut point = window.select(s, lane, &mut links);
                if !self.inspect && scan.enabled(i) {
                    for (&key, frame) in &mut lane.frames {
                        if frame.diagnosed {
                            continue;
                        }
                        let id = frame.obs.id;
                        if !links.current.contains_key(&id)
                            && (links.future.contains(&id)
                                || next.is_some_and(|n| key.0 >= n + i128::from(s.window.lag_ns)))
                        {
                            continue;
                        }
                        frame.diagnosed = true;
                        let by_design = scan.raw(i, frame, key.0, &mut lane.stats)?;
                        if let Some(p) = point.as_mut().filter(|p| p.id == id) {
                            p.by_design = by_design;
                        }
                    }
                }
                if !self.tracked[i] {
                    window.release(lane, s, &links, self.limits.max_samples, aligned);
                    continue;
                }
                ensure!(
                    point
                        .as_ref()
                        .is_none_or(|p| p.values.len() == target.values.len()),
                    "{} channel count differs from target",
                    s.name
                );
                if evaluated(s.role, &s.name) {
                    let output = &mut scan.active.outputs[i];
                    output.track(&target, point.as_ref(), phase, &self.run.criteria);
                    // The raw interval extends to the next target, independently
                    // of the (usually much narrower) point association window.
                    if let Some(phase) = phase {
                        for (&key, frame) in &mut lane.frames {
                            if frame.scanned {
                                continue;
                            }
                            let o = &frame.obs;
                            let evidence = match links.current.get(&o.id) {
                                Some(e) => *e,
                                None if !links.future.contains(&o.id)
                                    && window.contains_raw(key) =>
                                {
                                    frame.evidence(AssociationBasis::Inferred)
                                }
                                None => continue,
                            };
                            frame.scanned = true;
                            let mut p = Point::new(frame, key.0, AssociationBasis::SingleStream);
                            p.evidence = evidence.weakest(target.evidence);
                            output.contact.observe(
                                self.run.contact_mode,
                                &p,
                                phase,
                                &o.payload,
                                self.limits,
                            );
                            if let Some(code) = output.raw(&p, phase, &self.run.criteria)
                                && !self.inspect
                            {
                                let mut finding =
                                    p.finding(code, &scan.active.id, s, Some(phase), 0);
                                finding.reference = Some(target.values[0]);
                                finding.limit = self.run.criteria.closed_max_mm.unwrap();
                                finding.persists_to_command = (i == self.command).then_some(true);
                                finding.source_rows.insert(0, target.row);
                                scan.findings.push(finding);
                            }
                        }
                    }
                }
                points[i] = point;
                window.release(lane, s, &links, self.limits.max_samples, aligned);
            }
            if !self.inspect {
                points[self.target] = Some(target);
                let sample = frontier::Sample {
                    run: &self.run,
                    points: &points,
                    target: self.target,
                    cycle_id: &active.id,
                    phase,
                };
                sample.diagnose(&mut self.findings, &mut active.last_findings);
            }
            self.record_loss();
        }
        if eof {
            if (aligned || self.targets == 0)
                && let Some(epoch) = self
                    .lanes
                    .iter()
                    .find_map(|l| l.frames.first_key_value().map(|(k, _)| k.1))
            {
                self.start_cycle(epoch, None);
                // Missing targets invalidate task tracking, but a stream can
                // still independently violate its position or rate limit.
                if !self.inspect {
                    let mut scan = Scan::new(
                        &self.run,
                        self.current.as_mut().unwrap(),
                        None,
                        &self.indices,
                        &mut self.contracts,
                        &mut self.findings,
                    );
                    for (i, lane) in self.lanes.iter_mut().enumerate() {
                        if scan.enabled(i) {
                            for (&key, frame) in &lane.frames {
                                if !frame.diagnosed {
                                    scan.raw(i, frame, key.0, &mut lane.stats)?;
                                }
                            }
                        }
                    }
                }
            }
            for lane in &mut self.lanes {
                while let Some((_, f)) = lane.pop() {
                    lane.scan_stats(&f, self.limits.max_samples, aligned);
                }
            }
            self.record_loss();
        }
        Ok(())
    }

    fn record_loss(&mut self) {
        if let Some(active) = self.current.as_mut() {
            let lost_target = self.lanes[self.target].degraded;
            for (l, e) in self.lanes.iter_mut().zip(&mut active.outputs) {
                e.degraded |= lost_target || l.degraded;
                l.degraded = false;
            }
        }
    }

    fn start_cycle(&mut self, epoch: u32, target: Option<(&Point, Option<Phase>)>) {
        if let Some(c) = &self.current
            && c.epoch == epoch
            && (self.aligned()
                || !target.is_some_and(|(t, h)| {
                    c.phases.next_cycle(
                        &self.run,
                        t,
                        h,
                        self.lanes[self.target]
                            .frames
                            .first_key_value()
                            .and_then(|(_, f)| f.aperture()),
                    )
                }))
        {
            return;
        }
        self.close_cycle();
        let id = self
            .run
            .cycle_ids
            .get(&epoch)
            .cloned()
            .unwrap_or_else(|| format!("c{}", self.cycles.len() + 1));
        self.current = Some(Active {
            epoch,
            id,
            first_target_ns: None,
            first_finding: self.findings.len(),
            last_findings: vec![],
            timing: self
                .run
                .cross_chain_rules
                .iter()
                .map(|_| timing::Milestones::default())
                .collect(),
            contract_failed: false,
            phases: Phases::default(),
            outputs: self.lanes.iter().map(|_| Evaluation::default()).collect(),
        });
    }
    fn close_cycle(&mut self) {
        let Some(active) = self.current.take() else {
            return;
        };
        let valid = active.first_target_ns.is_some() && active.phases.valid(&self.run);
        if active.phases.disagreement {
            self.run.warnings.push(format!(
                "{}: explicit phase differs from target inference",
                active.id
            ));
        }
        let mut cross_chain = Vec::new();
        if !self.inspect {
            for (state, rule) in active.timing.into_iter().zip(&self.run.cross_chain_rules) {
                let degraded = [&rule.first_stream, &rule.second_stream]
                    .into_iter()
                    .any(|name| {
                        let i = self.indices[&self.run.stream(name).unwrap().stream_id];
                        active.outputs[i].degraded
                    });
                cross_chain.push(state.finish(
                    &self.run,
                    rule,
                    &active.id,
                    degraded,
                    &mut self.findings,
                ));
            }
        }
        let mut command = Metrics::default();
        let mut feedback = BTreeMap::new();
        for (i, e) in active.outputs.into_iter().enumerate() {
            if i == self.command {
                command = e.finish(&self.run, i, valid);
                continue;
            }
            if self.run.streams[i].role == Role::Feedback {
                feedback.insert(
                    self.run.streams[i].name.clone(),
                    e.finish(&self.run, i, valid),
                );
            }
        }
        let status = if !valid {
            Verdict::Inconclusive
        } else if active.contract_failed
            || command.status == Verdict::Fail
            || cross_chain.iter().any(|t| t.status == Verdict::Fail)
        {
            Verdict::Fail
        } else if cross_chain
            .iter()
            .any(|t| t.status == Verdict::Inconclusive)
        {
            Verdict::Inconclusive
        } else {
            command.status
        };
        let closure_state = feedback
            .values()
            .find_map(|m| m.closure_state)
            .or(command.closure_state);
        if closure_state.is_some() {
            // Contact is only established at cycle close. Retract free-space
            // checks for that output alone, preserving tracking and contracts.
            self.findings
                .extract_if(active.first_finding.., |f| {
                    let metrics = if f.stage == "command" {
                        Some(&command)
                    } else {
                        feedback.get(&f.stage)
                    };
                    metrics.is_some_and(|m| m.closure_state.is_some())
                        && f.frontier.len() <= 1
                        && matches!(
                            f.code,
                            "closure_gap_exceeded"
                                | "hold_gap_exceeded"
                                | "sustained_hold_violation"
                        )
                })
                .for_each(drop);
        }
        self.cycles.push(Cycle {
            closure_state,
            grasp_success: None,
            cross_chain,
            cycle_id: active.id,
            first_target_ns: active.first_target_ns,
            status,
            reference_valid: valid,
            phase_origin: active.phases.current.map(|_| {
                if active.phases.derived {
                    ValueOrigin::Derived
                } else {
                    ValueOrigin::Observed
                }
            }),
            command,
            feedback,
        });
    }

    /// None denotes a table or in-memory source with no capture ledger.
    pub fn finish(mut self, capture: Option<Manifest>) -> Result<Report> {
        self.drain(true)?;
        self.close_cycle();
        let complete = capture.as_ref().map(Manifest::capture_complete);
        let mut limitations = self.run.warnings;
        let container_truncated = capture.as_ref().is_some_and(|m| m.truncated);
        if complete == Some(false) || container_truncated {
            limitations.push(
                if container_truncated {
                    "truncated MCAP container, tail window inconclusive"
                } else {
                    "capture incomplete, tail window inconclusive"
                }
                .into(),
            );
            if let Some(c) = self.cycles.last_mut() {
                c.status = Verdict::Inconclusive;
                for rule in &mut c.cross_chain {
                    rule.status = Verdict::Inconclusive;
                }
                for m in std::iter::once(&mut c.command).chain(c.feedback.values_mut()) {
                    m.degrade("incomplete capture tail");
                }
            }
        }
        if !self
            .run
            .streams
            .iter()
            .zip(&self.lanes)
            .any(|(s, l)| s.role == Role::Feedback && l.stats.samples > 0)
        {
            limitations.push("no feedback, physical response unknown".into());
        }
        let mut coverage = Coverage {
            targets: self.targets,
            ..Default::default()
        };
        for (s, l) in self.run.streams.iter().zip(self.lanes) {
            let stats = l.finish(self.targets, self.run.sample_period_ms);
            if stats.samples.saturating_sub(1) > self.limits.max_samples {
                limitations.push(format!(
                    "{}: cadence median uses last {} intervals",
                    s.name, self.limits.max_samples
                ));
            }
            if stats.late + stats.evicted + stats.ambiguous > 0 || stats.seq_gaps > 0 {
                limitations.push(format!("{}: association or coverage gaps", s.name));
            }
            coverage.input_rows += stats.samples;
            coverage.streams.insert(s.name.clone(), stats);
        }
        for f in &mut self.findings {
            f.explained_by_contract &= coverage.streams[&f.stage].explained_by_contract;
        }
        coverage.messages = capture.as_ref().map_or(coverage.input_rows, |c| c.messages);
        coverage.complete_cycles = self.cycles.iter().filter(|c| c.reference_valid).count();
        coverage.interrupted_cycles = self.cycles.len() - coverage.complete_cycles;
        coverage.executable_criteria.push("raw_extrema".into());
        if coverage.streams["command"].matched > 0 {
            coverage.executable_criteria.push("tracking".into());
            if self.run.task == Task::Pinch && coverage.complete_cycles > 0 {
                coverage
                    .executable_criteria
                    .extend(["approach", "closure", "hold", "release"].map(String::from));
            }
        }
        if !self.inspect {
            if self.run.streams.iter().any(|s| s.contract.is_some()) {
                coverage.executable_criteria.push("stage_contract".into());
            }
            if !self.run.cross_chain_rules.is_empty() {
                coverage
                    .executable_criteria
                    .push("cross_chain_timing".into());
            }
        }
        let mut summary = Summary::default();
        for c in &self.cycles {
            match c.status {
                Verdict::Pass => summary.pass += 1,
                Verdict::Fail => summary.fail += 1,
                Verdict::Inconclusive => summary.inconclusive += 1,
            }
        }
        summary.evaluable = summary.pass + summary.fail;
        if !self.cycles.is_empty() {
            summary.pass_rate = Some(summary.pass as f64 / self.cycles.len() as f64);
        }
        Ok(Report {
            schema: "plectrum.report.v1",
            engine_version: env!("CARGO_PKG_VERSION"),
            run_id: self.run.run_id,
            trial_id: self.run.trial_id,
            provenance: self.run.provenance,
            criteria: Some(self.run.criteria),
            contact_mode: self.run.contact_mode,
            cross_chain_rules: self.run.cross_chain_rules,
            tip_links: self.run.tip_links,
            urdf_sha256: self
                .run
                .urdf_xml
                .as_deref()
                .map(|x| hash_reader(x.as_bytes()))
                .transpose()?,
            streams: self.run.streams,
            clocks: self.run.clocks,
            input_sha256: BTreeMap::new(),
            capture_complete: complete,
            container_truncated,
            capture_health: capture.and_then(|m| m.health),
            coverage,
            summary,
            cycles: self.cycles,
            findings: self.findings,
            limitations,
            hypotheses: vec![],
            root_cause: None,
        })
    }
}

/// Native files can carry a complete Run or rely on an external configuration.
/// Channel metadata is checked even when a configuration override is supplied.
pub fn analyze_mcap(
    input: impl std::io::Read,
    override_run: Option<Run>,
    inspect: bool,
) -> Result<Report> {
    let mut engine = None;
    let mut config = override_run;
    let mut legacy_shared_clock = false;
    let mut raw = BTreeMap::<u32, Lane>::new();
    let manifest = capture::read_mcap(input, |info, o| {
        if inspect
            && engine.is_none()
            && config.is_none()
            && (!raw.is_empty()
                || info
                    .run_config
                    .as_ref()
                    .is_none_or(|v| v.get("criteria").is_none()))
        {
            // A recorder can describe its channels without declaring task thresholds.
            // Preserve the health and raw stream statistics without inventing a task.
            let id = o.id.stream_id;
            let s = &info.streams[&id];
            let lane = raw.entry(id).or_default();
            let limits = Limits::default();
            let u = info
                .clock_sync
                .get(&s.clock_domain_id)
                .map_or(0, |c| c.uncertainty_ns);
            let t = i128::from(o.t_source_ns);
            lane.push(o, t, lane.watermark(s, u), limits, None)?;
            let watermark = lane.watermark(s, u).unwrap();
            while lane
                .frames
                .first_key_value()
                .is_some_and(|(k, _)| k.0 < watermark)
            {
                let (_, f) = lane.pop().unwrap();
                lane.scan_stats(&f, limits.max_samples, false);
            }
            return Ok(());
        }
        if engine.is_none() {
            let mut run = match config.take() {
                Some(run) => run,
                None => {
                    let value = info
                        .run_config
                        .as_ref()
                        .context("missing /plectrum/run_config, supply --config")?;
                    legacy::parse_run(&serde_json::to_vec(value)?)
                        .context("invalid /plectrum/run_config, supply --config")?
                }
            };
            // The legacy adapter synthesizes this single identity clock. Use
            // the capture's name for the same clock when its sync is also an identity.
            if let [c] = run.clocks.as_mut_slice() {
                legacy_shared_clock = c.clock_domain_id == 0
                    && c.clock_domain == legacy::SHARED_MONOTONIC
                    && c.ref_domain == c.clock_domain
                    && c.offset_ns == 0
                    && c.uncertainty_ns == 0
                    && run
                        .streams
                        .iter()
                        .all(|s| s.clock_domain_id == 0 && s.clock_domain == c.clock_domain);
                if legacy_shared_clock
                    && let Some(sync) = info.clock_sync.get(&0)
                    && sync.ref_domain == sync.clock_domain
                    && sync.offset_ns == 0
                    && sync.uncertainty_ns == 0
                {
                    c.clock_domain.clone_from(&sync.clock_domain);
                    for s in &mut run.streams {
                        s.clock_domain.clone_from(&sync.clock_domain);
                    }
                }
            }
            for c in &mut run.clocks {
                if let Some(sync) = info.clock_sync.get(&c.clock_domain_id) {
                    ensure!(
                        sync.clock_domain == c.clock_domain,
                        "clock_sync domain mismatch"
                    );
                    *c = sync.clone();
                }
            }
            engine = Some(Engine::new(run, Limits::default(), inspect)?);
        }
        let e = engine.as_mut().unwrap();
        let s = &info.streams[&o.id.stream_id];
        let idx = *e
            .indices
            .get(&s.stream_id)
            .context("stream_id missing from run_config")?;
        let cfg = &e.run.streams[idx];
        ensure!(
            s.name == cfg.name
                && s.role == cfg.role
                && s.unit == cfg.unit
                && s.frame == cfg.frame
                && s.clock_domain_id == cfg.clock_domain_id
                && s.clock_domain == cfg.clock_domain,
            "{} channel metadata differs from run_config",
            s.name
        );
        e.push(o)
    })?;
    if let Some(e) = engine {
        // Clock records may arrive after observations when probes register lazily.
        ensure!(
            !legacy_shared_clock || manifest.clock_sync.keys().all(|&id| id == 0),
            "clock_sync domain mismatch: expected a single shared clock domain"
        );
        for c in &e.run.clocks {
            ensure!(
                manifest
                    .clock_sync
                    .get(&c.clock_domain_id)
                    .is_none_or(|sync| { sync.clock_domain == c.clock_domain }),
                "clock_sync domain mismatch"
            );
        }
        return e.finish(Some(manifest));
    }
    ensure!(
        inspect && manifest.messages > 0,
        "trace.mcap: no observations"
    );
    let mut coverage = Coverage {
        messages: manifest.messages,
        ..Default::default()
    };
    for (id, mut lane) in raw {
        while let Some((_, f)) = lane.pop() {
            lane.scan_stats(&f, Limits::default().max_samples, false);
        }
        coverage.input_rows += lane.stats.samples;
        coverage
            .streams
            .insert(manifest.streams[&id].name.clone(), lane.finish(0, None));
    }
    if coverage.input_rows > 0 {
        coverage.executable_criteria.push("raw_extrema".into());
    }
    let capture_complete = Some(manifest.capture_complete());
    let config = manifest.run_config.unwrap_or_default();
    Ok(Report {
        schema: "plectrum.report.v1",
        engine_version: env!("CARGO_PKG_VERSION"),
        run_id: config["run_id"].as_str().unwrap_or_default().into(),
        trial_id: config["trial_id"].as_str().unwrap_or_default().into(),
        provenance: config["provenance"].clone(),
        criteria: None,
        contact_mode: ContactMode::Free,
        cross_chain_rules: vec![],
        tip_links: None,
        urdf_sha256: None,
        streams: manifest.streams.into_values().collect(),
        clocks: manifest.clock_sync.into_values().collect(),
        input_sha256: BTreeMap::new(),
        capture_complete,
        container_truncated: manifest.truncated,
        capture_health: manifest.health,
        coverage,
        summary: Summary::default(),
        cycles: vec![],
        findings: vec![],
        limitations: vec!["no task evaluation, supply a complete run configuration".into()],
        hypotheses: vec![],
        root_cause: None,
    })
}

pub mod demo;
