use crate::model::{CatalogEntry, Finding, FindingKind, Status, Stream};
use regex::Regex;
use std::time::Duration;
use tokio::process::Command;
use tokio::time::timeout;

/// If `path` resolves through symlinks to a name in `skip`, returns that name.
fn resolved_skip_name(path: &std::path::Path, skip: &[String]) -> Option<String> {
    if skip.is_empty() {
        return None;
    }
    let real = std::fs::canonicalize(path).ok()?;
    let stem = real.file_stem()?.to_str()?;
    skip.iter().find(|name| name.as_str() == stem).cloned()
}

pub async fn probe(entry: &CatalogEntry, timeout_ms: u64) -> Finding {
    let mut best: Option<Finding> = None;
    for command in std::iter::once(&entry.command).chain(entry.alt_commands.iter()) {
        let finding = probe_command(entry, command, timeout_ms).await;
        if finding.status == Status::Installed {
            return finding;
        }
        // Keep the most informative failure: an existing-but-errored command beats a not-found one.
        best = Some(match best {
            Some(prev) if prev.status != Status::NotFound => prev,
            _ => finding,
        });
    }
    best.unwrap_or_else(|| not_found(entry))
}

fn not_found(entry: &CatalogEntry) -> Finding {
    Finding {
        name: entry.name.clone(),
        category: entry.category.clone(),
        kind: FindingKind::Binary,
        status: Status::NotFound,
        version: None,
        source: None,
        path: None,
        detail: None,
    }
}

async fn probe_command(entry: &CatalogEntry, command: &str, timeout_ms: u64) -> Finding {
    let path = which::which(command).ok();
    let mut finding = Finding {
        name: entry.name.clone(),
        category: entry.category.clone(),
        kind: FindingKind::Binary,
        status: Status::NotFound,
        version: None,
        source: path.as_deref().and_then(super::source::classify),
        path,
        detail: None,
    };
    let Some(path) = &finding.path else {
        return finding;
    };

    if let Some(real) = resolved_skip_name(path, &entry.skip_if_realpath) {
        // Report as not-found: the command points at a program we deliberately don't run.
        finding.source = None;
        finding.path = None;
        finding.detail = Some(format!("resolves to {real}"));
        return finding;
    }

    finding.status = Status::ProbeError;

    let mut cmd = Command::new(path);
    cmd.args(&entry.args);
    cmd.kill_on_drop(true);
    // Never let a probed tool read the terminal; some open an interactive editor and corrupt the TTY.
    cmd.stdin(std::process::Stdio::null());
    // Force a stable locale so version strings stay ASCII regardless of the host language.
    cmd.env("LC_ALL", "C").env("LANG", "C");
    for (key, value) in &entry.env {
        cmd.env(key, value);
    }

    let exec = cmd.output();
    let output = match timeout(Duration::from_millis(timeout_ms), exec).await {
        Ok(Ok(o)) => o,
        Ok(Err(e)) => {
            finding.detail = Some(format!("spawn failed: {}", e));
            return finding;
        }
        Err(_) => {
            finding.status = Status::Timeout;
            finding.detail = Some(format!("timed out after {}ms", timeout_ms));
            return finding;
        }
    };

    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);

    let haystack: String = match entry.stream {
        Stream::Stdout => stdout.into_owned(),
        Stream::Stderr => stderr.into_owned(),
        Stream::Both => format!("{}\n{}", stdout, stderr),
    };

    if let Some(not_found_regex) = &entry.not_found_regex {
        let re = match Regex::new(not_found_regex) {
            Ok(re) => re,
            Err(e) => {
                finding.detail = Some(format!("invalid not_found_regex: {}", e));
                return finding;
            }
        };
        if re.is_match(&haystack) {
            finding.status = Status::NotFound;
            finding.detail = Some(format!(
                "not_found_regex {:?} matched output",
                not_found_regex
            ));
            return finding;
        }
    }

    let re = match Regex::new(&entry.version_regex) {
        Ok(re) => re,
        Err(e) => {
            finding.detail = Some(format!("invalid version_regex: {}", e));
            return finding;
        }
    };
    let version = re
        .captures(&haystack)
        .and_then(|c| c.get(1))
        .map(|m| m.as_str().to_string());

    if version.is_some() {
        finding.status = Status::Installed;
        finding.version = version;
    } else {
        finding.detail = Some(format!(
            "version regex {:?} did not match output: {:?}",
            entry.version_regex,
            haystack.trim()
        ));
    }
    finding
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use crate::model::Category;

    fn entry(command: &str, args: &[&str]) -> CatalogEntry {
        CatalogEntry {
            name: command.to_string(),
            command: command.to_string(),
            alt_commands: Vec::new(),
            args: args.iter().map(|a| a.to_string()).collect(),
            stream: Stream::Stdout,
            version_regex: r"(\d+\.\d+)".to_string(),
            not_found_regex: None,
            skip_if_realpath: Vec::new(),
            env: std::collections::BTreeMap::new(),
            category: Category::Utility,
        }
    }

    #[tokio::test]
    async fn slow_command_reports_timeout_not_error() {
        let finding = probe(&entry("sleep", &["5"]), 20).await;
        assert_eq!(finding.status, Status::Timeout);
    }

    #[tokio::test]
    async fn falls_through_to_alt_command() {
        let mut e = entry("envprobe-nonexistent-primary", &["5"]);
        e.alt_commands = vec!["sleep".to_string()];
        // Primary is missing, so the probe reaches the alt (sleep), which times out.
        let finding = probe(&e, 20).await;
        assert_eq!(finding.status, Status::Timeout);
    }

    #[test]
    fn skips_command_that_resolves_to_listed_binary() {
        let dir = std::env::temp_dir().join(format!("envprobe-skip-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let target = dir.join("pico");
        std::fs::write(&target, b"#!/bin/sh\n").unwrap();
        let link = dir.join("nano");
        let _ = std::fs::remove_file(&link);
        std::os::unix::fs::symlink(&target, &link).unwrap();

        assert_eq!(
            resolved_skip_name(&link, &["pico".to_string()]),
            Some("pico".to_string())
        );
        assert_eq!(resolved_skip_name(&link, &["vi".to_string()]), None);
        assert_eq!(resolved_skip_name(&target, &[]), None);

        std::fs::remove_dir_all(&dir).ok();
    }
}
