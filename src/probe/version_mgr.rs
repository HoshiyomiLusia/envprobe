use crate::model::{Category, Finding, FindingKind, Status};
use regex::Regex;
use std::path::{Path, PathBuf};
use std::time::Duration;
use tokio::process::Command;
use tokio::time::timeout;

pub async fn probe_all(timeout_ms: u64) -> Vec<Finding> {
    let managers = ["mise", "volta", "fnm", "jenv", "rustup", "proto", "vfox"];
    let (pyenv, nvm, rbenv, asdf, conda, extra) = tokio::join!(
        probe_pyenv(timeout_ms),
        probe_nvm(),
        probe_rbenv(timeout_ms),
        probe_asdf(timeout_ms),
        probe_conda(timeout_ms),
        futures::future::join_all(managers.map(|name| probe_cli(name, timeout_ms))),
    );
    let mut findings = Vec::new();
    findings.extend(pyenv);
    findings.extend(nvm);
    findings.extend(rbenv);
    findings.extend(asdf);
    findings.extend(conda);
    findings.extend(extra.into_iter().flatten());
    findings.extend(probe_sdkman());
    findings
}

async fn probe_pyenv(timeout_ms: u64) -> Vec<Finding> {
    let Ok(path) = which::which("pyenv") else {
        return Vec::new();
    };
    let mut out = Vec::new();
    let version = run_extract(&path, &["--version"], r"pyenv (\S+)", timeout_ms).await;
    out.push(Finding {
        name: "pyenv".to_string(),
        category: Category::VersionManager,
        kind: FindingKind::VersionManager,
        status: Status::Installed,
        version,
        source: super::source::classify(&path),
        path: Some(path.clone()),
        detail: None,
    });
    for v in run_list(&path, &["versions", "--bare"], timeout_ms)
        .await
        .lines()
    {
        let v = v.trim().to_string();
        if v.is_empty() || v == "system" {
            continue;
        }
        out.push(Finding {
            name: "python".to_string(),
            category: Category::Language,
            kind: FindingKind::ManagedRuntime {
                manager: "pyenv".to_string(),
            },
            status: Status::Installed,
            version: Some(v),
            source: None,
            path: None,
            detail: None,
        });
    }
    out
}

async fn probe_nvm() -> Vec<Finding> {
    let home = std::env::var("HOME").unwrap_or_default();
    if home.is_empty() {
        return Vec::new();
    }
    let nvm_dir = PathBuf::from(&home).join(".nvm");
    if !nvm_dir.is_dir() {
        return Vec::new();
    }
    let mut out = Vec::new();
    if nvm_dir.join("nvm.sh").exists() {
        out.push(Finding {
            name: "nvm".to_string(),
            category: Category::VersionManager,
            kind: FindingKind::VersionManager,
            status: Status::Installed,
            version: None,
            source: super::source::classify(&nvm_dir),
            path: Some(nvm_dir.clone()),
            detail: Some("shell function".to_string()),
        });
    }
    let node_dir = nvm_dir.join("versions").join("node");
    if let Ok(entries) = std::fs::read_dir(&node_dir) {
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().to_string();
            let version = name.trim_start_matches('v').to_string();
            if version.is_empty() {
                continue;
            }
            out.push(Finding {
                name: "node".to_string(),
                category: Category::Language,
                kind: FindingKind::ManagedRuntime {
                    manager: "nvm".to_string(),
                },
                status: Status::Installed,
                version: Some(version),
                source: None,
                path: Some(entry.path()),
                detail: None,
            });
        }
    }
    out
}

async fn probe_rbenv(timeout_ms: u64) -> Vec<Finding> {
    let Ok(path) = which::which("rbenv") else {
        return Vec::new();
    };
    let mut out = Vec::new();
    let version = run_extract(&path, &["--version"], r"rbenv (\S+)", timeout_ms).await;
    out.push(Finding {
        name: "rbenv".to_string(),
        category: Category::VersionManager,
        kind: FindingKind::VersionManager,
        status: Status::Installed,
        version,
        source: super::source::classify(&path),
        path: Some(path.clone()),
        detail: None,
    });
    for v in run_list(&path, &["versions", "--bare"], timeout_ms)
        .await
        .lines()
    {
        let v = v.trim().to_string();
        if v.is_empty() || v == "system" {
            continue;
        }
        out.push(Finding {
            name: "ruby".to_string(),
            category: Category::Language,
            kind: FindingKind::ManagedRuntime {
                manager: "rbenv".to_string(),
            },
            status: Status::Installed,
            version: Some(v),
            source: None,
            path: None,
            detail: None,
        });
    }
    out
}

