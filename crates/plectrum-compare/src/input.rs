//! Use the same readers and engine for the CLI, MCP and both sides of a replay.
use crate::RunFacts;
use anyhow::{Context, Result, bail, ensure};
use plectrum_core::{Engine, Limits, analyze_mcap};
use plectrum_model::{
    Observation, Payload, Phase, Role, Run, Stream, capture, hash_reader,
    legacy::{self, Format},
    report::{Cycle, Report, ValueOrigin},
};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    fs::{self, File},
    io::{BufReader, Seek},
    path::{Path, PathBuf},
};

/// One trace or a JSON list of traces. Entry-specific configs override the side default.
#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TrialInput {
    pub trace: PathBuf,
    pub config: Option<PathBuf>,
}

pub(super) fn load_trials(inputs: &[TrialInput]) -> Result<(RunFacts, Vec<RunFacts>)> {
    #[derive(serde::Deserialize)]
    struct Manifest {
        trials: Vec<TrialInput>,
    }
    let mut runs = Vec::new();
    for input in inputs {
        let default = input.config.as_deref();
        if input.trace.extension().is_some_and(|ext| ext == "json") {
            let list: Manifest = serde_json::from_slice(&fs::read(&input.trace)?)
                .context("invalid trial manifest")?;
            ensure!(!list.trials.is_empty(), "empty trial manifest");
            let base = input.trace.parent().unwrap();
            for (i, entry) in list.trials.into_iter().enumerate() {
                let config = entry.config.map(|path| base.join(path));
                runs.push(
                    load(&base.join(entry.trace), config.as_deref().or(default))
                        .with_context(|| format!("manifest trial {}", i + 1))?,
                );
            }
        } else {
            runs.push(load(&input.trace, default)?);
        }
    }
    let mut runs = runs.into_iter();
    Ok((
        runs.next().context("at least one trace required")?,
        runs.collect(),
    ))
}

pub fn analyze(trace: &Path, config: Option<&Path>, inspect: bool) -> Result<Report> {
    read(trace, config, inspect, None)
}

pub(crate) fn load(trace: &Path, config: Option<&Path>) -> Result<RunFacts> {
    let mut replay = Replay::default();
    let report = read(trace, config, false, Some(&mut replay))?;
    // An output can arrive before the first root. Include its relative start
    // once both streams have been read, without pinning a window in memory.
    for stage in replay.stages.values_mut() {
        for (epoch, start) in &stage.starts {
            if let Some(root) = replay.root_starts.get(epoch) {
                stage
                    .hash
                    .update((i128::from(*start) - i128::from(*root)).to_le_bytes());
            }
        }
    }
    let mut errors = BTreeMap::new();
    for cycle in &report.cycles {
        if cycle.phase_origin == Some(ValueOrigin::Observed)
            && let (Some(actual), Some(target)) = (
                cycle.command.closure_final_mm,
                replay.closure_targets.get(&cycle.cycle_id),
            )
        {
            errors.insert(cycle.cycle_id.clone(), (actual - target).abs());
        }
    }
    Ok(RunFacts {
        report,
        task: replay.task.context("missing run configuration")?,
        root_input_sha256: format!("{:x}", replay.roots.finalize()),
        cycle_input_sha256: replay
            .cycles
            .into_iter()
            .map(|(id, hash)| (id, format!("{:x}", hash.finalize())))
            .collect(),
        closure_final_error_mm: errors,
        stages: replay
            .stages
            .into_iter()
            .map(|(name, stage)| (name, stage.hash.finalize().into()))
            .collect(),
        ordered: replay.ordered,
        geometry: replay.geometry,
    })
}

