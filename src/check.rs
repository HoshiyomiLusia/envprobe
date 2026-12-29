use crate::model::{Finding, Status};
use anyhow::{Context, Result};
use semver::{Version, VersionReq};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fmt::Write;
use std::path::Path;

#[derive(Deserialize, Serialize)]
pub struct Manifest {
    tools: BTreeMap<String, String>,
}

#[derive(Serialize)]
pub struct Report {
    pub ok: bool,
    tools: BTreeMap<String, ToolResult>,
}

#[derive(Serialize)]
struct ToolResult {
    status: &'static str,
    version: Option<String>,
    required: String,
}

pub fn load(path: &Path) -> Result<Manifest> {
    let text = std::fs::read_to_string(path)
        .with_context(|| format!("failed to read {}", path.display()))?;
    toml::from_str(&text).with_context(|| format!("invalid manifest {}", path.display()))
}

fn parse_version(raw: &str) -> Option<Version> {
    let raw = raw.trim();
    let text = raw.strip_prefix('v').unwrap_or(raw);
    let end = text.find(['-', '+']).unwrap_or(text.len());
    let (numbers, suffix) = text.split_at(end);
    match numbers.split('.').count() {
        1 => Version::parse(&format!("{numbers}.0.0{suffix}")),
        2 => Version::parse(&format!("{numbers}.0{suffix}")),
        _ => Version::parse(text),
    }
    .ok()
}

/// Finding names a manifest key may refer to by its command alias, so a manifest
/// can write either `code` or `vscode`. Only used for lookup, not for --freeze.
fn alias_targets(name: &str) -> &'static [&'static str] {
    match name {
        "code" => &["vscode"],
        _ => &[],
    }
}

fn installed(findings: &[Finding]) -> BTreeMap<&str, Vec<Option<&str>>> {
    let mut tools = BTreeMap::new();
    for f in findings.iter().filter(|f| f.status == Status::Installed) {
        tools
            .entry(f.name.as_str())
            .or_insert_with(Vec::new)
            .push(f.version.as_deref());
    }
    for versions in tools.values_mut() {
        versions.sort_by_cached_key(|v| std::cmp::Reverse(v.and_then(parse_version)));
    }
    tools
}

pub fn check(manifest: &Manifest, findings: &[Finding]) -> Result<Report> {
    let installed = installed(findings);
    let mut tools = BTreeMap::new();
    for (name, required) in &manifest.tools {
        let req = VersionReq::parse(required)
            .with_context(|| format!("invalid requirement for {name}: {required}"))?;
        let versions = installed
            .get(name.as_str())
            .or_else(|| alias_targets(name).iter().find_map(|a| installed.get(a)))
            .map(Vec::as_slice)
            .unwrap_or_default();
        let matched = versions.iter().find(|version| {
            required.trim() == "*"
                || version
                    .and_then(parse_version)
                    .is_some_and(|v| req.matches(&v))
        });
        let status = if versions.is_empty() {
            "missing"
        } else if matched.is_some() {
            "ok"
        } else {
            "version"
        };
        let version = matched
            .copied()
            .flatten()
            .or_else(|| versions.first().copied().flatten())
            .map(str::to_owned);
        tools.insert(
            name.clone(),
            ToolResult {
                status,
                version,
                required: required.clone(),
            },
        );
    }
    Ok(Report {
        ok: tools.values().all(|t| t.status == "ok"),
        tools,
    })
}

impl Report {
    pub fn render(&self, json: bool) -> Result<String> {
        if json {
            return Ok(format!("{}\n", serde_json::to_string_pretty(self)?));
        }
        let mut text = String::new();
        for (name, tool) in &self.tools {
            let version = tool.version.as_deref().unwrap_or("unknown");
            match tool.status {
                "ok" => writeln!(text, "{name}: ok"),
                "missing" => writeln!(text, "{name}: missing"),
                _ => writeln!(
                    text,
                    "{name}: version {version} vs required {}",
                    tool.required
                ),
            }?;
        }
        Ok(text)
    }
}

pub fn freeze(findings: &[Finding]) -> Result<String> {
    let mut tools = BTreeMap::new();
    for (name, versions) in installed(findings) {
        let requirement = versions
            .first()
            .copied()
            .flatten()
            .and_then(parse_version)
            .map(|v| format!(">={v}"))
            .unwrap_or_else(|| "*".into());
        tools.insert(name.to_owned(), requirement);
    }
    Ok(toml::to_string(&Manifest { tools })?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Category, FindingKind};

    fn tool(name: &str, version: Option<&str>) -> Finding {
        Finding {
            name: name.into(),
            category: Category::Language,
            kind: FindingKind::Binary,
            status: Status::Installed,
            version: version.map(str::to_owned),
            source: None,
            path: None,
            detail: None,
        }
    }

    #[test]
    fn checks_versions_and_presence() {
        let manifest = toml::from_str(
            r#"[tools]
git = ">=2.30"
python = ">=3.10"
node = "*"
ruby = "*"
go = ">=1"
"#,
        )
        .unwrap();
        let findings = [
            tool("git", Some("2.40.1")),
            tool("python", Some("3.9")),
            tool("node", None),
            tool("go", Some("bogus")),
        ];
        let report = check(&manifest, &findings).unwrap();
        assert!(!report.ok);
        assert_eq!(report.tools["git"].status, "ok");
        assert_eq!(report.tools["python"].status, "version");
        assert_eq!(report.tools["node"].status, "ok");
        assert_eq!(report.tools["ruby"].status, "missing");
        assert_eq!(report.tools["go"].status, "version");
        assert!(report
            .render(false)
            .unwrap()
            .contains("version 3.9 vs required >=3.10"));
    }

    #[test]
    fn accepts_any_matching_runtime_and_rejects_invalid_requirements() {
        let findings = [tool("node", Some("v20.1.2")), tool("node", Some("18.4"))];
        let manifest = toml::from_str("[tools]\nnode = '<19'").unwrap();
        let report = check(&manifest, &findings).unwrap();
        assert!(report.ok);
        assert_eq!(report.tools["node"].version.as_deref(), Some("18.4"));
        let manifest = toml::from_str("[tools]\nnode = '>=invalid'").unwrap();
        assert!(check(&manifest, &findings).is_err());
    }

    #[test]
    fn manifest_code_matches_vscode_finding() {
        let findings = [tool("vscode", Some("1.151.1"))];
        let manifest = toml::from_str("[tools]\ncode = '>=1.90'").unwrap();
        let report = check(&manifest, &findings).unwrap();
        assert!(report.ok);
        assert_eq!(report.tools["code"].status, "ok");
        assert_eq!(report.tools["code"].version.as_deref(), Some("1.151.1"));
    }

    #[test]
    fn freeze_round_trip() {
        let findings = [
            tool("node", Some("v9.0.0")),
            tool("node", Some("20.1.0")),
            tool("unknown", None),
            tool("conda:base", Some("stable")),
            Finding {
                status: Status::NotFound,
                ..tool("absent", None)
            },
            Finding {
                status: Status::ProbeError,
                ..tool("error", None)
            },
        ];
        let manifest: Manifest = toml::from_str(&freeze(&findings).unwrap()).unwrap();
        assert_eq!(manifest.tools.len(), 3);
        assert_eq!(manifest.tools["node"], ">=20.1.0");
        assert_eq!(manifest.tools["unknown"], "*");
        assert_eq!(manifest.tools["conda:base"], "*");
        assert!(check(&manifest, &findings).unwrap().ok);
    }
}
