use crate::{Limits, Point};
use plectrum_model::{ContactMode, Payload, Phase};

#[derive(Default)]
pub(super) struct Contact {
    approach: Vec<Vec<f64>>,
    thresholds: Vec<(f64, f64)>,
    last: Option<(i64, f64)>,
    invalid: bool,
    stalled: bool,
}

fn median(xs: &mut [f64]) -> f64 {
    xs.sort_unstable_by(f64::total_cmp);
    (xs[(xs.len() - 1) / 2] + xs[xs.len() / 2]) * 0.5
}

impl Contact {
    pub fn observe(
        &mut self,
        mode: ContactMode,
        p: &Point,
        phase: Phase,
        payload: &Payload,
        limits: Limits,
    ) {
        let ContactMode::Object {
            width_mm,
            min_load_delta,
            stall_vel_eps,
        } = mode
        else {
            return;
        };
        let Payload::JointStateF64 { dq, effort, .. } = payload else {
            return;
        };
        if self.invalid || phase == Phase::Release {
            return;
        }
        let x = p.values[0];
        let last = self.last.replace((p.t, x));
        if phase == Phase::Approach {
            if effort.is_empty() {
                return;
            }
            if self.approach.is_empty() {
                self.approach = vec![vec![]; effort.len()];
            }
            let count = self.approach[0].len();
            if count >= limits.max_samples
                || (count + 1) * size_of_val(effort.as_slice()) > limits.max_bytes
            {
                self.invalid = true;
                return;
            }
            for (loads, y) in self.approach.iter_mut().zip(effort) {
                loads.push(y.abs());
            }
            return;
        }
        if phase != Phase::Hold {
            return;
        }
        if self.thresholds.is_empty() {
            // Derive a noise floor only when a load delta was not declared.
            for mut loads in self.approach.drain(..) {
                let baseline = median(&mut loads);
                let delta = min_load_delta.unwrap_or_else(|| {
                    for x in &mut loads {
                        *x = (*x - baseline).abs();
                    }
                    3. * median(&mut loads)
                });
                self.thresholds.push((baseline, delta));
            }
        }
        let loaded = !effort.is_empty()
            && effort.len() == self.thresholds.len()
            && effort
                .iter()
                .zip(&self.thresholds)
                .all(|(v, (base, delta))| v.abs() > *base && v.abs() - base >= *delta);
        let eps = stall_vel_eps.unwrap_or(0.);
        // Prefer native joint velocity. Without dq, use aperture speed in mm/s.
        let stopped = if dq.is_empty() {
            last.is_some_and(|(t, a)| {
                p.t > t && (x - a).abs() <= eps * p.t.abs_diff(t) as f64 / 1e9
            })
        } else {
            dq.iter().all(|v| v.abs() <= eps)
        };
        self.invalid |= !loaded
            || width_mm.is_some_and(|[lo, hi]| x < lo || x > hi)
            || (self.stalled && !stopped);
        self.stalled |= stopped;
    }

    pub fn consistent(&self) -> bool {
        self.stalled && !self.invalid
    }
}
