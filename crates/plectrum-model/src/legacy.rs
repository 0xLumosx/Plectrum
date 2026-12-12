//! v0.1 tables have explicit identities, even when clocks are unrelated.
//! Validate in file order, then replay by (cycle, sample, stage).
use crate::*;
use anyhow::{Context, bail};
use serde::de::DeserializeOwned;
use std::io::BufRead;

pub const SHARED_MONOTONIC: &str = "shared_monotonic";

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
enum Geometry {
    ApertureMm,
    TipsXyzMm,
}
#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
enum Clock {
    SharedMonotonic,
    PerStage,
}
#[derive(Deserialize)]
struct Config {
    schema: String,
    run_id: String,
    trial_id: String,
    task: Task,
    hand: String,
    pair: [String; 2],
    frame: String,
    geometry: Geometry,
    stages: Vec<String>,
    clock: Option<Clock>,
    sample_period_ms: Option<f64>,
    criteria: Criteria,
    #[serde(default)]
    provenance: Value,
    #[serde(default)]
    contact_mode: ContactMode,
    #[serde(default)]
    cross_chain_rules: Vec<CrossChainRule>,
}

fn json<T: DeserializeOwned>(bytes: &[u8]) -> Result<T> {
    let mut reader = serde_json::Deserializer::from_slice(bytes);
    let v = serde_path_to_error::deserialize(&mut reader)?;
    reader.end()?;
    Ok(v)
}

impl Config {
    fn run(self) -> Result<Run> {
        ensure!(
            self.schema == "plectrum.trace.v1",
            "schema must be plectrum.trace.v1"
        );
        ensure!(self.task == Task::Pinch, "task must be pinch");
        ensure!(
            !self.hand.is_empty()
                && self.pair[0] != self.pair[1]
                && self.pair.iter().all(|v| !v.is_empty()),
            "invalid hand or pair"
        );
        ensure!(!self.frame.is_empty(), "frame is required");
        let mut chain = self.stages.as_slice();
        if chain.last().is_some_and(|n| n == "feedback") {
            chain = &chain[..chain.len() - 1];
        }
        ensure!(
            chain.first().is_some_and(|n| n == "target")
                && chain.last().is_some_and(|n| n == "command")
                && !chain.iter().any(|n| n == "feedback"),
            "invalid stages"
        );
        let shared = matches!(self.clock, Some(Clock::SharedMonotonic));
        let mut warnings = Vec::new();
        if self.clock.is_none() {
            warnings.push("clock omitted, assuming per_stage".into());
        }
        let mut clocks = Vec::new();
        let mut streams = Vec::new();
        for (i, name) in self.stages.into_iter().enumerate() {
            let id = i as u32 + 1;
            let (clock_domain_id, clock_domain) = if shared {
                (0, SHARED_MONOTONIC.to_owned())
            } else {
                (id, name.clone())
            };
            if !shared || i == 0 {
                clocks.push(ClockDomain {
                    clock_domain_id,
                    clock_domain: clock_domain.clone(),
                    ref_domain: clock_domain.clone(),
                    offset_ns: 0,
                    uncertainty_ns: 0,
                    t_sample_ns: 0,
                });
            }
            let feedback = name == "feedback";
            streams.push(Stream {
                stream_id: id,
                name,
                role: if feedback {
                    Role::Feedback
                } else {
                    Role::Stage
                },
                payload_kind: match self.geometry {
                    Geometry::ApertureMm => PayloadKind::ScalarF64,
                    Geometry::TipsXyzMm => PayloadKind::TipsXyzMm,
                },
                unit: "mm".into(),
                frame: self.frame.clone(),
                clock_domain_id,
                clock_domain,
                upstream: if feedback || i == 0 {
                    vec![]
                } else {
                    vec![id - 1]
                },
                stamp_lineage: false,
                contract: None,
                joint_names: vec![],
                window: Window::default(),
            });
        }
        Ok(Run {
            run_id: self.run_id,
            trial_id: self.trial_id,
            task: self.task,
            streams,
            clocks,
            criteria: self.criteria,
            provenance: self.provenance,
            sample_period_ms: self.sample_period_ms,
            urdf_xml: None,
            tip_links: None,
            use_urdf_limits: false,
            cross_chain_rules: self.cross_chain_rules,
            contact_mode: self.contact_mode,
            cycle_ids: BTreeMap::new(),
            warnings,
        })
    }
}

