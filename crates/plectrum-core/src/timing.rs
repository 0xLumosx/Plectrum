use crate::Point;
use anyhow::{Context, Result};
use plectrum_model::{CrossChainRule, Run, ThresholdDir, report::*};

#[derive(Default)]
pub(super) struct Milestones {
    first: Option<Point>,
    second: Option<Point>,
}

impl Milestones {
    pub fn observe(&mut self, rule: &CrossChainRule, stream: &str, p: &Point) -> Result<()> {
        for (slot, name, ch, threshold, dir) in [
            (
                &mut self.first,
                &rule.first_stream,
                rule.first_channel,
                rule.first_threshold,
                rule.first_dir,
            ),
            (
                &mut self.second,
                &rule.second_stream,
                rule.second_channel,
                rule.second_threshold,
                rule.second_dir,
            ),
        ] {
            if name != stream || slot.as_ref().is_some_and(|hit| hit.time <= p.time) {
                continue;
            }
            let &x = p
                .values
                .get(ch)
                .with_context(|| format!("{} invalid channel {ch} on {name}", rule.name))?;
            let hit = match dir {
                ThresholdDir::AtMost => x <= threshold,
                ThresholdDir::AtLeast => x >= threshold,
            };
            if hit {
                *slot = Some(p.clone());
            }
        }
        Ok(())
    }

    pub fn finish(
        self,
        run: &Run,
        rule: &CrossChainRule,
        cycle: &str,
        degraded: bool,
        findings: &mut Vec<Finding>,
    ) -> CrossChainTiming {
        let first = run.stream(&rule.first_stream).unwrap();
        let second = run.stream(&rule.second_stream).unwrap();
        let uncertainty_ns = run.uncertainty(first, second);
        let a = self.first.as_ref().map(|p| p.time);
        let b = self.second.as_ref().map(|p| p.time);
        let margin = a
            .zip(b)
            .filter(|_| uncertainty_ns.is_some())
            .map(|(a, b)| b - a);
        let min = i128::from(rule.min_margin_ns);
        let status = if uncertainty_ns.is_none() || degraded || b.is_none() {
            Verdict::Inconclusive
        } else if margin.is_some_and(|m| m >= min) {
            Verdict::Pass
        } else {
            Verdict::Fail
        };
        let timing = CrossChainTiming {
            name: rule.name.clone(),
            status,
            t_first_ns: a,
            t_second_ns: b,
            min_margin_ns: rule.min_margin_ns,
            measured_margin_ms: margin.map(|m| m as f64 / 1e6),
            deficit_ms: margin.map(|m| (min - m).max(0) as f64 / 1e6),
            uncertainty_ns,
        };
        if status == Verdict::Fail {
            let trigger = self.second.unwrap();
            let mut f = trigger.finding(
                "cross_chain_timing_violated",
                cycle,
                second,
                None,
                rule.second_channel,
            );
            f.limit = rule.second_threshold;
            f.evidence.association_basis = AssociationBasis::Inferred;
            if let Some(p) = self.first {
                f.evidence = f.evidence.weakest(p.evidence);
                f.source_rows.insert(0, p.row);
            }
            f.cross_chain = Some(timing.clone());
            findings.push(f);
        }
        timing
    }
}
