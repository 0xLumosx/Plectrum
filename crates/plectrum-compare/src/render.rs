use crate::{Comparison, Tier};
use std::fmt::Write;

fn show(value: Option<f64>) -> String {
    match value {
        None => "—".into(),
        Some(v) if v != 0. && v.abs() < 1e-6 => format!("{v:.6e}"),
        Some(v) => format!("{v:.6}"),
    }
}

fn cell(s: &str) -> String {
    s.replace('|', "\\|").replace(['\n', '\r'], " ")
}

impl Comparison {
    pub fn json(&self) -> serde_json::Result<String> {
        serde_json::to_string_pretty(self)
    }

    pub fn markdown(&self) -> String {
        let tier = match self.tier {
            Tier::StrictReplay => "strict_replay",
            Tier::DescriptiveComparison => "descriptive_comparison",
        };
        let a = &self.baseline.report;
        let b = &self.candidate.report;
        let mut out = format!("# Plectrum comparison · {tier}\n\n");
        writeln!(out, "| Measure | Baseline | Candidate |\n|---|---:|---:|").unwrap();
        writeln!(out, "| Run | {} | {} |", cell(&a.run_id), cell(&b.run_id)).unwrap();
        writeln!(
            out,
            "| Trial | {} | {} |",
            cell(&a.trial_id),
            cell(&b.trial_id)
        )
        .unwrap();
        for (label, x, y) in [
            ("Pass", a.summary.pass, b.summary.pass),
            ("Fail", a.summary.fail, b.summary.fail),
            (
                "Inconclusive",
                a.summary.inconclusive,
                b.summary.inconclusive,
            ),
            ("Evaluable", a.summary.evaluable, b.summary.evaluable),
            ("Targets", a.coverage.targets, b.coverage.targets),
        ] {
            writeln!(out, "| {label} | {x} | {y} |").unwrap();
        }
        writeln!(
            out,
            "| Pass rate (%) | {} | {} |",
            show(a.summary.pass_rate.map(|v| v * 100.)),
            show(b.summary.pass_rate.map(|v| v * 100.))
        )
        .unwrap();
        for (name, x) in &a.coverage.streams {
            let y = b.coverage.streams.get(name);
            writeln!(
                out,
                "| {} match rate | {} | {} |",
                cell(name),
                show(x.match_rate),
                show(y.and_then(|s| s.match_rate))
            )
            .unwrap();
        }
        if self.attribution_allowed {
            writeln!(
                out,
                "\nCandidate − baseline · pass rate {} pp · {} commonly evaluable cycles ({} pp)",
                show(self.pass_rate_delta_pp),
                self.common_evaluable,
                show(self.common_pass_rate_delta_pp)
            )
            .unwrap();
            if let Some(s) = &self.earliest_differing_stage {
                writeln!(out, "\nFirst differing stage · {}", cell(s)).unwrap();
            }
            for c in &self.paired_cycles {
                writeln!(out, "\n## {} · {}\n\n| Metric (delays in ms) | Baseline | Candidate | Δ |\n|---|---:|---:|---:|", cell(&c.cycle_id), c.transition).unwrap();
                for (name, v) in &c.metrics {
                    writeln!(
                        out,
                        "| {name} | {} | {} | {} |",
                        show(v.baseline),
                        show(v.candidate),
                        show(v.delta)
                    )
                    .unwrap();
                }
            }
            for (name, events) in [
                ("New hard violations", &self.new_hard_violations),
                ("Resolved violations", &self.resolved_violations),
            ] {
                writeln!(out, "\n### {name} ({})\n", events.len()).unwrap();
                for v in events {
                    writeln!(
                        out,
                        "- {} · {} · {} · channel {}{}{}",
                        cell(&v.cycle_id),
                        cell(&v.stage),
                        v.code,
                        v.channel,
                        v.sample_id
                            .map_or_else(String::new, |s| format!(" · sample {s}")),
                        v.rule
                            .as_ref()
                            .map_or_else(String::new, |rule| format!(" · rule {}", cell(rule)))
                    )
                    .unwrap();
                }
            }
        } else {
            out.push_str("\n## Attribution unavailable\n\n");
            for reason in &self.incomparability_reasons {
                writeln!(out, "- {}", cell(reason)).unwrap();
            }
            out.push_str("\n| Run | Cycle | Status | Metric (delays in ms) | Value |\n|---|---|---|---|---:|\n");
            for (side, facts) in [("Baseline", &self.baseline), ("Candidate", &self.candidate)] {
                for c in &facts.report.cycles {
                    for (key, value) in facts.metrics(c) {
                        writeln!(
                            out,
                            "| {side} | {} | {:?} | {key} | {} |",
                            cell(&c.cycle_id),
                            c.status,
                            show(value)
                        )
                        .unwrap();
                    }
                }
            }
        }
        writeln!(
            out,
            "\nCoverage degraded = {} · inconclusive = {}\n",
            self.coverage_degraded, self.inconclusive
        )
        .unwrap();
        for issue in &self.coverage_issues {
            writeln!(out, "- {}", cell(issue)).unwrap();
        }
        if let Some(policy) = self.fail_on {
            writeln!(
                out,
                "\nGate {policy:?} · {}",
                if self.gate_failed { "FAILED" } else { "passed" }
            )
            .unwrap();
        }
        out
    }

    pub fn junit(&self) -> String {
        let failures = u8::from(self.gate_failed);
        let mut out = format!(
            "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<testsuite name=\"plectrum.compare\" tests=\"1\" failures=\"{failures}\" errors=\"0\">\n  <testcase classname=\"plectrum\" name=\"compare\">\n"
        );
        if self.gate_failed {
            let details = self.markdown().chars()
                .filter(|&c| matches!(c, '\n' | '\t' | '\r' | ' '..='\u{d7ff}' | '\u{e000}'..='\u{fffd}' | '\u{10000}'..))
                .collect::<String>().replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;");
            writeln!(
                out,
                "    <failure type=\"gate\" message=\"{:?} gate failed\">{details}</failure>",
                self.fail_on.unwrap()
            )
            .unwrap();
        }
        out.push_str("  </testcase>\n</testsuite>");
        out
    }
}
