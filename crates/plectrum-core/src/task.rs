use crate::Point;
use Phase::*;
use Verdict::*;
use plectrum_model::{Criteria, Phase, Role, Run, Task, report::*};

#[derive(Default)]
pub struct Phases {
    pub current: Option<Phase>,
    pub derived: bool,
    pub disagreement: bool,
    invalid: bool,
    closed_since: Option<i64>,
    last: f64,
}
impl Phases {
    pub fn advance(&mut self, target: &Point, hint: Option<Phase>, c: &Criteria) -> Phase {
        let a = target.values[0];
        let closed = c.closed_max_mm.unwrap();
        let released = c.released_min_mm.unwrap();
        let inferred = match self.current {
            None if a >= released => Approach,
            None => Closure,
            Some(Approach) if a < released - c.hysteresis_mm => Closure,
            Some(Closure)
                if a <= closed
                    && self.closed_since.is_some_and(|t| {
                        target.t >= t && (target.t - t) as u64 >= c.phase_min_duration_ns
                    }) =>
            {
                Hold
            }
            Some(Hold) if a > closed + c.hysteresis_mm => Release,
            Some(prev) => prev,
        };
        self.derived |= hint.is_none();
        let phase = hint.unwrap_or(inferred);
        self.disagreement |= phase != inferred;
        if let Some(prev) = self.current {
            self.invalid |= phase < prev
                || phase as u16 > prev as u16 + 1
                || (phase == Hold && prev == Closure && self.last > closed);
        } else {
            self.invalid = phase != Approach;
        }
        self.invalid |= phase == Hold && a > closed;
        if phase == Closure && a <= closed {
            self.closed_since.get_or_insert(target.t);
        } else {
            self.closed_since = None;
        }
        self.current = Some(phase);
        self.last = a;
        phase
    }
    pub fn valid(&self, run: &Run) -> bool {
        run.task == Task::Tracking
            || (!self.invalid
                && self.current == Some(Release)
                && self.last >= run.criteria.released_min_mm.unwrap())
    }
    pub fn next_cycle(
        &self,
        run: &Run,
        target: &Point,
        hint: Option<Phase>,
        next: Option<f64>,
    ) -> bool {
        self.current == Some(Release)
            && (hint == Some(Approach)
                || (hint.is_none()
                    && self.last >= run.criteria.released_min_mm.unwrap()
                    && target.values[0] >= run.criteria.released_min_mm.unwrap()
                    && next.is_some_and(|a| {
                        a < run.criteria.released_min_mm.unwrap() - run.criteria.hysteresis_mm
                    })))
    }
}

#[derive(Default)]
struct Arrival {
    target: Option<(i128, Option<u64>)>,
    output: Option<(i128, Option<u64>)>,
    gap: bool,
}
impl Arrival {
    fn measure(&self, u: Option<u64>, evidence: Evidence) -> Option<Crossing> {
        if self.gap {
            return None;
        }
        let (a, dt) = self.target?;
        let (b, ds) = self.output?;
        Some(Crossing {
            delta_ms: (b - a) as f64 / 1e6,
            uncertainty_ns: u?,
            target_interval_ns: dt,
            output_interval_ns: ds,
            evidence,
        })
    }
}

#[derive(Default)]
pub struct Evaluation {
    metrics: Metrics,
    pub(super) contact: crate::contact::Contact,
    noncontact_tracking_failure: bool,
    approach_sum: f64,
    approach_missing: bool,
    hold_missing: bool,
    hold_count: usize,
    hold_first: f64,
    hold_last: f64,
    pending: Option<(i64, bool)>,
    above: bool,
    closure: Arrival,
    release: Arrival,
    prev_target: Option<i64>,
    prev_output: Option<i64>,
    bad_clock: bool,
    pub degraded: bool,
}

fn verdict(failed: bool, missing: bool) -> Verdict {
    if failed {
        Fail
    } else if missing {
        Inconclusive
    } else {
        Pass
    }
}

