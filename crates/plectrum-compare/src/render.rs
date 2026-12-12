use crate::{Comparison, Tier, TrialStats};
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

fn markdown_table<const N: usize>(
    out: &mut String,
    columns: &[&str; N],
    rows: impl Iterator<Item = [String; N]>,
) {
    writeln!(
        out,
        "| {} |\n|{}|",
        columns.join(" | "),
        ["---"; N].join("|")
    )
    .unwrap();
    for row in rows {
        writeln!(out, "| {} |", row.map(|s| cell(&s)).join(" | ")).unwrap();
    }
}

impl TrialStats {
    fn heading(&self) -> String {
        let estimator = if self.paired_by_trial_id {
            "paired median by trial_id"
        } else {
            "unpaired Hodges–Lehmann"
        };
        format!(
            "Independent trials · baseline N={} · candidate N={} · minimum {} · {estimator}",
            self.baseline_trials, self.candidate_trials, self.min_trials
        )
    }

    const COLUMNS: [&'static str; 10] = [
        "Metric",
        "Direction",
        "N (B / C) · pairs",
        "Baseline median",
        "Candidate median",
        "Baseline SD",
        "Candidate SD",
        "Shift (C − B)",
        "95% CI",
        "Verdict",
    ];

    fn rows(&self) -> impl Iterator<Item = [String; 10]> {
        self.metrics.iter().map(|(name, m)| {
            [
                name.clone(),
                format!("{:?}", m.direction),
                match m.paired_n {
                    Some(n) => format!("{} / {} · {n}", m.baseline_n, m.candidate_n),
                    None => format!("{} / {}", m.baseline_n, m.candidate_n),
                },
                show(m.baseline_median),
                show(m.candidate_median),
                show(m.baseline_trial_sd),
                show(m.candidate_trial_sd),
                show(m.shift),
                if m.ci95_low.is_some() {
                    format!("[{}, {}]", show(m.ci95_low), show(m.ci95_high))
                } else {
                    "—".into()
                },
                m.verdict.map_or_else(|| "—".into(), |v| format!("{v:?}")),
            ]
        })
    }
}

impl Tier {
    fn label(self) -> &'static str {
        match self {
            Self::StrictReplay => "strict_replay",
            Self::ExperimentalTrialComparison => "experimental_trial_comparison",
            Self::DescriptiveComparison => "descriptive_comparison",
        }
    }
}

impl Comparison {
    pub fn json(&self) -> serde_json::Result<String> {
        serde_json::to_string_pretty(self)
    }

    const RUN_COLUMNS: [&'static str; 8] = [
        "Side",
        "Run",
        "Trial",
        "Pass",
        "Fail",
        "Inconclusive",
        "Evaluable",
        "Targets",
    ];

    fn run_rows(&self) -> impl Iterator<Item = [String; 8]> {
        self.runs().into_iter().flat_map(|(side, runs)| {
            runs.into_iter().map(move |facts| {
                let r = &facts.report;
                [
                    side.into(),
                    r.run_id.clone(),
                    r.trial_id.clone(),
                    r.summary.pass.to_string(),
                    r.summary.fail.to_string(),
                    r.summary.inconclusive.to_string(),
                    r.summary.evaluable.to_string(),
                    r.coverage.targets.to_string(),
                ]
            })
        })
    }