pub fn parse_run(bytes: &[u8]) -> Result<Run> {
    let value: Value = json(bytes).context("run.json")?;
    let result = (|| {
        let mut run = if value.get("stages").is_some() {
            json::<Config>(bytes)?.run()?
        } else {
            json::<Run>(bytes)?
        };
        run.validate()?;
        Ok(run)
    })();
    result.map_err(|err: anyhow::Error| {
        let message = err.to_string();
        let line = String::from_utf8_lossy(bytes)
            .lines()
            .enumerate()
            .filter_map(|(n, line)| {
                let key = line.split('"').nth(1)?;
                (message.contains(key) || (key == "stages" && message.contains("duplicate stream")))
                    .then_some((key.len(), n + 1))
            })
            .max()
            .map_or(1, |(_, n)| n);
        anyhow::anyhow!("run.json line {line}: {message}")
    })
}

const XYZ: [&str; 6] = [
    "p1_x_mm", "p1_y_mm", "p1_z_mm", "p2_x_mm", "p2_y_mm", "p2_z_mm",
];
const KEYS: [&str; 5] = ["cycle_id", "sample_id", "t_ms", "stage", "phase"];

#[derive(Clone, Copy)]
pub enum Format {
    Csv,
    Jsonl,
}

struct Table {
    cycles: BTreeMap<String, u32>,
    rows: BTreeMap<(u32, u64, u32), Observation>,
}
impl Table {
    fn insert(&mut self, run: &Run, fields: &BTreeMap<String, String>, row: usize) -> Result<()> {
        let required = |k: &str| {
            fields
                .get(k)
                .filter(|s| !s.is_empty())
                .with_context(|| format!("{k} required"))
        };
        let number = |k: &str| -> Result<f64> {
            let x = required(k)?.parse::<f64>().with_context(|| k.to_owned())?;
            ensure!(x.is_finite(), "{k} non-finite");
            Ok(x)
        };
        let cycle = required("cycle_id")?;
        let sample = required("sample_id")?;
        ensure!(
            sample.bytes().all(|b| b.is_ascii_digit()),
            "sample_id must be a nonnegative integer"
        );
        let seq = sample.parse::<u64>().context("sample_id")?;
        let t = number("t_ms")? * 1e6;
        ensure!((0.0..i64::MAX as f64).contains(&t), "t_ms out of range");
        let name = required("stage")?;
        let s = run
            .stream(name)
            .with_context(|| format!("unknown stage {name}"))?;
        let phase_hint = match fields.get("phase").map(String::as_str).unwrap_or("") {
            "" if name != "target" => None,
            "approach" => Some(Phase::Approach),
            "closure" => Some(Phase::Closure),
            "hold" => Some(Phase::Hold),
            "release" => Some(Phase::Release),
            _ => bail!("invalid or missing phase"),
        };
        let epoch = self.cycles.len() as u32 + 1;
        let epoch = *self.cycles.entry(cycle.clone()).or_insert(epoch);
        let key = (epoch, seq, s.stream_id);
        ensure!(
            !self.rows.contains_key(&key),
            "duplicate (cycle_id, sample_id, stage)"
        );
        let payload = match s.payload_kind {
            PayloadKind::ScalarF64 => {
                ensure!(
                    !XYZ.iter().any(|k| fields.contains_key(*k)),
                    "mixed aperture_mm and tips_xyz_mm"
                );
                let a = number("aperture_mm")?;
                ensure!(a >= 0., "negative aperture_mm");
                Payload::ScalarF64(a)
            }
            PayloadKind::TipsXyzMm => {
                ensure!(
                    !fields.contains_key("aperture_mm"),
                    "mixed aperture_mm and tips_xyz_mm"
                );
                let mut xyz = [0.; 6];
                for (v, k) in xyz.iter_mut().zip(XYZ) {
                    *v = number(k)?;
                }
                let p = Payload::TipsXyzMm(xyz);
                ensure!(p.aperture().unwrap().is_finite(), "tips_xyz_mm overflow");
                p
            }
            _ => bail!("invalid legacy geometry"),
        };
        let id = ParentRef {
            stream_id: s.stream_id,
            epoch,
            seq,
        };
        let parents = if name == "target" {
            vec![]
        } else {
            vec![ParentRef {
                stream_id: run.stream("target").unwrap().stream_id,
                ..id
            }]
        };
        self.rows.insert(
            key,
            Observation {
                id,
                flags: 0,
                t_source_ns: t.round() as i64,
                t_emit_ns: None,
                t_ingest_ns: None,
                phase_hint,
                parents,
                payload,
                row,
            },
        );
        Ok(())
    }
}

