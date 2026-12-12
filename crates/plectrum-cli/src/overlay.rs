//! Derived events only. The input recording is never opened for writing.
use anyhow::{Context, Result};
use mcap::{WriteOptions, records::MessageHeader};
use plectrum_model::report::{AssociationBasis, Evidence, Report, ValueOrigin, Verdict};
use serde_json::{Value, json};
use std::{collections::BTreeMap, fs::File, path::Path};

struct Marker<'a> {
    start: i128,
    end: i128,
    cycle: &'a str,
    stage: &'a str,
    code: &'a str,
    frontier: String,
    explained: bool,
    evidence: Evidence,
    level: u8,
    detail: String,
}

fn markers(report: &Report) -> Vec<Marker<'_>> {
    let mut result = Vec::new();
    for f in &report.findings {
        let frontier = f
            .frontier
            .iter()
            .map(|i| format!("{} → {}", i.last_passing_stage, i.first_failing_stage))
            .collect::<Vec<_>>()
            .join(", ");
        result.push(Marker {
            start: f.t_source_ns.into(),
            end: f.t_source_ns.into(),
            cycle: &f.cycle_id,
            stage: &f.stage,
            code: f.code,
            detail: format!(
                "sample {} · observed {} · limit {} · {frontier}",
                f.sample_id, f.observed, f.limit
            ),
            frontier,
            explained: f.explained_by_contract,
            evidence: f.evidence,
            level: if f.explained_by_contract { 2 } else { 4 },
        });
    }
    for c in &report.cycles {
        for (timing, rule) in c.cross_chain.iter().zip(&report.cross_chain_rules) {
            if timing.status != Verdict::Fail {
                continue;
            }
            // The second milestone triggers the failure. A missing first hit
            // gives no end time, so emit a point instead of inventing a span.
            let start = timing.t_second_ns.unwrap();
            result.push(Marker {
                start,
                end: timing.t_first_ns.unwrap_or(start).max(start),
                cycle: &c.cycle_id,
                stage: &rule.second_stream,
                code: "cross_chain_timing_violated",
                frontier: format!("{} → {}", rule.first_stream, rule.second_stream),
                explained: false,
                evidence: Evidence {
                    value_origin: ValueOrigin::Derived,
                    association_basis: AssociationBasis::Inferred,
                },
                level: 4,
                detail: format!(
                    "{} · margin {} ms · required {} ms",
                    timing.name,
                    timing
                        .measured_margin_ms
                        .map_or_else(|| "unknown".into(), |x| x.to_string()),
                    timing.min_margin_ns as f64 / 1e6
                ),
            });
        }
    }
    // Aggregate counters carry no sample timestamp. Anchor them at the first
    // target and leave cycle_id empty so they cannot be mistaken for point evidence.
    let anchor = report
        .cycles
        .iter()
        .filter_map(|c| c.first_target_ns)
        .min()
        .unwrap_or(0);
    for (name, s) in &report.coverage.streams {
        if s.by_design_samples > 0 || s.seq_gaps > 0 {
            result.push(Marker {
                start: anchor.into(),
                end: anchor.into(),
                cycle: "",
                stage: name,
                code: if s.seq_gaps > 0 {
                    "seq_gaps"
                } else {
                    "by_design"
                },
                frontier: String::new(),
                explained: s.explained_by_contract,
                evidence: Evidence {
                    value_origin: ValueOrigin::Derived,
                    association_basis: AssociationBasis::SingleStream,
                },
                level: if s.seq_gaps > 0 { 3 } else { 2 },
                detail: format!(
                    "stream summary · by_design_samples={} · seq_gaps={}",
                    s.by_design_samples, s.seq_gaps
                ),
            });
        }
    }
    result.sort_by_key(|m| m.start);
    result
}

fn time(ns: u64) -> Value {
    json!({"sec":ns / 1_000_000_000, "nsec":ns % 1_000_000_000})
}

pub(super) fn write(path: &Path, report: &Report) -> Result<()> {
    let file = File::create_new(path).context("create --foxglove-overlay (refusing overwrite)")?;
    let mut writer = WriteOptions::new().compression(None).create(file)?;
    let stamp = json!({"type":"object","title":"time","required":["sec","nsec"],
        "properties":{"sec":{"type":"integer","minimum":0},"nsec":{"type":"integer","minimum":0,"maximum":999999999}}});
    let mut duration = stamp.clone();
    duration["title"] = json!("duration");
    let mut channel = |topic: &str, name: &str, schema: Value| -> Result<u16> {
        let schema = writer.add_schema(name, "jsonschema", &serde_json::to_vec(&schema)?)?;
        Ok(writer.add_channel(schema, topic, "json", &BTreeMap::new())?)
    };
    let events = channel(
        "/plectrum/events",
        "foxglove.Event",
        json!({
            "title":"foxglove.Event","type":"object","required":["start_time","end_time","metadata","timestamp","duration"],
            "properties":{"start_time":stamp,"end_time":stamp,"timestamp":stamp,"duration":duration,
            "metadata":{"type":"array","items":{"type":"object","title":"foxglove.KeyValuePair","required":["key","value"],
                "properties":{"key":{"type":"string"},"value":{"type":"string"}}}}}
        }),
    )?;
    let logs = channel(
        "/plectrum/log",
        "foxglove.Log",
        json!({
            "title":"foxglove.Log","type":"object","required":["timestamp","level","message","name","file","line"],
            "properties":{"timestamp":stamp,"level":{"type":"integer","minimum":0,"maximum":5},
            "message":{"type":"string"},"name":{"type":"string"},"file":{"type":"string"},"line":{"type":"integer","minimum":0}}
        }),
    )?;
    for (i, m) in markers(report).into_iter().enumerate() {
        let start = u64::try_from(m.start).context("invalid MCAP event time")?;
        let end = u64::try_from(m.end).context("invalid MCAP event end")?;
        let metadata = json!([
            {"key":"run_id","value":report.run_id},{"key":"cycle_id","value":m.cycle},
            {"key":"code","value":m.code},{"key":"stage","value":m.stage},
            {"key":"frontier","value":m.frontier},{"key":"explained_by_contract","value":m.explained.to_string()},
            {"key":"value_origin","value":m.evidence.value_origin},{"key":"association_basis","value":m.evidence.association_basis},
            {"key":"detail","value":m.detail}
        ]);
        let event = json!({"start_time":time(start),"end_time":time(end),"timestamp":time(start),"duration":time(end-start),"metadata":metadata});
        let log = json!({"timestamp":time(start),"level":m.level,"name":format!("plectrum/{}",m.stage),"file":"","line":0,
            "message":format!("{} · {} · {} · {}",report.run_id,m.cycle,m.code,m.detail)});
        for (channel_id, data) in [(events, event), (logs, log)] {
            writer.write_to_known_channel(
                &MessageHeader {
                    channel_id,
                    sequence: i as u32,
                    log_time: start,
                    publish_time: start,
                },
                &serde_json::to_vec(&data)?,
            )?;
        }
    }
    writer.finish()?;
    Ok(())
}