async fn probe_asdf(timeout_ms: u64) -> Vec<Finding> {
    let Ok(path) = which::which("asdf") else {
        return Vec::new();
    };
    let mut out = Vec::new();
    let version = run_extract(&path, &["--version"], r"v?(\d+\.\d+\.\d+\S*)", timeout_ms).await;
    out.push(Finding {
        name: "asdf".to_string(),
        category: Category::VersionManager,
        kind: FindingKind::VersionManager,
        status: Status::Installed,
        version,
        source: super::source::classify(&path),
        path: Some(path.clone()),
        detail: None,
    });
    let lines = run_list(&path, &["list"], timeout_ms).await;
    let mut current_plugin: Option<String> = None;
    for raw in lines.lines() {
        if raw.trim().is_empty() {
            continue;
        }
        if !raw.starts_with(' ') && !raw.starts_with('\t') {
            current_plugin = Some(raw.trim().to_string());
            continue;
        }
        let Some(plugin) = current_plugin.as_deref() else {
            continue;
        };
        let v = raw
            .trim()
            .trim_start_matches('*')
            .split_whitespace()
            .next()
            .unwrap_or("")
            .to_string();
        if v.is_empty() {
            continue;
        }
        out.push(runtime("asdf", plugin, &v));
    }
    out
}

async fn probe_conda(timeout_ms: u64) -> Vec<Finding> {
    let Ok(path) = which::which("conda") else {
        return Vec::new();
    };
    let mut out = Vec::new();
    let version = run_extract(&path, &["--version"], r"conda (\S+)", timeout_ms).await;
    out.push(Finding {
        name: "conda".to_string(),
        category: Category::VersionManager,
        kind: FindingKind::VersionManager,
        status: Status::Installed,
        version,
        source: super::source::classify(&path),
        path: Some(path.clone()),
        detail: None,
    });
    for line in run_list(&path, &["env", "list"], timeout_ms).await.lines() {
        let line = line.trim_end();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let parts: Vec<&str> = line.split_whitespace().collect();
        if parts.is_empty() {
            continue;
        }
        let name = parts[0];
        let env_path = parts.last().copied().unwrap_or("");
        if name.is_empty() {
            continue;
        }
        out.push(Finding {
            name: format!("conda:{}", name),
            category: Category::Language,
            kind: FindingKind::ManagedRuntime {
                manager: "conda".to_string(),
            },
            status: Status::Installed,
            version: None,
            source: None,
            path: if env_path.is_empty() {
                None
            } else {
                Some(PathBuf::from(env_path))
            },
            detail: None,
        });
    }
    out
}