impl Evaluation {
    /// Every raw output assigned to the hold interval visits this state machine once.
    pub fn raw(&mut self, p: &Point, phase: Phase, c: &Criteria) -> Option<&'static str> {
        let m = &mut self.metrics;
        let x = p.values[0];
        let limit = c.closed_max_mm.unwrap();
        if matches!(phase, Closure | Hold) && x <= limit {
            m.closed_observed = true;
        }
        if phase != Hold {
            return None;
        }
        m.hold_evidence = Some(
            m.hold_evidence
                .map_or(p.evidence, |e| e.weakest(p.evidence)),
        );
        if self.hold_count == 0 {
            self.hold_first = x;
        }
        self.hold_count += 1;
        self.hold_last = x;
        m.hold_min_mm = Some(m.hold_min_mm.unwrap_or(x).min(x));
        m.hold_max_mm = Some(m.hold_max_mm.unwrap_or(x).max(x));
        if self.above {
            if x <= limit - c.hysteresis_mm {
                self.above = false;
            }
            return None;
        }
        if x <= limit {
            self.pending = None;
            return None;
        }
        let (t, was_closed) = *self.pending.get_or_insert((p.t, m.closed_observed));
        if p.t < t || ((p.t - t) as u64) < c.min_duration_ns {
            return None;
        }
        self.above = true;
        self.pending = None;
        m.sustained_violations += 1;
        m.unexpected_openings += usize::from(was_closed);
        Some(if was_closed {
            "unexpected_opening"
        } else {
            "sustained_hold_violation"
        })
    }

    pub fn track(
        &mut self,
        target: &Point,
        output: Option<&Point>,
        phase: Option<Phase>,
        c: &Criteria,
    ) {
        let m = &mut self.metrics;
        let prev_t = self.prev_target.replace(target.t);
        self.bad_clock |= prev_t.is_some_and(|t| target.t <= t);
        let Some(p) = output else {
            m.missing += 1;
            match phase {
                Some(Approach) => self.approach_missing = true,
                Some(Closure) => {
                    m.closure_final_mm = None;
                    self.closure.gap = true;
                }
                Some(Hold) => self.hold_missing = true,
                Some(Release) => {
                    m.release_final_mm = None;
                    self.release.gap = true;
                }
                None => {}
            }
            return;
        };
        let prev_o = self.prev_output.replace(p.t);
        self.bad_clock |= prev_o.is_some_and(|t| p.t <= t);
        m.matched += 1;
        let evidence = p.evidence.weakest(target.evidence);
        m.evidence = Some(m.evidence.map_or(evidence, |e| e.weakest(evidence)));
        m.max_abs_error.resize(target.values.len(), 0.);
        for ((peak, value), reference) in m
            .max_abs_error
            .iter_mut()
            .zip(&p.values)
            .zip(&target.values)
        {
            *peak = peak.max((value - reference).abs());
        }
        let (x, r) = (p.values[0], target.values[0]);
        if matches!(phase, Some(Approach | Release)) && (x - r).abs() > c.tracking_max_mm {
            self.noncontact_tracking_failure = true;
        }
        let (crossing, t_hit, o_hit) = match phase {
            Some(Approach) => {
                let err = (x - r).abs();
                m.approach_matched += 1;
                self.approach_sum += err;
                m.approach_max_error_mm = Some(m.approach_max_error_mm.unwrap_or(0.).max(err));
                return;
            }
            Some(Closure) => {
                m.closure_min_mm = Some(m.closure_min_mm.unwrap_or(x).min(x));
                m.closure_final_mm = Some(x);
                let limit = c.closed_max_mm.unwrap();
                (&mut self.closure, r <= limit, x <= limit)
            }
            Some(Release) => {
                m.release_final_mm = Some(x);
                let limit = c.released_min_mm.unwrap();
                (&mut self.release, r >= limit, x >= limit)
            }
            _ => return,
        };
        if t_hit {
            crossing
                .target
                .get_or_insert((target.time, prev_t.map(|t| t.abs_diff(target.t))));
        }
        if o_hit {
            crossing
                .output
                .get_or_insert((p.time, prev_o.map(|t| t.abs_diff(p.t))));
        }
    }

    pub fn finish(mut self, run: &Run, index: usize, valid: bool) -> Metrics {
        let c = &run.criteria;
        let m = &mut self.metrics;
        m.tracking = verdict(
            m.max_abs_error.iter().any(|x| *x > c.tracking_max_mm),
            m.missing > 0 || m.matched == 0,
        );
        if m.missing > 0 {
            m.unavailable.push("unmatched target samples".into());
        }
        let mut checks = vec![m.tracking];
        if run.task == Task::Pinch {
            if m.approach_matched > 0 {
                m.approach_mae_mm = Some(self.approach_sum / m.approach_matched as f64);
            }
            m.approach = verdict(
                m.approach_max_error_mm
                    .is_some_and(|x| x > c.tracking_max_mm),
                self.approach_missing || m.approach_matched == 0,
            );
            m.closure = verdict(
                m.closure_final_mm
                    .is_some_and(|x| x > c.closed_max_mm.unwrap()),
                m.closure_final_mm.is_none(),
            );
            m.release = verdict(
                m.release_final_mm
                    .is_some_and(|x| x < c.released_min_mm.unwrap()),
                m.release_final_mm.is_none(),
            );
            if self.hold_count >= 2 {
                m.hold_peak_to_peak_mm = Some(m.hold_max_mm.unwrap() - m.hold_min_mm.unwrap());
                m.hold_drift_mm = Some(self.hold_last - self.hold_first);
            } else {
                m.unavailable.push("hold range requires two samples".into());
            }
            m.hold = verdict(
                m.sustained_violations > 0
                    || m.hold_peak_to_peak_mm
                        .is_some_and(|v| v > c.hold_range_max_mm.unwrap()),
                self.hold_count < 2 || self.hold_missing,
            );
            if valid
                && !self.degraded
                && !self.hold_missing
                && !m.closed_observed
                && self.hold_count >= 2
                && self.contact.consistent()
            {
                m.closure_state = Some("blocked_contact_consistent");
                m.sustained_violations = 0;
                m.closure = Pass;
                m.hold = verdict(
                    m.hold_peak_to_peak_mm.unwrap() > c.hold_range_max_mm.unwrap(),
                    false,
                );
                // Retain the measured tracking error, but do not require free-space
                // closure through an object. Approach and release remain required.
                checks[0] = verdict(self.noncontact_tracking_failure, m.missing > 0);
            }
            checks.extend([m.approach, m.closure, m.release, m.hold]);
            let u = run.uncertainty(run.stream("target").unwrap(), &run.streams[index]);
            if self.bad_clock || self.degraded {
                m.unavailable
                    .push("timing unavailable due to clock regression or data loss".into());
            } else if u.is_none() {
                m.unavailable.push("incomparable clocks".into());
            } else if let Some(e) = m.evidence {
                m.closure_delay = self.closure.measure(u, e);
                m.release_delay = self.release.measure(u, e);
                if m.closure_delay.is_none() {
                    m.unavailable
                        .push("closure crossing missing or interrupted".into());
                }
                if m.release_delay.is_none() {
                    m.unavailable
                        .push("release crossing missing or interrupted".into());
                }
            }
        }
        m.status = verdict(checks.contains(&Fail), checks.contains(&Inconclusive));
        if !valid || self.degraded {
            m.status = Inconclusive;
            m.unavailable.push(
                if !valid {
                    "invalid or interrupted target"
                } else {
                    "window degraded by data loss"
                }
                .into(),
            );
        }
        self.metrics
    }
}

pub fn evaluated(role: Role, name: &str) -> bool {
    role == Role::Feedback || name == "command"
}
