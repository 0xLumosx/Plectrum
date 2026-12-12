//! Streaming M1 diagnostics. Files feed the same engine as incremental callers.
mod align;
mod buffer;
mod frontier;
mod task;
use anyhow::{Context, Result, ensure};
use buffer::Lane;
pub use buffer::Limits;
use plectrum_model::{capture::Manifest, report::*, *};
use std::collections::{BTreeMap, HashMap};
use task::{Evaluation, Phases, evaluated};

struct Point {
    id: ParentRef,
    t: i64,
    time: i128,
    row: usize,
    values: Vec<f64>,
    evidence: Evidence,
}
impl Point {
    fn evidence(o: &Observation, association_basis: AssociationBasis) -> Evidence {
        let value_origin = if matches!(o.payload, Payload::TipsXyzMm(_)) {
            ValueOrigin::Derived
        } else {
            ValueOrigin::Observed
        };
        Evidence {
            value_origin,
            association_basis,
        }
    }
    fn new(o: &Observation, time: i128, basis: AssociationBasis) -> Self {
        Self {
            id: o.id,
            t: o.t_source_ns,
            time,
            row: o.row,
            values: o.payload.values(),
            evidence: Self::evidence(o, basis),
        }
    }
}

struct Active {
    epoch: u32,
    id: String,
    first_target_ns: Option<i64>,
    phases: Phases,
    outputs: Vec<Evaluation>,
    last_findings: Vec<usize>,
}

pub struct Engine {
    run: Run,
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
        run.validate()?;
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
        if self.run.task == Task::Pinch {
            ensure!(
                o.payload.aperture().unwrap() >= 0.,
                "negative aperture at trace row {}",
                o.row
            );
        }
        let t = i128::from(o.t_source_ns) + i128::from(self.run.clock(s).offset_ns);
        let wm = if aligned { None } else { self.watermark(i) };
        let is_late = wm.is_some_and(|w| t < w);
        let prior_loss = self.lanes[i].degraded;
        self.lanes[i].push(o, t, wm, self.limits)?;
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
            let lane = &mut self.lanes[self.target];
            lane.frames.first_entry().unwrap().get_mut().matched = true;
            let (_, f) = lane.pop().unwrap();
            lane.scan_stats(&f, self.limits.max_samples, aligned);
            lane.stats.matched += 1;
            self.targets += 1;
            let mut target = Point::new(&f.obs, start, AssociationBasis::SingleStream);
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
            let mut points: Vec<Option<Point>> = (0..self.lanes.len()).map(|_| None).collect();
            let mut links = align::Lineage {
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
                let point = window.select(s, lane, &mut links);
                ensure!(
                    point
                        .as_ref()
                        .is_none_or(|p| p.values.len() == target.values.len()),
                    "{} channel count differs from target",
                    s.name
                );
                if evaluated(s.role, &s.name) {
                    let output = &mut active.outputs[i];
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
                                    Point::evidence(o, AssociationBasis::Inferred)
                                }
                                None => continue,
                            };
                            frame.scanned = true;
                            let mut p = Point::new(o, key.0, AssociationBasis::SingleStream);
                            p.evidence = evidence.weakest(target.evidence);
                            if let Some(code) = output.raw(&p, phase, &self.run.criteria)
                                && !self.inspect
                            {
                                self.findings.push(Finding {
                                    code,
                                    cycle_id: active.id.clone(),
                                    sample_id: p.id.seq,
                                    last_sample_id: p.id.seq,
                                    sample_count: 1,
                                    phase: Some(phase),
                                    channel: 0,
                                    stage: s.name.clone(),
                                    t_source_ns: p.t,
                                    reference: Some(target.values[0]),
                                    observed: p.values[0],
                                    limit: self.run.criteria.closed_max_mm.unwrap(),
                                    frontier: vec![],
                                    increments: vec![],
                                    events: vec![],
                                    persists_to_command: (i == self.command).then_some(true),
                                    evidence: p.evidence,
                                    source_role: "trace",
                                    source_rows: vec![target.row, p.row],
                                    hypotheses: vec![],
                                    root_cause: None,
                                });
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
                            .and_then(|(_, f)| f.obs.payload.aperture()),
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
            last_findings: vec![],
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
        self.cycles.push(Cycle {
            cycle_id: active.id,
            first_target_ns: active.first_target_ns,
            status: command.status,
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
            lane.push(o, t, lane.watermark(s, u), limits)?;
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