pub fn read_table(
    mut run: Run,
    input: impl BufRead,
    format: Format,
) -> Result<(Run, Vec<Observation>)> {
    ensure!(
        run.task == Task::Pinch,
        "run.json task: legacy tables require pinch"
    );
    let mut table = Table {
        cycles: BTreeMap::new(),
        rows: BTreeMap::new(),
    };
    match format {
        Format::Csv => {
            let mut reader = csv::Reader::from_reader(input);
            let headers = reader
                .headers()
                .context("trace.csv line 1: header")?
                .clone();
            let mut seen = BTreeSet::new();
            for field in &headers {
                ensure!(
                    seen.insert(field),
                    "trace.csv line 1: duplicate header {field}"
                );
            }
            let geometry: &[&str] =
                if run.stream("target").unwrap().payload_kind == PayloadKind::TipsXyzMm {
                    &XYZ
                } else {
                    &["aperture_mm"]
                };
            for k in KEYS.iter().chain(geometry) {
                ensure!(seen.contains(*k), "trace.csv line 1: missing {k}");
            }
            for record in reader.records() {
                let record = record.map_err(|e| {
                    let row = e.position().map_or(1, |p| p.line());
                    let field = match e.kind() {
                        csv::ErrorKind::UnequalLengths { len, .. } => {
                            headers.get(*len as usize).unwrap_or("extra field")
                        }
                        csv::ErrorKind::Utf8 { err, .. } => {
                            headers.get(err.field()).unwrap_or("UTF-8")
                        }
                        _ => "record",
                    };
                    anyhow::anyhow!("trace.csv line {row}: {field}: {e}")
                })?;
                let row = record.position().unwrap().line() as usize;
                let fields = headers
                    .iter()
                    .zip(record.iter())
                    .map(|(k, v)| (k.into(), v.into()))
                    .collect();
                table
                    .insert(&run, &fields, row)
                    .with_context(|| format!("trace.csv line {row}"))?;
            }
        }
        Format::Jsonl => {
            for (i, line) in input.lines().enumerate() {
                let row = i + 1;
                let line =
                    line.map_err(|e| anyhow::anyhow!("trace.jsonl line {row}: UTF-8: {e}"))?;
                let object: BTreeMap<String, Value> =
                    json(line.as_bytes()).with_context(|| format!("trace.jsonl line {row}"))?;
                let mut fields = BTreeMap::new();
                for (k, v) in object {
                    let s = match (k.as_str(), v) {
                        ("phase", Value::Null) => String::new(),
                        ("cycle_id" | "phase" | "stage", Value::String(s)) => s,
                        ("cycle_id" | "sample_id" | "t_ms" | "aperture_mm", Value::Number(n)) => {
                            n.to_string()
                        }
                        (_, Value::Number(n)) if XYZ.contains(&k.as_str()) => n.to_string(),
                        _ if KEYS.contains(&k.as_str())
                            || k == "aperture_mm"
                            || XYZ.contains(&k.as_str()) =>
                        {
                            bail!("trace.jsonl line {row}: invalid {k}")
                        }
                        _ => continue,
                    };
                    fields.insert(k, s);
                }
                table
                    .insert(&run, &fields, row)
                    .with_context(|| format!("trace.jsonl line {row}"))?;
            }
        }
    }
    ensure!(!table.rows.is_empty(), "trace line 1: no observations");
    run.cycle_ids = table
        .cycles
        .into_iter()
        .map(|(name, id)| (id, name))
        .collect();
    Ok((run, table.rows.into_values().collect()))
}

/// Export a previously aligned table without inventing cycle IDs or phase tags.
pub fn write_csv(out: impl std::io::Write, run: &Run, rows: &[Observation]) -> Result<()> {
    let mut csv = csv::Writer::from_writer(out);
    let kind = run.stream("target").context("missing target")?.payload_kind;
    let geometry: &[&str] = match kind {
        PayloadKind::ScalarF64 => &["aperture_mm"],
        PayloadKind::TipsXyzMm => &XYZ,
        _ => bail!("unsupported legacy geometry"),
    };
    csv.write_record(KEYS.iter().chain(geometry))?;
    for o in rows {
        let s = run
            .streams
            .iter()
            .find(|s| s.stream_id == o.id.stream_id)
            .context("unknown stage")?;
        let cycle = run.cycle_ids.get(&o.id.epoch).context("missing cycle_id")?;
        ensure!(
            s.name != "target" || o.phase_hint.is_some(),
            "missing target phase"
        );
        ensure!(
            o.payload.kind() == kind
                && o.payload
                    .aperture()
                    .is_some_and(|x| x.is_finite() && x >= 0.),
            "invalid legacy payload"
        );
        let phase = serde_json::to_value(o.phase_hint)?;
        let mut row = vec![
            cycle.clone(),
            o.id.seq.to_string(),
            (o.t_source_ns as f64 / 1e6).to_string(),
            s.name.clone(),
            phase.as_str().unwrap_or("").into(),
        ];
        if let Payload::TipsXyzMm(v) = o.payload {
            row.extend(v.map(|x| x.to_string()));
        } else {
            row.push(o.payload.aperture().unwrap().to_string());
        }
        csv.write_record(row)?;
    }
    csv.flush()?;
    Ok(())
}
