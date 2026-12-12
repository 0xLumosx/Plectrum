use crate::Point;
use plectrum_model::{ParentRef, Phase, Stream, report::*};

#[derive(Default)]
pub(super) struct State {
    previous: Option<Point>,
    deviations: Vec<Option<i64>>,
}

pub(super) struct Sample<'a> {
    pub stream: &'a Stream,
    pub point: Point,
    pub input: Option<&'a Point>,
    pub min_duration_ns: u64,
    pub cycle: &'a str,
    pub phase: Option<Phase>,
}

/// Never select one of multiple explicit inputs to a filter as its unique request.
pub(super) fn request<'a>(
    samples: &'a [Point],
    parents: &[ParentRef],
    point: &Point,
    stamp: bool,
    comparable: bool,
) -> Option<&'a Point> {
    if !parents.is_empty() || stamp {
        let mut matches = samples.iter().filter(|p| {
            if parents.is_empty() {
                p.t == point.t
            } else {
                parents.contains(&p.id)
            }
        });
        let first = matches.next()?;
        return matches.next().is_none().then_some(first);
    }
    if !comparable {
        return None;
    }
    let end = samples.partition_point(|p| p.time <= point.time);
    let last = samples[..end].last()?;
    if end > 1 && samples[end - 2].time == last.time {
        return None;
    }
    Some(last)
}

impl State {
    pub fn check(
        &mut self,
        sample: Sample<'_>,
        stats: &mut StreamStats,
        findings: &mut Vec<Finding>,
    ) -> bool {
        let Sample {
            stream,
            point,
            input,
            min_duration_ns,
            cycle,
            phase,
        } = sample;
        let c = stream.contract.as_ref().unwrap();
        // Re-anchor even after a violation. Never integrate the prediction.
        let prev = self
            .previous
            .take()
            .filter(|p| p.id.epoch == point.id.epoch && p.t <= point.t);
        let point = self.previous.insert(point);
        let prev = prev.as_ref();
        if prev.is_none() {
            self.deviations = vec![None; point.values.len()];
        }
        let dt = prev.map(|p| point.t.abs_diff(p.t) as f64 / 1e9);
        let step = |ch: usize| c.r_max.as_ref().zip(dt).map(|(r, dt)| r[ch] * dt);
        let bounds = |ch: usize| {
            c.bounds
                .as_ref()
                .map_or([f64::NEG_INFINITY, f64::INFINITY], |b| b[ch])
        };
        let mut violation = |code, ch, observed, limit, reference, source: Option<&Point>| {
            let mut f = point.finding(code, cycle, stream, phase, ch);
            f.observed = observed;
            f.limit = limit;
            f.reference = reference;
            if let Some(p) = source {
                f.source_rows.insert(0, p.row);
                f.evidence = f.evidence.weakest(p.evidence);
            }
            stats.contract_violations += 1;
            findings.push(f);
        };
        // Both constraints apply independently, including when y == u.
        let mut hard = false;
        for (ch, &y) in point.values.iter().enumerate() {
            if let (Some(p), Some(step)) = (prev, step(ch)) {
                let change = (y - p.values[ch]).abs();
                if change > step + c.tol {
                    violation(
                        "contract_overspeed",
                        ch,
                        change,
                        step + c.tol,
                        Some(p.values[ch]),
                        Some(p),
                    );
                    hard = true;
                }
            }
            let [lo, hi] = bounds(ch);
            if y < lo - c.tol || y > hi + c.tol {
                violation(
                    "contract_out_of_bounds",
                    ch,
                    y,
                    if y < lo { lo - c.tol } else { hi + c.tol },
                    None,
                    None,
                );
                hard = true;
            }
        }
        let Some(request) = input.filter(|_| !hard) else {
            self.deviations.fill(None);
            return false;
        };
        let mut explained = false;
        let mut classified = true;
        for (ch, &y) in point.values.iter().enumerate() {
            let pending = &mut self.deviations[ch];
            let u = request.values[ch];
            if (y - u).abs() <= c.tol {
                *pending = None;
                continue;
            }
            let [lo, hi] = bounds(ch);
            let expected = match (prev, step(ch)) {
                (Some(p), Some(step)) => {
                    let last = p.values[ch];
                    last + (u - last).clamp(-step, step)
                }
                _ if c.r_max.is_some() => {
                    classified = false;
                    continue;
                }
                _ => u,
            }
            .clamp(lo, hi);
            if (y - expected).abs() <= c.tol {
                *pending = None;
                explained = true;
                continue;
            }
            classified = false;
            let elapsed = point.t.abs_diff(*pending.get_or_insert(point.t));
            // The lag allowance applies only to unexplained deviations.
            if elapsed >= min_duration_ns
                && c.max_lag_ns.is_none_or(|lag| lag == 0 || elapsed > lag)
            {
                violation(
                    "contract_unexplained_deviation",
                    ch,
                    y,
                    c.tol,
                    Some(expected),
                    Some(request),
                );
            }
        }
        if classified {
            if explained {
                stats.by_design_samples += 1;
                return true;
            }
            stats.tracking_samples += 1;
        }
        false
    }
}