    pub fn markdown(&self) -> String {
        let tier = self.tier.label();
        let a = &self.baseline.report;
        let b = &self.candidate.report;
        let mut out = format!("# Plectrum comparison · {tier}\n\n");
        if !self.additional_baseline.is_empty() || !self.additional_candidate.is_empty() {
            markdown_table(&mut out, &Self::RUN_COLUMNS, self.run_rows());
        } else {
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
        }
        if let Some(stats) = &self.trial_stats {
            writeln!(out, "\n## {}\n", stats.heading()).unwrap();
            markdown_table(&mut out, &TrialStats::COLUMNS, stats.rows());
        }
        if self.tier == Tier::StrictReplay {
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
        }
        if self.attribution_allowed || !self.new_hard_violations.is_empty() {
            for (name, events) in [
                ("New hard violations", &self.new_hard_violations),
                ("Resolved violations", &self.resolved_violations),
            ] {
                if self.tier != Tier::StrictReplay && events.is_empty() {
                    continue;
                }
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
        }
        if !self.attribution_allowed {
            out.push_str("\n## Attribution unavailable\n\n");
            for reason in &self.incomparability_reasons {
                writeln!(out, "- {}", cell(reason)).unwrap();
            }
        }
        if self.tier == Tier::DescriptiveComparison {
            out.push_str("\n| Run | Cycle | Status | Metric (delays in ms) | Value |\n|---|---|---|---|---:|\n");
            for (side, runs) in self.runs() {
                for facts in runs {
                    for c in &facts.report.cycles {
                        for (key, value) in facts.metrics(c) {
                            writeln!(
                                out,
                                "| {side} · {} | {} | {:?} | {key} | {} |",
                                cell(&facts.report.run_id),
                                cell(&c.cycle_id),
                                c.status,
                                show(value)
                            )
                            .unwrap();
                        }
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

impl Comparison {
    pub fn html(&self) -> String {
        use plectrum_model::report::Html;
        let mut page = Html::new(&format!("Comparison · {}", self.tier.label()));
        let result = if self.regression == Some(true) {
            "Fail"
        } else if self.inconclusive {
            "Inconclusive"
        } else {
            "Pass"
        };
        page.table(
            "Candidate − baseline",
            &[
                "Result",
                "Attribution allowed",
                "Inconclusive",
                "Coverage degraded",
                "New hard violations",
                "CI gate",
            ],
            |p| {
                p.row([
                    result.into(),
                    self.attribution_allowed.to_string(),
                    self.inconclusive.to_string(),
                    self.coverage_degraded.to_string(),
                    self.new_hard_violations.len().to_string(),
                    self.fail_on.map_or_else(
                        || "—".into(),
                        |policy| {
                            format!(
                                "{policy:?} · {}",
                                if self.gate_failed { "FAILED" } else { "passed" }
                            )
                        },
                    ),
                ]);
            },
        );
        for issue in self
            .incomparability_reasons
            .iter()
            .chain(&self.coverage_issues)
        {
            page.note(issue);
        }
        if let Some(stats) = &self.trial_stats {
            page.table(&stats.heading(), &TrialStats::COLUMNS, |p| {
                for row in stats.rows() {
                    p.row(row);
                }
            });
        }
        page.table("Run facts", &Self::RUN_COLUMNS, |p| {
            for row in self.run_rows() {
                p.row(row);
            }
        });
        let sides = self.runs();
        if self.tier == Tier::StrictReplay {
            page.note(&format!(
                "Pass rate {} pp · {} commonly evaluable cycles ({} pp)",
                show(self.pass_rate_delta_pp),
                self.common_evaluable,
                show(self.common_pass_rate_delta_pp)
            ));
            if let Some(stage) = &self.earliest_differing_stage {
                page.note(&format!("First differing stage · {stage}"));
            }
            page.table(
                "Paired cycles",
                &[
                    "Cycle",
                    "Transition",
                    "Metric",
                    "Baseline",
                    "Candidate",
                    "Δ",
                ],
                |p| {
                    for c in &self.paired_cycles {
                        for (name, m) in &c.metrics {
                            p.row([
                                c.cycle_id.clone(),
                                c.transition.clone(),
                                name.clone(),
                                show(m.baseline),
                                show(m.candidate),
                                show(m.delta),
                            ]);
                        }
                    }
                },
            );
        } else if self.tier == Tier::DescriptiveComparison {
            page.table(
                "Descriptive facts · attribution unavailable",
                &["Side", "Run", "Cycle", "Result", "Metric", "Value"],
                |p| {
                    for (side, runs) in &sides {
                        for run in runs {
                            for c in &run.report.cycles {
                                for (key, value) in run.metrics(c) {
                                    p.row([
                                        (*side).into(),
                                        run.report.run_id.clone(),
                                        c.cycle_id.clone(),
                                        format!("{:?}", c.status),
                                        key,
                                        show(value),
                                    ]);
                                }
                            }
                        }
                    }
                },
            );
        }
        for (title, events) in [
            ("New hard violations", &self.new_hard_violations),
            ("Resolved violations", &self.resolved_violations),
        ] {
            if !events.is_empty() {
                page.table(title, &["Cycle", "Stage", "Code", "Channel", "Rule"], |p| {
                    for v in events {
                        p.row([
                            v.cycle_id.clone(),
                            v.stage.clone(),
                            v.code.into(),
                            v.channel.to_string(),
                            v.rule.clone().unwrap_or_default(),
                        ]);
                    }
                });
            }
        }
        for (side, runs) in sides {
            for run in runs {
                page.details(&format!("{side} · {}", run.report.run_id), |p| {
                    run.report.write_html(p)
                });
            }
        }
        page.finish()
    }
}
