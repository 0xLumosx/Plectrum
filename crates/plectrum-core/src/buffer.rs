use anyhow::{Result, ensure};
use plectrum_model::{
    Observation, ParentRef, Payload, Stream,
    report::{Evidence, StreamStats, ValueOrigin},
};
use std::collections::{BTreeMap, HashSet, VecDeque};

#[derive(Debug, Clone, Copy)]
pub struct Limits {
    pub max_span_ns: u64,
    pub max_samples: usize,
    pub max_bytes: usize,
}
impl Default for Limits {
    fn default() -> Self {
        Self {
            max_span_ns: 2_000_000_000,
            max_samples: 8192,
            max_bytes: 8 * 1024 * 1024,
        }
    }
}

pub type Key = (i128, u32, u64);

pub struct Frame {
    pub obs: Observation,
    pub matched: bool,
    pub fk_mm: Option<f64>,
    pub diagnosed: bool,
    pub stamp_ambiguous: bool,
    pub scanned: bool,
}
impl Frame {
    pub fn aperture(&self) -> Option<f64> {
        self.fk_mm.or_else(|| self.obs.payload.aperture())
    }
    pub fn evidence(
        &self,
        association_basis: plectrum_model::report::AssociationBasis,
    ) -> Evidence {
        let derived = self.fk_mm.is_some() || matches!(self.obs.payload, Payload::TipsXyzMm(_));
        Evidence {
            value_origin: if derived {
                ValueOrigin::Derived
            } else {
                ValueOrigin::Observed
            },
            association_basis,
        }
    }

    fn bytes(&self) -> usize {
        self.obs.buffered_bytes() + size_of::<Key>() + size_of::<ParentRef>() + size_of::<Self>()
            - size_of::<Observation>()
    }
}

#[derive(Default)]
pub struct Lane {
    pub frames: BTreeMap<Key, Frame>,
    pub high: Option<i128>,
    pub stats: StreamStats,
    ids: HashSet<ParentRef>,
    bytes: usize,
    previous: Option<(ParentRef, i64, Vec<f64>)>,
    intervals: VecDeque<u64>,
    min_interval: Option<u64>,
    pub degraded: bool,
}

impl Lane {
    pub fn watermark(&self, s: &Stream, uncertainty: u64) -> Option<i128> {
        self.high
            .map(|h| h - i128::from(s.window.lateness_ns) - i128::from(uncertainty))
    }
    fn span(&self) -> u64 {
        match (self.frames.first_key_value(), self.frames.last_key_value()) {
            (Some((first, _)), Some((last, _))) => (last.0 - first.0) as u64,
            _ => 0,
        }
    }
    pub fn push(
        &mut self,
        obs: Observation,
        t: i128,
        wm: Option<i128>,
        limits: Limits,
        fk_mm: Option<f64>,
    ) -> Result<()> {
        let v = obs.payload.values();
        let stats = &mut self.stats;
        stats.samples += 1;
        if stats.min.is_empty() {
            stats.extrema_evidence = Some(if matches!(obs.payload, Payload::TipsXyzMm(_)) {
                Evidence {
                    value_origin: ValueOrigin::Derived,
                    ..Evidence::OBSERVED
                }
            } else {
                Evidence::OBSERVED
            });
            stats.min = v.clone();
            stats.max = v.clone();
        }
        ensure!(stats.min.len() == v.len(), "inconsistent channel count");
        for (i, x) in v.iter().enumerate() {
            ensure!(x.is_finite(), "nonfinite channel {i}");
            stats.min[i] = stats.min[i].min(*x);
            stats.max[i] = stats.max[i].max(*x);
        }
        if wm.is_some_and(|w| t < w) {
            stats.late += 1;
            stats.unmatched += 1;
            self.degraded = true;
            return Ok(());
        }
        if self.high.is_some_and(|h| t < h) {
            stats.reordered += 1;
        }
        self.high = Some(self.high.map_or(t, |h| t.max(h)));
        let key = (t, obs.id.epoch, obs.id.seq);
        ensure!(
            self.ids.insert(obs.id)
                && self
                    .previous
                    .as_ref()
                    .is_none_or(|(id, _, _)| *id != obs.id),
            "duplicate observation identity"
        );
        let frame = Frame {
            obs,
            matched: false,
            fk_mm,
            diagnosed: false,
            stamp_ambiguous: false,
            scanned: false,
        };
        self.bytes += frame.bytes();
        self.frames.insert(key, frame);
        while self.frames.len() > limits.max_samples
            || self.span() > limits.max_span_ns
            || self.bytes > limits.max_bytes
        {
            let (_, frame) = self.pop().unwrap();
            self.scan_stats(&frame, limits.max_samples, false);
            self.stats.evicted += 1;
            self.degraded = true;
        }
        self.stats.peak_samples = self.stats.peak_samples.max(self.frames.len());
        self.stats.peak_bytes = self.stats.peak_bytes.max(self.bytes);
        self.stats.peak_span_ns = self.stats.peak_span_ns.max(self.span());
        Ok(())
    }
    pub fn pop(&mut self) -> Option<(Key, Frame)> {
        let (key, frame) = self.frames.pop_first()?;
        self.bytes -= frame.bytes();
        self.ids.remove(&frame.obs.id);
        if !frame.matched {
            self.stats.unmatched += 1;
        }
        Some((key, frame))
    }

    pub fn scan_stats(&mut self, f: &Frame, limit: usize, aligned: bool) {
        let o = &f.obs;
        let values = o.payload.values();
        if let Some((id, t, prev)) = &self.previous
            && id.epoch == o.id.epoch
        {
            if !aligned {
                let missing = o.id.seq.saturating_sub(id.seq).saturating_sub(1);
                self.stats.seq_gaps = self.stats.seq_gaps.saturating_add(missing);
                if missing != 0 {
                    self.degraded = true;
                }
            }
            if o.t_source_ns <= *t || o.id.seq <= id.seq {
                self.stats.clock_regressions += 1;
            } else {
                let dt = (o.t_source_ns - t) as u64;
                self.stats.interval_max_ns = Some(self.stats.interval_max_ns.unwrap_or(0).max(dt));
                self.min_interval = Some(self.min_interval.unwrap_or(u64::MAX).min(dt));
                if self.intervals.len() == limit {
                    self.intervals.pop_front();
                }
                self.intervals.push_back(dt);
            }
            if *prev == values {
                self.stats.frozen_candidates += 1;
            }
        }
        self.previous = Some((o.id, o.t_source_ns, values));
    }
    pub fn finish(mut self, targets: usize, period: Option<f64>) -> StreamStats {
        let mut s = self.stats;
        s.explained_by_contract = s.by_design_samples > 0 && s.contract_violations == 0;
        s.missing = targets.saturating_sub(s.matched);
        s.match_rate = (targets > 0).then(|| s.matched as f64 / targets as f64);
        s.peak_to_peak = s.min.iter().zip(&s.max).map(|(a, b)| b - a).collect();
        let v = self.intervals.make_contiguous();
        v.sort_unstable();
        let n = v.len();
        s.interval_samples = n;
        if n > 0 {
            let median = (v[(n - 1) / 2] as f64 + v[n / 2] as f64) * 0.5;
            let nominal = period.map_or(median, |ms| ms * 1e6);
            s.interval_median_ns = Some(median);
            s.max_jitter_ns = Some(
                (self.min_interval.unwrap() as f64 - nominal)
                    .abs()
                    .max((s.interval_max_ns.unwrap() as f64 - nominal).abs()),
            );
        }
        s
    }
}
