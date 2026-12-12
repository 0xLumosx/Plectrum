//! All inputs to the estimators are independent trial summaries in trial ID order.
use serde::Serialize;
use std::collections::BTreeMap;

#[derive(Clone, Copy, Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Direction {
    LowerIsBetter,
    HigherIsBetter,
}

#[derive(Clone, Copy, Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ShiftVerdict {
    Regressed,
    Improved,
    NoClearShift,
}

#[derive(Serialize)]
pub struct TrialMetric {
    pub direction: Direction,
    pub baseline_n: usize,
    pub candidate_n: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub paired_n: Option<usize>,
    pub baseline_median: Option<f64>,
    pub candidate_median: Option<f64>,
    pub baseline_trial_sd: Option<f64>,
    pub candidate_trial_sd: Option<f64>,
    pub shift: Option<f64>,
    pub ci95_low: Option<f64>,
    pub ci95_high: Option<f64>,
    pub verdict: Option<ShiftVerdict>,
}

// Select the two middle order statistics without sorting the full HL product.
pub(super) fn median(values: &mut [f64]) -> f64 {
    let mid = values.len() / 2;
    let (lo, pivot, hi) = values.select_nth_unstable_by(mid, f64::total_cmp);
    if lo.len() == hi.len() {
        *pivot
    } else {
        pivot.midpoint(*lo.iter().max_by(|a, b| a.total_cmp(b)).unwrap())
    }
}

fn sd(x: &[f64]) -> Option<f64> {
    if x.len() < 2 {
        return None;
    }
    let mean = x.iter().sum::<f64>() / x.len() as f64;
    let ss = x.iter().map(|v| (v - mean) * (v - mean)).sum::<f64>();
    Some((ss / (x.len() - 1) as f64).sqrt())
}

struct SplitMix64(u64);

impl SplitMix64 {
    fn index(&mut self, n: usize) -> usize {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        ((z ^ (z >> 31)) % n as u64) as usize
    }
}

fn bootstrap(x: &[f64], y: &[f64], paired: bool) -> (f64, f64, f64) {
    let mut rng = SplitMix64(0x504C_4543_5452_554D);
    let mut diffs = Vec::new();
    let mut estimate = |a: &[f64], b: &[f64]| {
        diffs.clear();
        if paired {
            diffs.extend(a.iter().zip(b).map(|(x, y)| y - x));
        } else {
            for x in a {
                diffs.extend(b.iter().map(|y| y - x));
            }
        }
        median(&mut diffs)
    };
    let point = estimate(x, y);
    let mut a = x.to_vec();
    let mut b = y.to_vec();
    let mut samples = [0.; 2000];
    for sample in &mut samples {
        for (i, v) in a.iter_mut().enumerate() {
            let j = rng.index(x.len());
            *v = x[j];
            if paired {
                b[i] = y[j];
            }
        }
        if !paired {
            for v in &mut b {
                *v = y[rng.index(y.len())];
            }
        }
        *sample = estimate(&a, &b);
    }
    samples.sort_unstable_by(f64::total_cmp);
    // Equal tails: discard 50 of 2000 draws at each end.
    (point, samples[50], samples[1949])
}

pub(super) fn metric(
    baseline: &BTreeMap<&str, f64>,
    candidate: &BTreeMap<&str, f64>,
    direction: Direction,
    paired: bool,
    min_trials: usize,
) -> TrialMetric {
    let mut x: Vec<_> = baseline.values().copied().collect();
    let mut y: Vec<_> = candidate.values().copied().collect();
    // Missing optional measurements must not hide the other side's facts
    // or let two different trial IDs masquerade as a pair.
    let (estimate, paired_n) = if paired {
        let (a, b): (Vec<_>, Vec<_>) = baseline
            .iter()
            .filter_map(|(id, v)| candidate.get(id).map(|w| (*v, *w)))
            .unzip();
        (
            (a.len() >= min_trials).then(|| bootstrap(&a, &b, true)),
            Some(a.len()),
        )
    } else {
        (
            (x.len().min(y.len()) >= min_trials).then(|| bootstrap(&x, &y, false)),
            None,
        )
    };
    let verdict = estimate.map(|(_, low, high)| {
        if low <= 0. && high >= 0. {
            ShiftVerdict::NoClearShift
        } else if (low > 0.) == (direction == Direction::LowerIsBetter) {
            ShiftVerdict::Regressed
        } else {
            ShiftVerdict::Improved
        }
    });
    TrialMetric {
        direction,
        baseline_n: x.len(),
        candidate_n: y.len(),
        paired_n,
        baseline_trial_sd: sd(&x),
        candidate_trial_sd: sd(&y),
        baseline_median: (!x.is_empty()).then(|| median(&mut x)),
        candidate_median: (!y.is_empty()).then(|| median(&mut y)),
        shift: estimate.map(|t| t.0),
        ci95_low: estimate.map(|t| t.1),
        ci95_high: estimate.map(|t| t.2),
        verdict,
    }
}
