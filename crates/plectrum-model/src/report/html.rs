use super::{Report, show};
use std::fmt::Write;

fn escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&#39;")
}

/// Shared offline report writer. All dynamic content is plain text.
pub struct Html(String);

impl Html {
    pub fn new(title: &str) -> Self {
        Self(format!(
            "{}<h1>{}</h1>",
            include_str!("page.html"),
            escape(title)
        ))
    }

    pub fn note(&mut self, text: &str) {
        write!(self.0, "<p>{}</p>", escape(text)).unwrap();
    }

    pub fn details(&mut self, title: &str, body: impl FnOnce(&mut Self)) {
        write!(self.0, "<details><summary>{}</summary>", escape(title)).unwrap();
        body(self);
        self.0.push_str("</details>");
    }

    pub fn table(&mut self, title: &str, columns: &[&str], body: impl FnOnce(&mut Self)) {
        write!(self.0, "<h2>{}</h2><div><table><thead><tr>", escape(title)).unwrap();
        for col in columns {
            write!(self.0, "<th scope=\"col\">{}</th>", escape(col)).unwrap();
        }
        self.0.push_str("</tr></thead><tbody>");
        body(self);
        self.0.push_str("</tbody></table></div>");
    }

    pub fn row<const N: usize>(&mut self, cells: [String; N]) {
        self.0.push_str("<tr>");
        for cell in cells {
            let class = match cell.as_str() {
                "Pass" | "Improved" => " class=\"good\"",
                "Fail" | "Regressed" => " class=\"bad\"",
                "Inconclusive" | "NoClearShift" => " class=\"unknown\"",
                _ => "",
            };
            write!(self.0, "<td{class}>{}</td>", escape(&cell)).unwrap();
        }
        self.0.push_str("</tr>");
    }

    pub fn finish(mut self) -> String {
        self.0.push_str("</body></html>");
        self.0
    }
}

impl Report {
    pub fn html(&self) -> String {
        let mut page = Html::new(&self.run_id);
        self.write_html(&mut page);
        page.finish()
    }

