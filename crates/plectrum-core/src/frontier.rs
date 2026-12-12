use crate::Point;
use plectrum_model::{Phase, Role, Run, report::*};
use std::collections::BTreeMap;

#[derive(Clone, Default, PartialEq)]
struct Path {
    last_pass: usize,
    missing: Vec<String>,
    failing: bool,
    ever_failed: bool,
    recovered: bool,
}

#[derive(Clone, Copy)]
enum Rule {
    Upper(f64),
    Lower(f64),
    Tracking(f64),
}
impl Rule {
    fn excess(self, value: f64, reference: f64) -> f64 {
        match self {
            Self::Upper(x) => value - x,
            Self::Lower(x) => x - value,
            Self::Tracking(x) => (value - reference).abs() - x,
        }
    }
    fn name(self, phase: Option<Phase>) -> (&'static str, f64) {
        match self {
            Self::Upper(x) if phase == Some(Phase::Hold) => ("hold_gap_exceeded", x),
            Self::Upper(x) => ("closure_gap_exceeded", x),
            Self::Lower(x) => ("release_gap_below_minimum", x),
            Self::Tracking(x) => ("tracking_error_exceeded", x),
        }
    }
}

pub struct Sample<'a> {
    pub run: &'a Run,
    pub points: &'a [Option<Point>],
    pub target: usize,
    pub cycle_id: &'a str,
    pub phase: Option<Phase>,
}
impl Sample<'_> {
    pub fn diagnose(&self, findings: &mut Vec<Finding>, last: &mut Vec<usize>) {
        let mut current = Vec::new();
        let target = self.points[self.target].as_ref().unwrap();
        for (channel, &reference) in target.values.iter().enumerate() {
            let c = &self.run.criteria;
            match self.phase {
                Some(Phase::Closure | Phase::Hold) if reference <= c.closed_max_mm.unwrap() => {
                    self.locate(
                        Rule::Upper(c.closed_max_mm.unwrap()),
                        channel,
                        reference,
                        &mut current,
                    );
                }
                Some(Phase::Release) if reference >= c.released_min_mm.unwrap() => {
                    self.locate(
                        Rule::Lower(c.released_min_mm.unwrap()),
                        channel,
                        reference,
                        &mut current,
                    );
                }
                _ => {}
            }
            self.locate(
                Rule::Tracking(c.tracking_max_mm),
                channel,
                reference,
                &mut current,
            );
        }
        // Keep the first observation and duration of a continuous episode.
        // A gap, new phase, different frontier or recovery opens a new episode.
        let mut next = Vec::with_capacity(current.len());
        for f in current {
            let previous = last.iter().copied().find(|&i| {
                let prev = &findings[i];
                prev.code == f.code
                    && prev.explained_by_contract == f.explained_by_contract
                    && prev.channel == f.channel
                    && prev.phase == f.phase
                    && prev.events == f.events
                    && prev.evidence == f.evidence
                    && prev.frontier.len() == f.frontier.len()
                    && prev.frontier.iter().zip(&f.frontier).all(|(a, b)| {
                        a.last_passing_stage == b.last_passing_stage
                            && a.first_failing_stage == b.first_failing_stage
                            && a.unobserved_stages == b.unobserved_stages
                    })
            });
            if let Some(i) = previous {
                findings[i].last_sample_id = f.sample_id;
                findings[i].sample_count += 1;
                next.push(i);
            } else {
                next.push(findings.len());
                findings.push(f);
            }
        }
        *last = next;
    }

    fn locate(&self, rule: Rule, ch: usize, reference: f64, out: &mut Vec<Finding>) {
        let streams = &self.run.streams;
        if !streams.iter().zip(self.points).any(|(s, p)| {
            s.role == Role::Stage
                && p.as_ref()
                    .is_some_and(|v| rule.excess(v.values[ch], reference) > 0.)
        }) {
            return;
        }
        let target = self.points[self.target].as_ref().unwrap();
        let mut paths: BTreeMap<u32, Vec<Path>> = BTreeMap::new();
        let mut frontier = Vec::new();
        let mut increments = Vec::new();
        let mut events = Vec::new();
        let mut source_rows = vec![target.row];
        let mut evidence = target.evidence;
        let mut first = None;
        let mut persists = None;
        for (i, s) in streams.iter().enumerate() {
            if s.role == Role::Feedback {
                continue;
            }
            if i == self.target {
                paths.insert(
                    s.stream_id,
                    vec![Path {
                        last_pass: i,
                        ..Default::default()
                    }],
                );
                continue;
            }
            let mut incoming = Vec::new();
            for parent in &s.upstream {
                for path in &paths[parent] {
                    if !incoming.contains(path) {
                        incoming.push(path.clone());
                    }
                }
            }
            let Some(p) = &self.points[i] else {
                for path in &mut incoming {
                    path.missing.push(s.name.clone());
                }
                paths.insert(s.stream_id, incoming);
                continue;
            };
            evidence = evidence.weakest(p.evidence);
            source_rows.push(p.row);
            let value = p.values[ch];
            let excess = rule.excess(value, reference);
            let fail = excess > 0.;
            for parent in &s.upstream {
                let j = streams.iter().position(|x| x.stream_id == *parent).unwrap();
                if let Some(prev) = &self.points[j] {
                    increments.push(Increment {
                        from: streams[j].name.clone(),
                        to: s.name.clone(),
                        delta_a: value - prev.values[ch],
                        evidence: prev.evidence.weakest(p.evidence),
                    });
                }
            }
            if s.name == "command" {
                persists = Some(fail && incoming.iter().any(|p| !p.recovered));
            }
            // A failed ancestor dominates a later failure at a merge. Keep distinct
            // missing intervals on the incoming paths to each minimal node.
            let minimal = fail && !incoming.iter().any(|path| path.ever_failed);
            let mut next = Vec::new();
            for mut path in incoming {
                if minimal {
                    first.get_or_insert((i, p));
                    frontier.push(Interval {
                        last_passing_stage: streams[path.last_pass].name.clone(),
                        first_failing_stage: s.name.clone(),
                        unobserved_stages: std::mem::take(&mut path.missing),
                        observed: value,
                        target_error: value - reference,
                        excess,
                    });
                }
                if fail != path.failing {
                    let kind = if !fail {
                        EventKind::Recovered
                    } else if path.ever_failed {
                        EventKind::ReEntered
                    } else {
                        EventKind::DeviationEntered
                    };
                    let event = Event {
                        stage: s.name.clone(),
                        kind,
                    };
                    if !events.contains(&event) {
                        events.push(event);
                    }
                }
                path.recovered |= path.failing && !fail;
                path.failing = fail;
                path.ever_failed |= fail;
                path.missing.clear();
                if !fail {
                    path.last_pass = i;
                }
                if !next.contains(&path) {
                    next.push(path);
                }
            }
            paths.insert(s.stream_id, next);
        }
        let Some((idx, p)) = first else { return };
        let (code, limit) = rule.name(self.phase);
        out.push(Finding {
            code,
            explained_by_contract: p.by_design,
            cross_chain: None,
            cycle_id: self.cycle_id.into(),
            sample_id: target.id.seq,
            last_sample_id: target.id.seq,
            sample_count: 1,
            phase: self.phase,
            channel: ch,
            stage: streams[idx].name.clone(),
            t_source_ns: p.t,
            reference: Some(reference),
            observed: p.values[ch],
            limit,
            frontier,
            increments,
            events,
            persists_to_command: persists,
            evidence,
            source_role: "trace",
            source_rows,
            hypotheses: vec![],
            root_cause: None,
        });
    }
}