async fn run_extract(path: &Path, args: &[&str], regex: &str, timeout_ms: u64) -> Option<String> {
    let fut = Command::new(path)
        .args(args)
        .stdin(std::process::Stdio::null())
        .env("LC_ALL", "C")
        .env("LANG", "C")
        .kill_on_drop(true)
        .output();
    let output = timeout(Duration::from_millis(timeout_ms), fut)
        .await
        .ok()?
        .ok()?;
    let text = format!(
        "{}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    let re = Regex::new(regex).ok()?;
    re.captures(&text)?.get(1).map(|m| m.as_str().to_string())
}

async fn run_list(path: &Path, args: &[&str], timeout_ms: u64) -> String {
    let fut = Command::new(path)
        .args(args)
        .stdin(std::process::Stdio::null())
        .env("NO_COLOR", "1")
        .env("LC_ALL", "C")
        .env("LANG", "C")
        .kill_on_drop(true)
        .output();
    match timeout(Duration::from_millis(timeout_ms), fut).await {
        Ok(Ok(output)) if output.status.success() => {
            String::from_utf8_lossy(&output.stdout).into_owned()
        }
        _ => String::new(),
    }
}

fn runtime(manager: &str, tool: &str, version: &str) -> Finding {
    let name = match tool {
        "nodejs" => "node",
        "golang" => "go",
        "jdk" => "java",
        _ => tool,
    };
    let category = match name {
        "node" | "python" | "ruby" | "go" | "java" | "php" | "rust" | "deno" | "bun" | "lua"
        | "kotlin" | "scala" | "groovy" | "elixir" | "erlang" => Category::Language,
        _ => Category::Other,
    };
    Finding {
        name: name.into(),
        category,
        kind: FindingKind::ManagedRuntime {
            manager: manager.into(),
        },
        status: Status::Installed,
        version: Some(version.to_string()),
        source: None,
        path: None,
        detail: None,
    }
}

fn parse_list(manager: &str, text: &str) -> Vec<Finding> {
    let mut findings = Vec::new();
    let mut plugin = None;
    for raw in text.lines() {
        let line =
            raw.trim_start_matches([' ', '\t', '*', '•', '●', '-', '>', '→', '│', '├', '└', '─']);
        let mut fields = line.split_whitespace();
        let Some(first) = fields.next() else { continue };
        let second = fields.next();
        let (tool, version) = match manager {
            "rustup" if first != "no" => ("rust", first),
            "jenv" if first != "system" => ("java", first),
            "fnm" if first != "system" => ("node", first),
            "volta" if first.ends_with(':') => {
                let Some(version) = second else { continue };
                let tool = match first {
                    "Node:" => "node",
                    "Yarn:" => "yarn",
                    "npm:" => "npm",
                    "pnpm:" => "pnpm",
                    _ => continue,
                };
                (tool, version)
            }
            "volta" => {
                let Some(item) = line.split_whitespace().find(|s| s.contains('@')) else {
                    continue;
                };
                let Some((name, version)) = item.rsplit_once('@') else {
                    continue;
                };
                (name, version)
            }
            "mise" => {
                let Some(version) = second else { continue };
                if line.contains("(missing)") || line.contains("(not installed)") {
                    continue;
                }
                (first, version)
            }
            "proto" | "vfox" => {
                if let Some((name, version)) = first.split_once('@') {
                    (name, version)
                } else if first
                    .trim_start_matches('v')
                    .starts_with(|c: char| c.is_ascii_digit())
                {
                    let Some(name) = plugin else { continue };
                    (name, first)
                } else {
                    let name = first.trim_end_matches(':');
                    plugin = Some(name);
                    let Some(version) = second else { continue };
                    (name, version)
                }
            }
            _ => continue,
        };
        let version = version.trim_end_matches([',', ':']);
        let version = version
            .strip_prefix('v')
            .filter(|v| v.starts_with(|c: char| c.is_ascii_digit()))
            .unwrap_or(version);
        if tool.is_empty() || version.is_empty() {
            continue;
        }
        if matches!(manager, "proto" | "vfox" | "mise")
            && !version.contains(|c: char| c.is_ascii_digit())
        {
            continue;
        }
        findings.push(runtime(manager, tool, version));
    }
    findings
}

async fn probe_cli(manager: &str, timeout_ms: u64) -> Vec<Finding> {
    let Ok(path) = which::which(manager) else {
        return Vec::new();
    };
    let args: &[&str] = match manager {
        "mise" => &["ls"],
        "jenv" => &["versions", "--bare"],
        "rustup" => &["toolchain", "list"],
        _ => &["list"],
    };
    let text = run_list(&path, args, timeout_ms).await;
    let mut findings = parse_list(manager, &text);
    let version = if matches!(manager, "proto" | "vfox") {
        run_extract(&path, &["--version"], r"v?(\d+\.\d+\.\d+\S*)", timeout_ms).await
    } else {
        None
    };
    findings.push(manager_finding(manager, path, version));
    findings
}

fn manager_finding(name: &str, path: PathBuf, version: Option<String>) -> Finding {
    Finding {
        name: name.into(),
        category: Category::VersionManager,
        kind: FindingKind::VersionManager,
        status: Status::Installed,
        version,
        source: super::source::classify(&path),
        path: Some(path),
        detail: None,
    }
}

fn probe_sdkman() -> Vec<Finding> {
    let Some(root) = std::env::var_os("SDKMAN_DIR")
        .map(PathBuf::from)
        .or_else(|| std::env::home_dir().map(|home| home.join(".sdkman")))
    else {
        return Vec::new();
    };
    let Ok(candidates) = std::fs::read_dir(root.join("candidates")) else {
        return Vec::new();
    };
    let mut findings = vec![manager_finding("sdkman", root, None)];
    for candidate in candidates.flatten() {
        let Ok(entries) = std::fs::read_dir(candidate.path()) else {
            continue;
        };
        for entry in entries.flatten() {
            let version = entry.file_name();
            if version == "current" || !entry.path().is_dir() {
                continue;
            }
            let mut finding = runtime(
                "sdkman",
                &candidate.file_name().to_string_lossy(),
                &version.to_string_lossy(),
            );
            finding.path = Some(entry.path());
            findings.push(finding);
        }
    }
    findings
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_mise_versions() {
        let tools = parse_list("mise", "Tool Version Source Requested\nnode 20.11.1 ~/.tool-versions 20\npython 3.12.2\nruby 3.1 (missing)");
        assert_eq!(tools.len(), 2);
        assert_eq!(tools[0].name, "node");
        assert_eq!(tools[0].version.as_deref(), Some("20.11.1"));
        assert_eq!(tools[1].version.as_deref(), Some("3.12.2"));
    }

    #[test]
    fn parses_other_managers() {
        for (manager, list, name, version) in [
            (
                "volta",
                "⚡ Currently active tools:\n    Node: v22.8.0 (default)",
                "node",
                "22.8.0",
            ),
            ("volta", "⚡ node@20.1.0 (default)", "node", "20.1.0"),
            ("fnm", "* v18.2.1 default\n* system", "node", "18.2.1"),
            ("jenv", "system\n17.0.2", "java", "17.0.2"),
            ("proto", "node 22.3.0", "node", "22.3.0"),
            ("vfox", "golang:\n  └── v1.22.3", "go", "1.22.3"),
        ] {
            let tools = parse_list(manager, list);
            assert_eq!(tools.len(), 1, "{manager}");
            assert_eq!(tools[0].name, name);
            assert_eq!(tools[0].version.as_deref(), Some(version));
        }
    }

    #[test]
    fn parses_rustup_toolchains() {
        let tools = parse_list(
            "rustup",
            "stable-x86_64-unknown-linux-gnu (active, default)\n1.80.0-aarch64-apple-darwin",
        );
        assert_eq!(tools.len(), 2);
        assert_eq!(tools[0].name, "rust");
        assert_eq!(
            tools[0].version.as_deref(),
            Some("stable-x86_64-unknown-linux-gnu")
        );
        assert_eq!(
            tools[1].version.as_deref(),
            Some("1.80.0-aarch64-apple-darwin")
        );
    }
}
