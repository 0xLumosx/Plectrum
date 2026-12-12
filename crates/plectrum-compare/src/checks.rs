use crate::{RunFacts, Violation};
use plectrum_model::{
    Stream,
    report::{Report, Verdict},
};
use std::collections::BTreeSet;

pub(super) fn incompatible(a: &RunFacts, b: &RunFacts) -> Vec<String> {
    differences(a, b, true)
}

pub(super) fn experimental(a: &RunFacts, b: &RunFacts) -> Vec<String> {
    differences(a, b, false)
}

fn differences(a: &RunFacts, b: &RunFacts, strict: bool) -> Vec<String> {
    let (left, right) = (&a.report, &b.report);
    let mut reasons = Vec::new();
    for (differs, name) in [
        (strict && left.trial_id != right.trial_id, "trial_id"),
        (a.task != b.task, "task"),
        (left.criteria != right.criteria, "criteria"),
        (left.contact_mode != right.contact_mode, "contact_mode"),
        (
            left.cross_chain_rules != right.cross_chain_rules,
            "cross_chain_rules",
        ),
        (left.tip_links != right.tip_links, "tip_links"),
        (left.urdf_sha256 != right.urdf_sha256, "urdf_xml"),
        (
            (!strict || (a.geometry.is_some() && b.geometry.is_some())) && a.geometry != b.geometry,
            "hand or pair",
        ),
        (
            strict && a.root_input_sha256 != b.root_input_sha256,
            "root_input_sha256",
        ),
    ] {
        if differs {
            reasons.push(format!("{name} differs"));
        }
    }

    for (side, facts) in [("baseline", a), ("candidate", b)] {
        let r = &facts.report;
        if !strict && r.trial_id.trim().is_empty() {
            reasons.push(format!("{side}: missing trial_id"));
        }
        for key in [
            "source_id",
            "initial_state_id",
            "model_id",
            "fixed_config_id",
        ] {
            if !strict && matches!(key, "source_id" | "initial_state_id") {
                continue;
            }
            if r.provenance[key]
                .as_str()
                .is_none_or(|s| s.trim().is_empty())
            {
                reasons.push(format!("{side}: missing provenance.{key}"));
            }
        }
        if !facts.ordered {
            reasons.push(format!(
                "{side}: replay order exceeds bounded reorder window"
            ));
        }
        if r.coverage.targets == 0 || r.cycles.is_empty() {
            reasons.push(format!("{side}: no root input"));
        }
        for c in &r.cycles {
            if c.first_target_ns.is_none() || !facts.cycle_input_sha256.contains_key(&c.cycle_id) {
                reasons.push(format!("{side}: cycle {} has no root input", c.cycle_id));
            }
        }
    }
    let keys = [&left.provenance, &right.provenance]
        .into_iter()
        .filter_map(|p| p.as_object())
        .flat_map(|m| m.keys())
        .collect::<BTreeSet<_>>();
    for key in keys {
        if !strict
            && matches!(
                key.as_str(),
                "trial_id" | "source_id" | "initial_state_id" | "root_input_sha256" | "cycle_count"
            )
        {
            continue;
        }
        if !matches!(key.as_str(), "run_id" | "variant")
            && left.provenance.get(key) != right.provenance.get(key)
        {
            reasons.push(format!("provenance.{key} differs"));
        }
    }
    let (x, y) = (a.cycles(), b.cycles());
    if x.len() != left.cycles.len() {
        reasons.push("baseline: duplicate cycle_id".into());
    }
    if y.len() != right.cycles.len() {
        reasons.push("candidate: duplicate cycle_id".into());
    }
    if strict {
        for id in x.keys() {
            if !y.contains_key(*id) {
                reasons.push(format!("candidate: missing cycle_id {id}"));
            } else if a.cycle_input_sha256.get(*id) != b.cycle_input_sha256.get(*id) {
                reasons.push(format!("cycle {id}: root_input_sha256 differs"));
            }
        }
        for id in y.keys().filter(|k| !x.contains_key(*k)) {
            reasons.push(format!("baseline: missing cycle_id {id}"));
        }
    }
    let upstream = |s: &Stream, r: &Report| {
        r.streams
            .iter()
            .filter(|u| s.upstream.contains(&u.stream_id))
            .map(|u| u.name.clone())
            .collect::<BTreeSet<_>>()
    };
    for s in &left.streams {
        let Some(t) = right.streams.iter().find(|t| s.name == t.name) else {
            reasons.push(format!("candidate: missing stream {}", s.name));
            continue;
        };
        for (changed, field) in [
            (s.role != t.role, "role"),
            (s.unit != t.unit, "unit"),
            (s.frame != t.frame, "frame"),
            (s.payload_kind != t.payload_kind, "payload_kind"),
            (s.joint_names != t.joint_names, "joint_names"),
            (s.window != t.window, "window"),
            (upstream(s, left) != upstream(t, right), "upstream"),
        ] {
            if changed {
                reasons.push(format!("stream {}: {field} differs", s.name));
            }
        }
    }
    for s in &right.streams {
        if !left.coverage.streams.contains_key(&s.name) {
            reasons.push(format!("baseline: missing stream {}", s.name));
        }
    }
    reasons
}

