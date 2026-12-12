use crate::{
    Point,
    buffer::{Key, Lane},
};
use plectrum_model::{
    ParentRef, Stream,
    report::{AssociationBasis, Evidence},
    wire,
};
use std::collections::{HashMap, HashSet};

/// These indices live for one target window. Keeping *all* explicit children
/// permits fan-out followed by a merge without manufacturing a 1:1 chain.
pub(crate) struct Lineage {
    pub current: HashMap<ParentRef, Evidence>,
    pub future: HashSet<ParentRef>,
}

pub(crate) struct Window {
    center: i128,
    end: Option<i128>,
    infer: bool,
    comparable: bool,
}

impl Window {
    pub fn new(
        start: i128,
        next: Option<i128>,
        s: &Stream,
        comparable: bool,
        aligned: bool,
    ) -> Self {
        let lag = i128::from(s.window.lag_ns);
        Self {
            center: start + lag,
            end: next.map(|t| t + lag),
            infer: comparable && !aligned,
            comparable,
        }
    }

    pub fn select(&self, s: &Stream, lane: &mut Lane, links: &mut Lineage) -> Option<Point> {
        let left = self.center - i128::from(s.window.epsilon_minus_ns);
        let right = self.center + i128::from(s.window.epsilon_plus_ns);
        let mut best = None;
        let mut inferred = None;
        let mut ambiguous = false;
        for (&key, frame) in &mut lane.frames {
            let o = &frame.obs;
            if o.parents.is_empty() {
                if self.infer && !frame.matched && (left..right).contains(&key.0) {
                    ambiguous |= inferred.replace(key).is_some();
                }
                continue;
            }
            if o.parents.iter().any(|p| links.future.contains(p)) {
                links.future.insert(o.id);
            }
            let parent = o
                .parents
                .iter()
                .filter_map(|p| links.current.get(p).copied())
                .reduce(Evidence::weakest);
            if let Some(parent) = parent {
                let basis = if o.flags & wire::FLAG_PARENT_OVERFLOW == 0 {
                    AssociationBasis::Explicit
                } else {
                    AssociationBasis::Unavailable
                };
                let evidence = Point::evidence(o, basis).weakest(parent);
                frame.matched = true;
                links.current.insert(o.id, evidence);
                let distance = if self.comparable {
                    key.0.abs_diff(self.center)
                } else {
                    0
                };
                let rank = (distance, key);
                if best.is_none_or(|b| rank < b) {
                    best = Some(rank);
                }
            }
        }
        let key = if let Some((_, k)) = best {
            k
        } else {
            if ambiguous {
                lane.stats.ambiguous += 1;
                return None;
            }
            let k = inferred?;
            let frame = lane.frames.get_mut(&k).unwrap();
            frame.matched = true;
            links.current.insert(
                frame.obs.id,
                Point::evidence(&frame.obs, AssociationBasis::Inferred),
            );
            k
        };
        let o = &lane.frames[&key].obs;
        let mut p = Point::new(o, key.0, AssociationBasis::SingleStream);
        p.evidence = links.current[&o.id];
        if p.evidence.association_basis == AssociationBasis::Unavailable {
            lane.degraded = true;
        }
        lane.stats.matched += 1;
        if self.comparable {
            let start = self.center - i128::from(s.window.lag_ns);
            let skew = key.0.abs_diff(start).min(u64::MAX as u128) as u64;
            lane.stats.max_skew_ns = Some(lane.stats.max_skew_ns.unwrap_or(0).max(skew));
        }
        Some(p)
    }

    pub fn contains_raw(&self, k: Key) -> bool {
        self.infer && k.0 >= self.center && self.end.is_none_or(|end| k.0 < end)
    }

    pub fn release(
        &self,
        lane: &mut Lane,
        s: &Stream,
        links: &Lineage,
        limit: usize,
        aligned: bool,
    ) {
        while let Some((&k, frame)) = lane.frames.first_key_value() {
            // A frame can explicitly refer to two targets. A clock-based
            // expiry must not remove the second link, even with positive lag.
            if links.future.contains(&frame.obs.id) {
                break;
            }
            if let Some(end) = self.end {
                let cutoff = if frame.obs.parents.is_empty() {
                    end - i128::from(s.window.epsilon_minus_ns)
                } else {
                    end - i128::from(s.window.lag_ns)
                };
                if !frame.matched && (!self.comparable || k.0 >= cutoff) {
                    break;
                }
            }
            let (_, f) = lane.pop().unwrap();
            lane.scan_stats(&f, limit, aligned);
        }
    }
}
