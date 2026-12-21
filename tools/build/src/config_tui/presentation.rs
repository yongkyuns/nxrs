//! Readable summaries over the native configuration report.
use super::{describe, prompt, value_string};
use nxrs_build::config_edit::{Draft, Preview};
use serde_json::Value;
use std::collections::BTreeMap;

fn friendly_value(value: &str, kind: &str) -> String {
    match (kind, value) {
        ("bool" | "tristate", "y") => "On (y)".into(),
        ("bool" | "tristate", "n") => "Off (n)".into(),
        ("tristate", "m") => "Module (m)".into(),
        ("string", _) => format!("{value:?}"),
        _ => value.into(),
    }
}

fn counted(count: usize, noun: &str) -> String {
    format!("{count} {noun}{}", if count == 1 { "" } else { "s" })
}

pub(super) fn detail(
    name: &str,
    catalog: &Value,
    draft: &Draft,
    technical: bool,
    editable_pin: bool,
    menu: Option<&[String]>,
) -> String {
    let symbol = &catalog[name];
    let label = super::catalog::prompt_at(symbol, menu);
    let title = if label.is_empty() {
        format!("CONFIG_{name}")
    } else {
        label.to_owned()
    };
    if technical {
        return format!(
            "{title}\nTechnical details · t Summary\n\n{}",
            describe(name, symbol)
        );
    }

    let kind = value_string(&symbol["type"]);
    let mut rows = vec![title];
    if !label.is_empty() {
        rows.push(format!("CONFIG_{name}"));
    }
    rows.push(format!(
        "Current value: {}",
        friendly_value(value_string(&symbol["effective"]), kind)
    ));
    if let Some(value) = draft.pins.get(name) {
        rows.push(format!("Pending request: {value}"));
    } else if let Some(value) = draft.symbols.get(name) {
        // Draft string values already carry native quoting; do not quote them twice.
        let request = value.as_deref().map_or_else(
            || "remove the native override".into(),
            |value| friendly_value(value, if kind == "string" { "" } else { kind }),
        );
        rows.push(format!("Pending request: {request}"));
    }

    let owner = symbol["ownership"]["owner"].as_str();
    let unavailable = !super::catalog::visible_at(symbol, menu);
    let editable_pin = editable_pin && (menu.is_none() || !unavailable);
    if editable_pin {
        rows.push("Editable resource pin · Space to change".into());
    } else if let Some(owner) = owner {
        rows.push(format!("Read-only · owned by {owner}"));
    } else if unavailable {
        rows.push(
            if symbol["requires"]["value"] == "n" {
                "Unavailable · native requirements are not met"
            } else {
                "Unavailable · no visible prompt"
            }
            .into(),
        );
    } else if matches!(kind, "bool" | "tristate")
        && symbol["assignable"]
            .as_array()
            .is_some_and(|values| values.len() < 2)
    {
        rows.push("Value restricted by native conditions".into());
    } else {
        rows.push("Editable · Space to change".into());
    }

    let requires = &symbol["requires"];
    if let Some(expression) = requires["expression"].as_str().filter(|text| *text != "y") {
        rows.push(format!(
            "Requires {expression} ({})",
            value_string(&requires["value"])
        ));
    }
    if requires["value"] == "n" {
        if let Some(prerequisites) = symbol["prerequisites"]
            .as_array()
            .filter(|items| items.len() <= 3)
        {
            let inputs = prerequisites
                .iter()
                .filter_map(Value::as_str)
                .filter_map(|name| {
                    let input = catalog.get(name)?;
                    let label = prompt(input);
                    (!label.is_empty()).then(|| {
                        format!(
                            "{label}: {}",
                            friendly_value(
                                value_string(&input["effective"]),
                                value_string(&input["type"])
                            )
                        )
                    })
                })
                .collect::<Vec<_>>();
            if !inputs.is_empty() {
                // These are expression inputs, not a checklist to enable:
                // the native expression above retains alternatives and negation.
                rows.push(format!("Current inputs: {}", inputs.join("; ")));
            }
        }
    }
    // Direct dependencies and prompt visibility are different native conditions.
    // Preserve each expression rather than treating menu membership as a blocker
    // or flattening alternatives from several native definition locations.
    if unavailable && requires["value"] != "n" {
        let mut conditions = Vec::new();
        for node in symbol["locations"].as_array().into_iter().flatten() {
            if let Some(expression) = node["prompt_condition"]["expression"].as_str() {
                let condition = format!(
                    "Prompt condition: {expression} ({})",
                    value_string(&node["prompt_condition"]["value"])
                );
                if !conditions.contains(&condition) {
                    conditions.push(condition);
                }
            }
        }
        rows.extend(conditions);
    }
    for (field, label) in [("enabled_by", "Enabled by"), ("implied_by", "Suggested by")] {
        for entry in symbol[field].as_array().into_iter().flatten() {
            let active = |value: &Value| matches!(value.as_str(), Some("m" | "y"));
            if active(&entry["value"]) && active(&entry["when"]["value"]) {
                let source = value_string(&entry["symbol"]);
                let readable = prompt(&catalog[source]);
                let source_label = if readable.is_empty() {
                    format!("CONFIG_{source}")
                } else {
                    format!("{readable} (CONFIG_{source})")
                };
                rows.push(format!(
                    "{label}: {source_label} ({})",
                    value_string(&entry["value"])
                ));
            }
        }
    }

    if editable_pin {
        if let Some(owner) = owner {
            rows.push(format!("Owned by {owner}"));
        }
    }
    if let Some(source) = symbol["ownership"]["source"].as_str() {
        rows.push(format!(
            "{}: {source}",
            if editable_pin {
                "Save destination"
            } else {
                "Source"
            }
        ));
    } else if owner.is_none() {
        rows.push("Saves to profile or overlay · Review shows destinations after an edit".into());
    }

    let mut locations = Vec::new();
    let mut help = Vec::new();
    for node in symbol["locations"].as_array().into_iter().flatten() {
        let path = node["menu"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .collect::<Vec<_>>()
            .join(" › ");
        if !path.is_empty() && !locations.contains(&path) {
            locations.push(path);
        }
        if let Some(text) = node["help"].as_str().filter(|text| !text.trim().is_empty()) {
            if !help.contains(&text) {
                help.push(text);
            }
        }
    }
    rows.extend(
        locations
            .into_iter()
            .map(|path| format!("Location: {path}")),
    );
    rows.push("p Relationship map · t Technical details".into());
    for text in help {
        rows.push(format!("\nHelp\n{text}"));
    }
    rows.join("\n")
}

#[derive(Default)]
pub(super) struct Impact {
    lines: Vec<String>,
    by_group: Vec<(String, usize)>,
}

impl Impact {
    pub(super) fn between(baseline: Option<&Value>, report: &Value) -> Option<Self> {
        let before = baseline?["symbols"].as_object()?;
        let after = report["symbols"].as_object()?;
        let mut lines = Vec::new();
        let mut groups = BTreeMap::<String, usize>::new();
        for (name, symbol) in after {
            let old = before
                .get(name)
                .map_or(&Value::Null, |symbol| &symbol["effective"]);
            let new = &symbol["effective"];
            if old != new {
                let group = symbol["locations"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .find_map(|node| node["menu"][0].as_str())
                    .unwrap_or("Top-level settings");
                *groups.entry(group.into()).or_default() += 1;
                lines.push(format!(
                    "  CONFIG_{name}: {} → {}",
                    change_value(old),
                    change_value(new)
                ));
            }
        }
        for (name, symbol) in before {
            if !after.contains_key(name) {
                *groups.entry("Removed from Kconfig".into()).or_default() += 1;
                lines.push(format!(
                    "  CONFIG_{name}: {} → (absent)",
                    change_value(&symbol["effective"])
                ));
            }
        }
        let mut by_group: Vec<_> = groups.into_iter().collect();
        by_group.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
        if by_group.len() > 6 {
            let rest = by_group.drain(5..).map(|entry| entry.1).sum();
            by_group.push(("Other groups".into(), rest));
        }
        Some(Self { lines, by_group })
    }

    pub(super) fn len(&self) -> usize {
        self.lines.len()
    }

    fn chart(&self) -> impl Iterator<Item = String> + '_ {
        let largest = self.by_group.iter().map(|entry| entry.1).max().unwrap_or(1);
        self.by_group.iter().map(move |(group, count)| {
            let bar = "█".repeat((count * 12).div_ceil(largest));
            format!("  {bar:<12} {count:>3}  {group}")
        })
    }
}

fn change_value(value: &Value) -> &str {
    match value.as_str() {
        None => "(unavailable)",
        Some("") => "(empty)",
        Some(value) => value,
    }
}

pub(super) struct NativeValues {
    config: Option<String>,
    problems: Vec<String>,
}

impl NativeValues {
    pub(super) fn from_report(report: &Value) -> Self {
        Self {
            config: report["config"].as_str().map(str::to_owned),
            problems: report["problems"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .map(str::to_owned)
                .collect(),
        }
    }

    pub(super) fn compare(&self, without: &Preview) -> String {
        let mut lines =
            vec!["Current draft compared with the same draft without this edit.".into()];
        for (title, problems) in [
            (
                "Without this edit",
                Self::from_report(&without.report).problems,
            ),
            ("With this edit", self.problems.clone()),
        ] {
            if !problems.is_empty() {
                lines.push(format!("\n{title}"));
                lines.extend(problems);
            }
        }
        lines.push("\nNative .config changes".into());
        match (without.report["config"].as_str(), self.config.as_deref()) {
            (Some(before), Some(after)) => {
                let changes = nxrs_build::config_edit::native_differences(before, after);
                if changes.is_empty() {
                    lines.push("No effective Kconfig value changed.".into());
                } else {
                    lines.extend(changes);
                }
            }
            _ => lines
                .push("Both drafts need an effective native configuration for comparison.".into()),
        }
        lines.join("\n")
    }
}

pub(super) fn review(
    preview: Option<&Preview>,
    impact: Option<&Impact>,
    save_error: Option<&str>,
    pending: bool,
    retry: bool,
) -> String {
    let Some(preview) = preview else {
        return "Resolving the draft…".into();
    };
    let problems = preview.report["problems"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_default();
    let problem_count = problems.len() + usize::from(save_error.is_some());
    let native_changes = impact.map_or_else(
        || "native changes unavailable".into(),
        |impact| counted(impact.len(), "native change"),
    );
    let mut rows = Vec::new();
    if pending {
        rows.push("Resolving latest draft · previous preview below".into());
    }
    rows.push(format!(
        "{} · {native_changes} · {}",
        counted(preview.authored.len(), "source edit"),
        counted(problem_count, "problem"),
    ));
    rows.push(
        if retry {
            "Saved; sync failed · S Retry sync (sources are already saved)"
        } else if pending {
            "Wait for resolution before saving."
        } else if !problems.is_empty() {
            "Resolve the problems below before saving."
        } else if save_error.is_some() {
            "Save failed · review the error below before retrying."
        } else if preview.edits.is_empty() {
            "No source changes to save."
        } else {
            "Ready to save and sync · S Save & sync"
        }
        .into(),
    );

    if problem_count > 0 {
        rows.push("\nProblems to resolve".into());
        rows.extend(
            problems
                .iter()
                .filter_map(Value::as_str)
                .map(|problem| format!("  {problem}")),
        );
        if let Some(error) = save_error {
            rows.push(format!("  {error}"));
        }
    }
    if let Some(impact) = impact.filter(|impact| impact.len() > 0) {
        rows.push("\nEffective changes by NuttX group".into());
        rows.extend(impact.chart());
    }
    rows.push(
        if retry {
            "\nSaved source edits"
        } else {
            "\nYour source edits"
        }
        .into(),
    );
    if preview.authored.is_empty() {
        rows.push("  None".into());
    } else {
        rows.push("Shared destinations affect every profile that uses them.".into());
        rows.extend(preview.authored.iter().map(|line| format!("  {line}")));
    }
    rows.push("\nResulting native changes".into());
    match impact {
        Some(impact) if impact.len() > 0 => rows.extend(impact.lines.iter().cloned()),
        Some(_) => rows.push("  None".into()),
        None => rows.push("  Unavailable until the draft resolves against a baseline.".into()),
    }
    rows.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;
    use nxrs_build::config_edit::problem;
    use serde_json::json;

    #[test]
    fn unavailable_summary_preserves_native_alternatives_and_separates_location() {
        let catalog = json!({"TARGET":{
            "type":"bool", "effective":"n", "visibility":"n",
            "requires":{"expression":"CONFIG_A || CONFIG_B", "value":"n"},
            "prerequisites":["A", "B"],
            "locations":[{"prompt":"Optional subsystem", "menu":["Features", "Optional"],
                "help":"Long explanatory help follows the actual restriction."}]
        }, "A":{"type":"bool", "effective":"n", "locations":[{"prompt":"First route"}]},
            "B":{"type":"bool", "effective":"n", "locations":[{"prompt":"Second route"}]}});
        let summary = detail("TARGET", &catalog, &Draft::default(), false, false, None);
        assert!(summary.starts_with("Optional subsystem\nCONFIG_TARGET\nCurrent value: Off (n)"));
        assert!(summary.contains("Unavailable · native requirements are not met"));
        assert!(summary.contains("Requires CONFIG_A || CONFIG_B (n)"));
        assert!(summary.contains("Current inputs: First route: Off (n); Second route: Off (n)"));
        assert!(summary.contains("Location: Features › Optional"));
        assert!(summary.contains("p Relationship map"));
        assert!(summary.find("Requires").unwrap() < summary.find("Long explanatory help").unwrap());
        assert!(!summary.contains("Default"));
    }

    #[test]
    fn prompt_visibility_is_not_misreported_as_a_failed_direct_dependency() {
        let catalog = json!({"TARGET":{
            "type":"bool", "effective":"n", "visibility":"n",
            "requires":{"expression":"y", "value":"y"},
            "locations":[{"prompt":"Hidden feature", "menu":["Features"],
                "prompt_condition":{"expression":"CONFIG_EXPERT || CONFIG_TEST", "value":"n"}}]
        }});
        let summary = detail("TARGET", &catalog, &Draft::default(), false, false, None);
        assert!(summary.contains("Unavailable · no visible prompt"));
        assert!(summary.contains("Prompt condition: CONFIG_EXPERT || CONFIG_TEST (n)"));
        assert!(!summary.contains("native requirements are not met"));
        assert!(!summary.contains("Requires"));
    }

    #[test]
    fn resource_pin_ownership_and_string_values_are_presented_truthfully() {
        let catalog = json!({
            "PIN":{"type":"int", "effective":"12", "visibility":"y",
                "ownership":{"owner":"resources.i2c.kconfig.PIN", "source":"board.toml"}},
            "TEXT":{"type":"string", "effective":"n", "visibility":"y"}
        });
        let mut draft = Draft::default();
        draft.pins.insert("PIN".into(), 14);
        let editable = detail("PIN", &catalog, &draft, false, true, None);
        assert!(editable.contains("Editable resource pin"));
        assert!(editable.contains("Pending request: 14"));
        assert!(editable.contains("Save destination: board.toml"));
        assert!(!editable.contains("Read-only"));
        assert!(detail("PIN", &catalog, &draft, false, false, None).contains("Read-only"));
        assert!(
            detail("TEXT", &catalog, &draft, false, false, None).contains("Current value: \"n\"")
        );
    }

    #[test]
    fn review_keeps_blockers_before_large_change_lists_and_retains_destinations() {
        let before = json!({"symbols":(0..40).map(|i| (format!("OPTION_{i:02}"), json!({"effective":"n"}))).collect::<serde_json::Map<_,_>>()});
        let after = json!({"symbols":(0..40).map(|i| (format!("OPTION_{i:02}"), json!({"effective":"y"}))).collect::<serde_json::Map<_,_>>(),
            "problems":["Requested value cannot take effect."]});
        let mut preview = problem(String::new());
        preview.report = after;
        preview
            .authored
            .push("product/native.conf\n  CONFIG_OPTION_00: n → y".into());
        let impact = Impact::between(Some(&before), &preview.report);
        let text = review(Some(&preview), impact.as_ref(), None, false, false);
        assert!(text.starts_with("1 source edit · 40 native changes · 1 problem"));
        assert!(
            text.find("Requested value cannot take effect").unwrap()
                < text.find("Your source edits").unwrap()
        );
        assert!(text.contains("product/native.conf"));
        assert!(text.contains(" 40  Top-level settings"));
        assert!(text.contains("CONFIG_OPTION_39: n → y"));
        assert!(!text.contains("Ready to save"));
    }

    #[test]
    fn pending_and_retry_reviews_identify_their_actual_state() {
        let mut preview = problem(String::new());
        preview.report = json!({"symbols":{}, "problems":[]});
        preview
            .authored
            .push("product/native.conf\n  CONFIG_DEBUG: n → y".into());
        preview
            .edits
            .insert("product/native.conf".into(), "CONFIG_DEBUG=y\n".into());
        let impact = Impact::between(Some(&preview.report), &preview.report);
        let pending = review(Some(&preview), impact.as_ref(), None, true, false);
        assert!(pending.starts_with("Resolving latest draft · previous preview below"));
        assert!(!pending.contains("Ready to save"));
        let retry = review(
            Some(&preview),
            impact.as_ref(),
            Some("Compiler unavailable\nFull diagnostic"),
            false,
            true,
        );
        assert!(retry.contains("sources are already saved"));
        assert!(retry.contains("Saved source edits"));
        assert!(retry.contains("Compiler unavailable\nFull diagnostic"));
        assert!(!retry.contains("Ready to save"));
    }
}