    pub fn write_html(&self, page: &mut Html) {
        let s = &self.summary;
        page.note(&format!(
            "Trial {} · {} targets · {} observations",
            self.trial_id, self.coverage.targets, self.coverage.input_rows
        ));
        page.table(
            "Cycle outcomes",
            &["Pass", "Fail", "Inconclusive", "Evaluable"],
            |page| {
                page.row([s.pass, s.fail, s.inconclusive, s.evaluable].map(|n| n.to_string()));
            },
        );
        page.note(&format!(
            "Capture complete = {} · container truncated = {}",
            self.capture_complete
                .map_or("unknown", |v| if v { "yes" } else { "no" }),
            self.container_truncated
        ));
        if let Some(health) = &self.capture_health {
            page.table(
                "Capture ledger",
                &[
                    "Stream",
                    "Epoch",
                    "Produced",
                    "Consumed",
                    "Persisted",
                    "Dropped",
                    "Gaps",
                ],
                |p| {
                    for h in &health.streams {
                        p.row([
                            h.name.clone(),
                            h.epoch.to_string(),
                            h.produced_count.to_string(),
                            h.consumed_count.to_string(),
                            h.persisted_count.to_string(),
                            h.probe_dropped_count.to_string(),
                            format!("{:?}", h.seq_gaps),
                        ]);
                    }
                },
            );
            page.note(&format!(
                "Finalized = {} · {} unattributed drops · {} rejected frames",
                health.finalized, health.unattributed_drops, health.rejected_frames
            ));
        } else {
            page.note(
                "Capture ledger unavailable · Produced / Consumed / Persisted counts unknown",
            );
        }
        page.table(
            "Stream contracts and coverage",
            &[
                "Stream",
                "Samples",
                "Matched",
                "Missing",
                "tracking",
                "by_design",
                "contract_violations",
                "Gaps",
                "Late",
                "Evicted",
            ],
            |p| {
                for (name, t) in &self.coverage.streams {
                    p.row([
                        name.clone(),
                        t.samples.to_string(),
                        t.matched.to_string(),
                        t.missing.to_string(),
                        t.tracking_samples.to_string(),
                        t.by_design_samples.to_string(),
                        t.contract_violations.to_string(),
                        t.seq_gaps.to_string(),
                        t.late.to_string(),
                        t.evicted.to_string(),
                    ]);
                }
            },
        );
        if !self.cross_chain_rules.is_empty() {
            page.table(
                "Cross-chain timing",
                &[
                    "Cycle",
                    "Rule",
                    "Status",
                    "Margin (ms)",
                    "Required (ms)",
                    "Deficit (ms)",
                    "Uncertainty (ns)",
                ],
                |p| {
                    for c in &self.cycles {
                        for t in &c.cross_chain {
                            p.row([
                                c.cycle_id.clone(),
                                t.name.clone(),
                                format!("{:?}", t.status),
                                show(t.measured_margin_ms),
                                (t.min_margin_ns as f64 / 1e6).to_string(),
                                show(t.deficit_ms),
                                t.uncertainty_ns
                                    .map_or_else(|| "unknown".into(), |v| v.to_string()),
                            ]);
                        }
                    }
                },
            );
        }
        if let Some(first) = self.findings.first() {
            page.note(&format!(
                "First deviation · {} ns · {} · {}",
                first.t_source_ns, first.stage, first.code
            ));
            page.table(
                "DAG deviation frontier and increments",
                &[
                    "Cycle",
                    "Source (ns)",
                    "Code",
                    "Stage",
                    "Observed",
                    "Limit",
                    "Frontier (pass → fail]",
                    "Increment Δa",
                    "Explained by contract",
                    "Evidence",
                ],
                |p| {
                    for f in &self.findings {
                        let frontier = f
                            .frontier
                            .iter()
                            .map(|i| {
                                format!(
                                    "{} → {} (excess {:+})",
                                    i.last_passing_stage, i.first_failing_stage, i.excess
                                )
                            })
                            .collect::<Vec<_>>()
                            .join(" · ");
                        let increments = f
                            .increments
                            .iter()
                            .map(|i| format!("{} → {} {:+}", i.from, i.to, i.delta_a))
                            .collect::<Vec<_>>()
                            .join(" · ");
                        p.row([
                            f.cycle_id.clone(),
                            f.t_source_ns.to_string(),
                            f.code.into(),
                            f.stage.clone(),
                            f.observed.to_string(),
                            f.limit.to_string(),
                            frontier,
                            increments,
                            f.explained_by_contract.to_string(),
                            format!(
                                "{:?} / {:?}",
                                f.evidence.value_origin, f.evidence.association_basis
                            ),
                        ]);
                    }
                },
            );
        } else {
            page.note("No deviation reported.");
        }
        page.details("Cycle and stage metrics", |p| {
            p.table(
                "Stage outcomes",
                &[
                    "Cycle",
                    "Result",
                    "Stage",
                    "Tracking",
                    "Max abs error",
                    "Closure",
                    "Hold",
                    "Range (mm)",
                    "Release",
                    "Unavailable",
                ],
                |p| {
                    for c in &self.cycles {
                        for (name, m) in std::iter::once(("command", &c.command))
                            .chain(c.feedback.iter().map(|(k, v)| (k.as_str(), v)))
                        {
                            p.row([
                                c.cycle_id.clone(),
                                format!("{:?}", c.status),
                                name.into(),
                                format!("{:?}", m.tracking),
                                format!("{:?}", m.max_abs_error),
                                format!("{:?}", m.closure),
                                format!("{:?}", m.hold),
                                show(m.hold_peak_to_peak_mm),
                                format!("{:?}", m.release),
                                m.unavailable.join(" · "),
                            ]);
                        }
                    }
                },
            );
        });
        page.details("Limitations and input hashes", |p| {
            for text in &self.limitations {
                p.note(text);
            }
            for (name, digest) in &self.input_sha256 {
                p.note(&format!("{name} SHA-256 · {digest}"));
            }
        });
    }
}
