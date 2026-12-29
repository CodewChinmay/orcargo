//! What a command found, for people and for programs.

use std::fmt::Write as _;

use serde::{Deserialize, Serialize};

use crate::text::ProgramText;

/// How one thing stands. The order is from best to worst.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Outcome {
    /// Looked at, and good.
    Ok,
    /// Could not be looked at. Never the same as good.
    Unknown,
    /// Works, but deserves attention.
    Warn,
    /// Must be fixed.
    Fail,
}

impl Outcome {
    pub(crate) fn mark(self) -> &'static str {
        match self {
            Self::Ok => "ok  ",
            Self::Unknown => "?   ",
            Self::Warn => "warn",
            Self::Fail => "FAIL",
        }
    }
}

/// How full a disk is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
pub struct DiskUse {
    /// The used percentage, as `df` rounds it.
    pub used_percent: u8,
    /// What is free, in bytes.
    pub free: u64,
}

/// One thing that was looked at.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
pub struct Finding {
    /// What was looked at.
    pub label: String,
    /// How it stands.
    pub outcome: Outcome,
    /// What was seen, or what to do.
    pub detail: ProgramText,
    /// The moment that it is about, such as that of the last backup.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub time: Option<u64>,
    /// How full the disk is, for a finding about one. Numbers of Orcargo itself, so a viewer gets them too.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub disk: Option<DiskUse>,
    /// Nothing is set that could tell. That is no question that went without an answer.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub no_check: bool,
}

impl Finding {
    /// A new finding.
    pub fn new(label: impl Into<String>, outcome: Outcome, detail: impl Into<String>) -> Self {
        Self {
            label: label.into(),
            outcome,
            detail: detail.into().into(),
            time: None,
            disk: None,
            no_check: false,
        }
    }

    /// Something that nothing is set for, so it cannot be known.
    pub fn no_check(label: impl Into<String>, detail: impl Into<String>) -> Self {
        Self {
            no_check: true,
            ..Self::new(label, Outcome::Unknown, detail)
        }
    }
}

/// One container of a service, or a service without one.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
pub struct Service {
    /// The name in the Compose file.
    pub service: String,
    /// The container, empty when there is none.
    pub container: String,
    /// The version part of the image.
    pub version: String,
    /// What Docker says: `running`, `exited` and so on.
    pub state: String,
    /// `healthy`, `unhealthy`, `starting`, or `no check`.
    pub health: String,
    /// How long it has been so, in Docker's words.
    pub since: String,
    /// The ports of the machine it holds.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub ports: Vec<u16>,
    /// How it stands.
    pub outcome: Outcome,
}

/// The result of a command.
#[derive(Debug, Deserialize, Serialize)]
pub struct Report {
    /// The version of this format; it changes when a field changes its meaning or goes away.
    pub format: u32,
    /// The command.
    pub command: String,
    /// The name of the stack.
    pub name: String,
    /// The name of the environment.
    pub environment: String,
    /// The worst of everything below.
    pub outcome: Outcome,
    /// The services; only `status` fills it.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub services: Vec<Service>,
    /// Everything else.
    pub findings: Vec<Finding>,
}

impl Report {
    /// A report whose outcome is the worst one in it.
    #[must_use]
    pub fn new(
        command: &'static str,
        name: &str,
        environment: &str,
        services: Vec<Service>,
        findings: Vec<Finding>,
    ) -> Self {
        let outcome = services
            .iter()
            .map(|service| service.outcome)
            .chain(findings.iter().map(|finding| finding.outcome))
            .max()
            .unwrap_or(Outcome::Unknown);
        Self {
            format: 1,
            command: command.to_owned(),
            name: name.to_owned(),
            environment: environment.to_owned(),
            outcome,
            services,
            findings,
        }
    }

    /// The report as text for a terminal.
    #[must_use]
    pub fn text(&self) -> String {
        self.render(false, false)
    }

    /// An interactive report with labelled sections and optional colour.
    #[must_use]
    pub fn terminal_text(&self, color: bool) -> String {
        self.render(true, color)
    }

    fn render(&self, terminal: bool, color: bool) -> String {
        let mut rows: Vec<Vec<&str>> = Vec::new();
        let ports: Vec<_> = if terminal {
            self.services
                .iter()
                .map(|service| {
                    service
                        .ports
                        .iter()
                        .map(u16::to_string)
                        .collect::<Vec<_>>()
                        .join(", ")
                })
                .collect()
        } else {
            Vec::new()
        };
        if terminal && !self.services.is_empty() {
            rows.push(vec![
                "",
                "Service",
                "Container",
                "Version",
                "State",
                "Health",
                "Since",
                "Ports",
            ]);
        }
        for (position, service) in self.services.iter().enumerate() {
            let name = if service.container.is_empty() {
                &service.service
            } else {
                &service.container
            };
            let mut row = vec![
                service.outcome.mark(),
                name,
                &service.version,
                &service.state,
                &service.health,
                &service.since,
            ];
            if terminal {
                row.insert(1, &service.service);
                row.push(ports.get(position).map_or("", String::as_str));
            }
            rows.push(row);
        }
        // `config` has no name when the file cannot be read, and no environment when it looks at all.
        let title = format!("{}  {}", self.name, self.environment);
        let title = title.trim();
        let mut text = String::new();
        if terminal {
            let command = format!("orcargo {}", self.command);
            let target = if title.is_empty() {
                String::new()
            } else {
                format!("  ·  {title}")
            };
            let _ = writeln!(text, "{}{target}\n", paint(&command, "1", color));
        } else if !title.is_empty() {
            text = format!("{title}\n\n");
        }
        text.push_str(&table(&rows, color));
        if !rows.is_empty() {
            text.push('\n');
        }
        let mut rows: Vec<Vec<&str>> = self
            .findings
            .iter()
            .map(|finding| vec![finding.outcome.mark(), &finding.label, &finding.detail])
            .collect();
        if terminal && !rows.is_empty() {
            rows.insert(0, vec!["", "Check", "Details"]);
        }
        text.push_str(&table(&rows, color));
        text.push('\n');
        text.push_str(&self.summary());
        text.push('\n');
        text
    }