fn read(
    trace: &Path,
    config: Option<&Path>,
    inspect: bool,
    mut replay: Option<&mut Replay>,
) -> Result<Report> {
    let format = match trace.extension().and_then(|x| x.to_str()) {
        Some("csv") => Some(Format::Csv),
        Some("jsonl") => Some(Format::Jsonl),
        Some("mcap") => None,
        _ => bail!("trace: expected .csv, .jsonl or .mcap"),
    };
    let mut input = BufReader::new(File::open(trace).context("open trace")?);
    let sibling = trace.with_file_name("run.json");
    let path = config.or_else(|| format.map(|_| sibling.as_path()));
    let bytes = path.map(fs::read).transpose().context("open run.json")?;
    let run = bytes.as_deref().map(legacy::parse_run).transpose()?;
    let mut report = if let Some(fmt) = format {
        let (run, observations) = legacy::read_table(run.unwrap(), &mut input, fmt)?;
        if let Some(r) = &mut replay {
            r.start(&run, &serde_json::from_slice(bytes.as_ref().unwrap())?);
            let streams = stream_index(&run.streams);
            for o in &observations {
                r.observe(streams[&o.id.stream_id], o, &[]);
            }
        }
        let mut engine = Engine::new(run, Limits::default(), inspect)?;
        for o in observations {
            engine.push(o)?;
        }
        engine.finish(None)?
    } else {
        let report = analyze_mcap(&mut input, run.clone(), inspect)?;
        if let Some(r) = replay {
            input.rewind()?;
            let streams = stream_index(&report.streams);
            let mut queues = BTreeMap::<u32, Pending>::new();
            capture::read_mcap(&mut input, |manifest, o| {
                if r.task.is_none() {
                    let raw = match &bytes {
                        Some(bytes) => serde_json::from_slice(bytes)?,
                        None => manifest.run_config.clone().context("missing run_config")?,
                    };
                    match &run {
                        Some(cfg) => r.start(cfg, &raw),
                        None => r.start(&legacy::parse_run(&serde_json::to_vec(&raw)?)?, &raw),
                    }
                }
                let s = streams
                    .get(&o.id.stream_id)
                    .context("MCAP stream changed during comparison")?;
                if s.role == Role::Stage {
                    let key = if is_root(s) { 0 } else { o.id.stream_id };
                    queues.entry(key).or_default().push(s, o, r, &report)?;
                }
                Ok(())
            })?;
            for q in queues.values_mut() {
                while !q.frames.is_empty() {
                    q.emit(r, &report);
                }
            }
        }
        report
    };
    input.rewind()?;
    report
        .input_sha256
        .insert("trace".into(), hash_reader(input)?);
    if let Some(config) = bytes {
        report
            .input_sha256
            .insert("config".into(), hash_reader(&config[..])?);
    }
    Ok(report)
}

fn stream_index(streams: &[Stream]) -> BTreeMap<u32, &Stream> {
    streams.iter().map(|s| (s.stream_id, s)).collect()
}

fn is_root(s: &Stream) -> bool {
    s.role == Role::Stage && s.upstream.is_empty()
}

// Native recordings can arrive out of order. Keep a bounded tail per lane, merging
// roots into one lane so they share an epoch origin. Never certify an unsorted digest.
type Key<'a> = (u32, u64, &'a str);
#[derive(Default)]
struct Pending<'a> {
    frames: BTreeMap<Key<'a>, (&'a Stream, Observation)>,
    bytes: usize,
    last: Option<Key<'a>>,
}

impl<'a> Pending<'a> {
    fn push(
        &mut self,
        s: &'a Stream,
        o: Observation,
        r: &mut Replay,
        report: &Report,
    ) -> Result<()> {
        let key = (o.id.epoch, o.id.seq, s.name.as_str());
        if self.last.as_ref().is_some_and(|k| k >= &key) {
            r.ordered = false;
        }
        self.bytes += o.buffered_bytes();
        ensure!(
            self.frames.insert(key, (s, o)).is_none(),
            "duplicate observation identity"
        );
        let limits = Limits::default();
        while self.frames.len() > limits.max_samples
            || self.bytes > limits.max_bytes
            || self
                .frames
                .first_key_value()
                .zip(self.frames.last_key_value())
                .is_some_and(|((_, (_, a)), (_, (_, b)))| {
                    a.t_source_ns.abs_diff(b.t_source_ns) > limits.max_span_ns
                })
        {
            self.emit(r, report);
        }
        Ok(())
    }

    fn emit(&mut self, r: &mut Replay, report: &Report) {
        let (key, (s, o)) = self.frames.pop_first().unwrap();
        self.last = Some(key);
        self.bytes -= o.buffered_bytes();
        r.observe(s, &o, &report.cycles);
    }
}

#[derive(Default)]
struct StageDigest {
    hash: Sha256,
    starts: BTreeMap<u32, i64>,
}

#[derive(Default)]
struct Replay {
    task: Option<plectrum_model::Task>,
    cycle_ids: BTreeMap<u32, String>,
    ordered: bool,
    roots: Sha256,
    stages: BTreeMap<String, StageDigest>,
    root_starts: BTreeMap<u32, i64>,
    cycles: BTreeMap<String, Sha256>,
    next_cycle: usize,
    closure_targets: BTreeMap<String, f64>,
    geometry: Option<serde_json::Value>,
}

