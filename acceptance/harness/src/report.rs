//! Report rendering: Markdown for humans, JSON for machines.
//!
//! The report never upgrades a verdict: a blocked case stays blocked, and a
//! missing run is reported as missing. The project constitution forbids
//! recording an unrun check as passed.

use std::collections::BTreeMap;
use std::fmt::Write as _;

use crate::env::Context;
use crate::json::Json;
use crate::verdict::{Status, Verdict};

/// A full acceptance run.
pub struct Report {
    pub groups: Vec<(String, String, Vec<Verdict>)>,
    pub baseline_commit: String,
    pub utiny_path: String,
    pub target_triple: String,
    pub started_unix_ms: u128,
    pub total_elapsed_ms: u128,
}

impl Report {
    pub fn new(context: &Context, groups: Vec<(String, String, Vec<Verdict>)>) -> Self {
        Self {
            groups,
            baseline_commit: git_head(&context.repo_root),
            utiny_path: context.utiny.display().to_string(),
            target_triple: context.target_triple.clone(),
            started_unix_ms: now_ms(),
            total_elapsed_ms: 0,
        }
    }

    pub fn verdicts(&self) -> impl Iterator<Item = &Verdict> {
        self.groups.iter().flat_map(|(_, _, items)| items.iter())
    }

    pub fn counts(&self) -> BTreeMap<&'static str, usize> {
        let mut counts = BTreeMap::new();
        for key in ["PASS", "FAIL", "BLOCKED", "SKIPPED"] {
            counts.insert(key, 0);
        }
        for verdict in self.verdicts() {
            *counts.entry(verdict.status.label()).or_insert(0) += 1;
        }
        counts
    }

    /// Release recommendation: any FAIL or BLOCKED blocks a release.
    pub fn recommendation(&self) -> &'static str {
        let counts = self.counts();
        if counts.get("FAIL").copied().unwrap_or(0) > 0 {
            "不通过：存在 FAIL 项"
        } else if counts.get("BLOCKED").copied().unwrap_or(0) > 0 {
            "暂不判定：存在 BLOCKED 项，验收不完整"
        } else {
            "通过：全部用例 PASS"
        }
    }

    pub fn to_markdown(&self) -> String {
        let mut out = String::new();
        let counts = self.counts();
        let _ = writeln!(out, "# UTinyCompiler 企业级验收报告");
        let _ = writeln!(out);
        let _ = writeln!(out, "- 生成时间（Unix ms）: {}", self.started_unix_ms);
        let _ = writeln!(out, "- 基线 commit: `{}`", self.baseline_commit);
        let _ = writeln!(out, "- 被测二进制: `{}`", self.utiny_path);
        let _ = writeln!(out, "- 原生目标三元组: `{}`", self.target_triple);
        let _ = writeln!(out, "- 总耗时: {} ms", self.total_elapsed_ms);
        let _ = writeln!(out);
        let _ = writeln!(out, "## 结论");
        let _ = writeln!(out);
        let _ = writeln!(out, "**{}**", self.recommendation());
        let _ = writeln!(out);
        let _ = writeln!(
            out,
            "| PASS | FAIL | BLOCKED | SKIPPED |\n|---|---|---|---|\n| {} | {} | {} | {} |",
            counts.get("PASS").copied().unwrap_or(0),
            counts.get("FAIL").copied().unwrap_or(0),
            counts.get("BLOCKED").copied().unwrap_or(0),
            counts.get("SKIPPED").copied().unwrap_or(0),
        );
        let _ = writeln!(out);

        for (name, dimension, verdicts) in &self.groups {
            let _ = writeln!(out, "## {dimension}（`{name}`）");
            let _ = writeln!(out);
            for verdict in verdicts {
                render_verdict(&mut out, verdict);
            }
        }
        out
    }

    pub fn to_json(&self) -> String {
        let mut root = BTreeMap::new();
        root.insert(
            "baseline_commit".to_owned(),
            Json::Str(self.baseline_commit.clone()),
        );
        root.insert("utiny".to_owned(), Json::Str(self.utiny_path.clone()));
        root.insert(
            "target_triple".to_owned(),
            Json::Str(self.target_triple.clone()),
        );
        root.insert(
            "started_unix_ms".to_owned(),
            Json::Number(self.started_unix_ms as f64),
        );
        root.insert(
            "total_elapsed_ms".to_owned(),
            Json::Number(self.total_elapsed_ms as f64),
        );
        root.insert(
            "recommendation".to_owned(),
            Json::Str(self.recommendation().to_owned()),
        );

        let mut counts = BTreeMap::new();
        for (key, value) in self.counts() {
            counts.insert(key.to_owned(), Json::Number(value as f64));
        }
        root.insert("counts".to_owned(), Json::Object(counts));

        let mut groups = Vec::new();
        for (name, dimension, verdicts) in &self.groups {
            let mut group = BTreeMap::new();
            group.insert("name".to_owned(), Json::Str(name.clone()));
            group.insert("dimension".to_owned(), Json::Str(dimension.clone()));
            let items: Vec<Json> = verdicts.iter().map(verdict_json).collect();
            group.insert("cases".to_owned(), Json::Array(items));
            groups.push(Json::Object(group));
        }
        root.insert("groups".to_owned(), Json::Array(groups));

        Json::Object(root).to_compact()
    }
}