    fn summary(&self) -> String {
        let count = |outcome| {
            self.services
                .iter()
                .filter(|s| s.outcome == outcome)
                .count()
                + self
                    .findings
                    .iter()
                    .filter(|f| f.outcome == outcome)
                    .count()
        };
        let mut parts = Vec::new();
        for (outcome, words) in [
            (Outcome::Fail, "to fix"),
            (Outcome::Warn, "to look at"),
            (Outcome::Unknown, "not checked"),
        ] {
            let number = count(outcome);
            if number > 0 {
                parts.push(format!("{number} {words}"));
            }
        }
        if self.services.is_empty() && self.findings.is_empty() {
            "Nothing was checked.".to_owned()
        } else if parts.is_empty() {
            "Everything is good.".to_owned()
        } else {
            format!("{}.", parts.join(", "))
        }
    }
}

/// Lines the columns up; the last column keeps its own width.
fn table(rows: &[Vec<&str>], color: bool) -> String {
    let columns = rows.iter().map(Vec::len).max().unwrap_or(0);
    let widths: Vec<usize> = (0..columns)
        .map(|column| {
            rows.iter()
                .filter_map(|row| row.get(column))
                .map(|cell| cell.chars().count())
                .max()
                .unwrap_or(0)
        })
        .collect();
    let mut text = String::new();
    for row in rows {
        let mut line = String::from("  ");
        for (position, (cell, width)) in row.iter().zip(&widths).enumerate() {
            // Writing to a String cannot fail.
            let padded = format!("{cell:<width$}");
            let style = match cell.trim() {
                "ok" => "32",
                "FAIL" => "1;31",
                "warn" => "33",
                "?" => "2",
                _ => "",
            };
            let _ = write!(line, "{}  ", paint(&padded, style, color && position == 0));
        }
        text.push_str(line.trim_end());
        text.push('\n');
    }
    text
}

pub(crate) fn paint<'a>(text: &'a str, style: &str, color: bool) -> std::borrow::Cow<'a, str> {
    if color && !style.is_empty() {
        format!("\x1b[{style}m{text}\x1b[0m").into()
    } else {
        text.into()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn terminal_report_labels_columns_and_keeps_uncertainty_visible() {
        let report = Report::new("status", "shop", "dev", Vec::new(), Vec::new());
        assert!(report
            .terminal_text(false)
            .contains("orcargo status  ·  shop  dev"));
        assert!(report.text().contains("Nothing was checked."));
        let service = Service {
            service: "web".to_owned(),
            container: "shop-web-1".to_owned(),
            version: "1.2".to_owned(),
            state: "running".to_owned(),
            health: "healthy".to_owned(),
            since: "one minute".to_owned(),
            ports: vec![8080],
            outcome: Outcome::Ok,
        };
        let report = Report::new("status", "shop", "dev", vec![service], Vec::new());
        for word in ["Service", "Container", "Ports", "8080", "shop-web-1"] {
            assert!(report.terminal_text(false).contains(word));
        }
        assert!(report.terminal_text(true).contains("\x1b[32m"));
        assert!(!report.text().contains('\x1b'));
    }

    #[test]
    fn the_worst_finding_decides() {
        let report = |outcomes: &[Outcome]| {
            let findings = outcomes
                .iter()
                .map(|outcome| Finding::new("x", *outcome, ""))
                .collect();
            Report::new("check", "shop", "dev", Vec::new(), findings).outcome
        };
        assert_eq!(report(&[Outcome::Ok, Outcome::Unknown]), Outcome::Unknown);
        assert_eq!(report(&[Outcome::Fail, Outcome::Warn]), Outcome::Fail);
        assert_eq!(report(&[]), Outcome::Unknown);
    }

    #[test]
    fn what_was_not_checked_is_said() {
        let findings = vec![
            Finding::new("disk", Outcome::Ok, "41% used"),
            Finding::new("backup", Outcome::Unknown, "not set up"),
        ];
        let text = Report::new("status", "shop", "dev", Vec::new(), findings).text();
        assert!(text.contains("  ok    disk    41% used\n"), "{text}");
        assert!(text.ends_with("1 not checked.\n"), "{text}");
    }
}