impl Replay {
    fn start(&mut self, run: &Run, config: &serde_json::Value) {
        self.ordered = true;
        self.task = Some(run.task);
        self.cycle_ids.clone_from(&run.cycle_ids);
        for s in &run.streams {
            if s.role == Role::Stage && !is_root(s) {
                self.stages.insert(s.name.clone(), StageDigest::default());
            }
        }
        if config.get("stages").is_some() {
            self.geometry = Some(serde_json::json!([config["hand"], config["pair"]]));
        }
    }

    fn observe(&mut self, s: &Stream, o: &Observation, cycles: &[Cycle]) {
        if s.role != Role::Stage {
            return;
        }
        let epoch = o.id.epoch;
        if !is_root(s) {
            let stage = self.stages.get_mut(&s.name).unwrap();
            let start = *stage.starts.entry(epoch).or_insert(o.t_source_ns);
            hash_frame(&mut stage.hash, &s.name, o, start);
            return;
        }
        let start = *self.root_starts.entry(epoch).or_insert(o.t_source_ns);
        hash_frame(&mut self.roots, &s.name, o, start);

        // Tables name their epochs. Native recordings can have multiple
        // cycles per epoch, so use the boundaries determined by the engine.
        if s.name == "target"
            && cycles
                .get(self.next_cycle)
                .is_some_and(|c| c.first_target_ns == Some(o.t_source_ns))
        {
            self.next_cycle += 1;
        }
        let id = self
            .cycle_ids
            .get(&epoch)
            .or_else(|| self.next_cycle.checked_sub(1).map(|i| &cycles[i].cycle_id));
        if let Some(id) = id {
            hash_frame(
                self.cycles.entry(id.clone()).or_default(),
                &s.name,
                o,
                start,
            );
            if s.name == "target"
                && o.phase_hint == Some(Phase::Closure)
                && let Some(value) = o.payload.aperture()
            {
                self.closure_targets.insert(id.clone(), value);
            }
        }
    }
}

fn hash_frame(hash: &mut Sha256, name: &str, o: &Observation, start: i64) {
    hash.update((name.len() as u64).to_le_bytes());
    hash.update(name.as_bytes());
    hash.update(o.id.epoch.to_le_bytes());
    hash.update(o.id.seq.to_le_bytes());
    hash.update((i128::from(o.t_source_ns) - i128::from(start)).to_le_bytes());
    hash.update((o.payload.kind() as u16).to_le_bytes());
    hash.update(o.phase_hint.map_or(0, |p| p as u16).to_le_bytes());
    hash_payload(hash, &o.payload);
}

// Payload::values() projects tips onto aperture and flattens joint fields.
// Neither transformation is lossless enough for replay identity.
fn hash_payload(hash: &mut Sha256, payload: &Payload) {
    let mut values = |v: &[f64]| {
        hash.update((v.len() as u64).to_le_bytes());
        for &x in v {
            let bits = if x == 0.0 {
                0.0_f64.to_bits()
            } else {
                x.to_bits()
            };
            hash.update(bits.to_le_bytes());
        }
    };
    match payload {
        Payload::ScalarF64(x) => values(std::slice::from_ref(x)),
        Payload::TipsXyzMm(v) => values(v),
        Payload::F64Vector(v) => values(v),
        Payload::JointStateF64 { q, dq, effort } => {
            values(q);
            values(dq);
            values(effort);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hash_raw_coordinates_and_joint_fields_not_only_projected_values() {
        let digest = |payload| {
            let mut hash = Sha256::new();
            hash_payload(&mut hash, &payload);
            hash.finalize()
        };
        let a = Payload::TipsXyzMm([0., 0., 0., 1., 0., 0.]);
        let b = Payload::TipsXyzMm([0., 0., 0., 0., 1., 0.]);
        assert_eq!(a.values(), b.values());
        assert_ne!(digest(a), digest(b));
        let q = Payload::JointStateF64 {
            q: vec![1.],
            dq: vec![],
            effort: vec![],
        };
        let dq = Payload::JointStateF64 {
            q: vec![],
            dq: vec![1.],
            effort: vec![],
        };
        assert_eq!(q.values(), dq.values());
        assert_ne!(digest(q), digest(dq));
        assert_eq!(
            digest(Payload::F64Vector(vec![0., -0.])),
            digest(Payload::F64Vector(vec![-0., 0.]))
        );
    }
}