fn render_verdict(out: &mut String, verdict: &Verdict) {
    let _ = writeln!(
        out,
        "### {} {} — {}",
        verdict.id, verdict.title, verdict.status
    );
    let _ = writeln!(out);
    let _ = writeln!(out, "- **通过标准**: {}", verdict.criterion);
    let _ = writeln!(out, "- **实测结果**: {}", verdict.observed);
    if !verdict.method.is_empty() {
        let _ = writeln!(out, "- **验证方法**: {}", verdict.method);
    }
    let _ = writeln!(out, "- **耗时**: {} ms", verdict.elapsed_ms);
    if !verdict.evidence.is_empty() {
        let _ = writeln!(out, "- **证据**:");
        for line in &verdict.evidence {
            let _ = writeln!(out, "  - `{}`", line.replace('`', "'"));
        }
    }
    let _ = writeln!(out);
}

fn verdict_json(verdict: &Verdict) -> Json {
    let mut map = BTreeMap::new();
    map.insert("id".to_owned(), Json::Str(verdict.id.clone()));
    map.insert("title".to_owned(), Json::Str(verdict.title.clone()));
    map.insert(
        "status".to_owned(),
        Json::Str(verdict.status.label().to_owned()),
    );
    map.insert("criterion".to_owned(), Json::Str(verdict.criterion.clone()));
    map.insert("observed".to_owned(), Json::Str(verdict.observed.clone()));
    map.insert("method".to_owned(), Json::Str(verdict.method.clone()));
    map.insert(
        "elapsed_ms".to_owned(),
        Json::Number(verdict.elapsed_ms as f64),
    );
    map.insert(
        "evidence".to_owned(),
        Json::Array(
            verdict
                .evidence
                .iter()
                .map(|line| Json::Str(line.clone()))
                .collect(),
        ),
    );
    Json::Object(map)
}

/// Best-effort baseline commit; an unavailable git context is reported as such.
fn git_head(repo_root: &std::path::Path) -> String {
    let args = vec![
        "-C".to_owned(),
        repo_root.display().to_string(),
        "rev-parse".to_owned(),
        "HEAD".to_owned(),
    ];
    let invocation = crate::proc::Invocation::new("git", &args, std::time::Duration::from_secs(10));
    match crate::proc::run(&invocation) {
        Ok(outcome) if outcome.success() => outcome.stdout.trim().to_owned(),
        _ => "<unavailable>".to_owned(),
    }
}

fn now_ms() -> u128 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|value| value.as_millis())
        .unwrap_or(0)
}

/// True when any case blocks a release.
pub fn blocks_release(status: Status) -> bool {
    status.is_bad()
}
