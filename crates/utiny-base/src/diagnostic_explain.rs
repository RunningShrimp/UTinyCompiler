use std::collections::BTreeMap;
use std::fmt::Write as _;

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExplainExample {
    pub bad: String,
    pub good: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExplainRule {
    pub explain_id: String,
    pub code: String,
    pub category: String,
    pub stage: String,
    pub summary: String,
    pub rule: String,
    pub applicable_profiles: Vec<String>,
    pub examples: Vec<ExplainExample>,
}

impl ExplainRule {
    /// Renders an authoritative pure-ASCII `rustc --explain`-style explanation.
    pub fn render_human(&self) -> String {
        let mut out = String::new();
        let _ = writeln!(out, "{}: {}", self.code, self.summary);
        let _ = writeln!(out);
        let _ = writeln!(out, "Stage: {}", self.stage);
        if !self.applicable_profiles.is_empty() {
            let _ = writeln!(out, "Profiles: {}", self.applicable_profiles.join(", "));
        }
        let _ = writeln!(out);
        let _ = writeln!(out, "Rule:");
        let _ = writeln!(out, "  {}", self.rule);
        for (idx, ex) in self.examples.iter().enumerate() {
            let _ = writeln!(out);
            if self.examples.len() > 1 {
                let _ = writeln!(out, "Example {}:", idx + 1);
            } else {
                let _ = writeln!(out, "Example:");
            }
            let _ = writeln!(out, "  Erroneous code:");
            for line in ex.bad.lines() {
                let _ = writeln!(out, "    {line}");
            }
            let _ = writeln!(out, "  Fixed code:");
            for line in ex.good.lines() {
                let _ = writeln!(out, "    {line}");
            }
            if let Some(note) = &ex.note {
                let _ = writeln!(out, "  Note: {note}");
            }
        }
        out
    }
}

#[derive(Debug, Clone, Default)]
pub struct ExplainRegistry {
    rules: BTreeMap<String, ExplainRule>,
    aliases: BTreeMap<String, String>,
}

impl ExplainRegistry {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn register(&mut self, rule: ExplainRule) {
        self.rules.insert(rule.explain_id.clone(), rule);
    }

    pub fn register_unique(&mut self, rule: ExplainRule) -> Result<(), String> {
        if self.rules.contains_key(&rule.explain_id) {
            return Err(format!("duplicate explain_id: {}", rule.explain_id));
        }
        self.rules.insert(rule.explain_id.clone(), rule);
        Ok(())
    }

    pub fn rules(&self) -> &BTreeMap<String, ExplainRule> {
        &self.rules
    }

    pub fn aliases(&self) -> &BTreeMap<String, String> {
        &self.aliases
    }

    pub fn merge_rule(&mut self, rule: ExplainRule) {
        if let Some(existing) = self.rules.get_mut(&rule.explain_id) {
            if !existing.applicable_profiles.iter().any(|p| p == "*") {
                for p in rule.applicable_profiles {
                    if !existing.applicable_profiles.contains(&p) {
                        existing.applicable_profiles.push(p);
                    }
                }
            }
        } else {
            self.rules.insert(rule.explain_id.clone(), rule);
        }
    }

    pub fn register_alias(&mut self, alias_id: impl Into<String>, target_id: impl Into<String>) {
        self.aliases.insert(alias_id.into(), target_id.into());
    }

    pub fn lookup(&self, id: &str, profile: Option<&str>) -> Option<ExplainRule> {
        let mut rule = if let Some(found) = self.rules.get(id) {
            found.clone()
        } else {
            let target = self.aliases.get(id)?;
            let mut found = self.rules.get(target)?.clone();
            found.explain_id = id.to_owned();
            found
        };
        if let Some(requested) = profile {
            let matches_profile = rule.applicable_profiles.is_empty()
                || rule
                    .applicable_profiles
                    .iter()
                    .any(|p| p == "*" || p == requested);
            if !matches_profile {
                return None;
            }
        }
        rule.explain_id = id.to_owned();
        Some(rule)
    }

    pub fn all_ids(&self) -> Vec<String> {
        let mut ids: Vec<String> = self
            .rules
            .keys()
            .chain(self.aliases.keys())
            .cloned()
            .collect();
        ids.sort();
        ids.dedup();
        ids
    }
}