pub(super) fn coverage(a: &Report, b: &Report) -> Vec<String> {
    let mut issues = Vec::new();
    if b.summary.evaluable < a.summary.evaluable {
        issues.push(format!(
            "evaluable cycles: {} -> {}",
            a.summary.evaluable, b.summary.evaluable
        ));
    }
    if b.coverage.targets < a.coverage.targets {
        issues.push(format!(
            "targets: {} -> {}",
            a.coverage.targets, b.coverage.targets
        ));
    }
    if b.capture_complete == Some(false) && a.capture_complete != Some(false) {
        issues.push("candidate: capture_complete=false".into());
    }
    if b.container_truncated && !a.container_truncated {
        issues.push("candidate: container_truncated".into());
    }
    for (name, x) in &a.coverage.streams {
        let Some(y) = b.coverage.streams.get(name) else {
            if x.samples > 0 {
                issues.push(format!("{name}: stream missing"));
            }
            continue;
        };
        if y.match_rate < x.match_rate {
            issues.push(format!(
                "{name}: match_rate {}/{} -> {}/{}",
                x.matched, a.coverage.targets, y.matched, b.coverage.targets
            ));
        }
        if y.samples < x.samples {
            issues.push(format!("{name}: samples {} -> {}", x.samples, y.samples));
        }
        for (label, before, after) in [
            ("seq_gaps", x.seq_gaps, y.seq_gaps),
            ("late", x.late as u64, y.late as u64),
            ("evicted", x.evicted as u64, y.evicted as u64),
        ] {
            if after > before {
                issues.push(format!("{name}: {label} {before} -> {after}"));
            }
        }
    }
    issues
}

pub(super) fn violations(r: &Report) -> BTreeSet<Violation> {
    let mut events: BTreeSet<_> = r
        .findings
        .iter()
        .filter(|f| !f.explained_by_contract)
        .map(|f| Violation {
            cycle_id: f.cycle_id.clone(),
            stage: f.stage.clone(),
            code: f.code,
            channel: f.channel,
            sample_id: Some(f.sample_id),
            rule: f.cross_chain.as_ref().map(|timing| timing.name.clone()),
        })
        .collect();
    // Window-level failures (notably hold range) need not have a point finding.
    for c in &r.cycles {
        for (code, status) in [
            ("tracking", c.command.tracking),
            ("approach", c.command.approach),
            ("closure", c.command.closure),
            ("hold", c.command.hold),
            ("release", c.command.release),
        ] {
            if status == Verdict::Fail {
                events.insert(Violation {
                    cycle_id: c.cycle_id.clone(),
                    stage: "command".into(),
                    code,
                    channel: 0,
                    sample_id: None,
                    rule: None,
                });
            }
        }
    }
    events
}

#[cfg(test)]
mod tests {
    use super::*;
    use plectrum_core::{Engine, Limits, demo::demo};

    #[test]
    fn loss_counters_are_independent_of_matched_totals() {
        let report = || {
            let (run, frames) = demo();
            let mut engine = Engine::new(run, Limits::default(), false).unwrap();
            for o in frames {
                engine.push(o).unwrap();
            }
            engine.finish(None).unwrap()
        };
        let baseline = report();
        let mut candidate = report();
        let command = candidate.coverage.streams.get_mut("command").unwrap();
        command.seq_gaps += 1;
        command.late += 2;
        command.evicted += 3;
        let issues = coverage(&baseline, &candidate);
        for name in ["seq_gaps", "late", "evicted"] {
            assert!(issues.iter().any(|issue| issue.contains(name)));
        }
        assert!(coverage(&candidate, &baseline).is_empty());
    }
}
