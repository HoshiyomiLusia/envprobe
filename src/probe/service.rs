use crate::model::{Finding, ServiceEntry};

#[cfg(any(target_os = "macos", target_os = "linux", windows))]
use crate::model::{FindingKind, Status};
#[cfg(any(target_os = "macos", target_os = "linux", windows))]
use std::time::Duration;
#[cfg(any(target_os = "macos", target_os = "linux", windows))]
use tokio::{process::Command, time::timeout};

pub async fn probe_all(entries: &[ServiceEntry], timeout_ms: u64) -> Vec<Finding> {
    #[cfg(target_os = "macos")]
    {
        return probe_macos(entries, timeout_ms).await;
    }
    #[cfg(target_os = "linux")]
    {
        return probe_linux(entries, timeout_ms).await;
    }
    #[cfg(windows)]
    {
        return probe_windows(entries, timeout_ms).await;
    }
    #[allow(unreachable_code)]
    {
        let _ = (entries, timeout_ms);
        Vec::new()
    }
}

#[cfg(any(target_os = "macos", target_os = "linux", windows))]
fn not_found(entry: &ServiceEntry) -> Finding {
    Finding {
        name: entry.name.clone(),
        category: entry.category.clone(),
        kind: FindingKind::Service { running: false },
        status: Status::NotFound,
        version: None,
        source: None,
        path: None,
        detail: None,
    }
}

#[cfg(target_os = "macos")]
async fn probe_macos(entries: &[ServiceEntry], timeout_ms: u64) -> Vec<Finding> {
    use std::collections::HashMap;

    // launchctl unavailable: report no services.
    let Ok(map): Result<HashMap<String, bool>, _> = list_launchctl(timeout_ms).await else {
        return Vec::new();
    };

    let mut findings = Vec::new();
    for entry in entries {
        let matches: Vec<(&String, bool)> = match entry.macos_match.as_deref() {
            Some(needle) => map
                .iter()
                .filter(|(label, _)| label.contains(needle))
                .map(|(label, running)| (label, *running))
                .collect(),
            None => Vec::new(),
        };

        if matches.is_empty() {
            findings.push(not_found(entry));
            continue;
        }

        for (label, running) in matches {
            findings.push(Finding {
                name: entry.name.clone(),
                category: entry.category.clone(),
                kind: FindingKind::Service { running },
                status: Status::Installed,
                version: None,
                source: None,
                path: None,
                detail: Some(format!("launchctl: {}", label)),
            });
        }
    }
    findings
}

#[cfg(target_os = "macos")]
async fn list_launchctl(
    timeout_ms: u64,
) -> anyhow::Result<std::collections::HashMap<String, bool>> {
    use std::collections::HashMap;

    let fut = Command::new("launchctl")
        .arg("list")
        .stdin(std::process::Stdio::null())
        .output();
    let output = timeout(Duration::from_millis(timeout_ms), fut).await??;
    anyhow::ensure!(
        output.status.success(),
        "launchctl exited with {}",
        output.status
    );

    let text = String::from_utf8_lossy(&output.stdout);
    let mut map = HashMap::new();
    for line in text.lines().skip(1) {
        let cols: Vec<&str> = line.split_whitespace().collect();
        if cols.len() < 3 {
            continue;
        }
        let pid = cols[0];
        let label = cols[2].to_string();
        let running = pid != "-" && !pid.is_empty();
        map.insert(label, running);
    }
    Ok(map)
}

#[cfg(target_os = "linux")]
async fn probe_linux(entries: &[ServiceEntry], timeout_ms: u64) -> Vec<Finding> {
    // No usable systemd (absent, or not booted as PID 1 in a container): no services.
    if which::which("systemctl").is_err() {
        return Vec::new();
    }

    let mut findings = Vec::new();
    for entry in entries {
        let mut matched = false;
        for unit in &entry.linux_units {
            match query_systemd(unit, timeout_ms).await {
                SystemdState::Unavailable => return Vec::new(),
                SystemdState::Active(active) => {
                    findings.push(Finding {
                        name: entry.name.clone(),
                        category: entry.category.clone(),
                        kind: FindingKind::Service { running: active },
                        status: Status::Installed,
                        version: None,
                        source: None,
                        path: None,
                        detail: Some(format!("systemd: {}", unit)),
                    });
                    matched = true;
                    break;
                }
                SystemdState::NotInstalled => continue,
            }
        }
        if !matched {
            findings.push(not_found(entry));
        }
    }
    findings
}

#[cfg(target_os = "linux")]
enum SystemdState {
    Active(bool),
    NotInstalled,
    Unavailable,
}

#[cfg(target_os = "linux")]
async fn query_systemd(unit: &str, timeout_ms: u64) -> SystemdState {
    let fut = Command::new("systemctl")
        .args([
            "show",
            unit,
            "--property=LoadState",
            "--property=ActiveState",
            "--value",
        ])
        .stdin(std::process::Stdio::null())
        .output();
    let output = match timeout(Duration::from_millis(timeout_ms), fut).await {
        Ok(Ok(o)) => o,
        Ok(Err(_)) => return SystemdState::Unavailable,
        Err(_) => return SystemdState::NotInstalled, // timeout: skip this unit
    };
    // Unknown units exit 0 (LoadState=not-found); a non-zero exit means systemd is unreachable.
    if !output.status.success() {
        return SystemdState::Unavailable;
    }
    let text = String::from_utf8_lossy(&output.stdout);
    let lines: Vec<&str> = text.lines().collect();
    if lines.len() < 2 {
        return SystemdState::NotInstalled;
    }
    let load = lines[0].trim();
    let active = lines[1].trim();
    if load == "not-found" || load.is_empty() {
        SystemdState::NotInstalled
    } else {
        SystemdState::Active(active == "active")
    }
}

#[cfg(windows)]
async fn probe_windows(entries: &[ServiceEntry], timeout_ms: u64) -> Vec<Finding> {
    let mut findings = Vec::new();
    for entry in entries {
        let mut finding = not_found(entry);
        for name in &entry.windows_services {
            let mut command = Command::new("sc.exe");
            command
                .args(["query", name])
                .stdin(std::process::Stdio::null())
                .kill_on_drop(true);
            let Ok(Ok(output)) = timeout(Duration::from_millis(timeout_ms), command.output()).await
            else {
                continue;
            };
            if !output.status.success() {
                continue;
            }
            let Some(running) = parse_sc_state(&String::from_utf8_lossy(&output.stdout)) else {
                continue;
            };
            finding.status = Status::Installed;
            finding.kind = FindingKind::Service { running };
            finding.detail = Some(format!("sc: {name}"));
            break;
        }
        findings.push(finding);
    }
    findings
}

#[cfg(any(windows, test))]
fn parse_sc_state(text: &str) -> Option<bool> {
    text.lines().find_map(|line| {
        let (key, value) = line.split_once(':')?;
        if key.trim() != "STATE" {
            return None;
        }
        let state = value.split_whitespace().next()?;
        Some(state == "4" || state == "RUNNING")
    })
}

#[cfg(test)]
mod tests {
    use super::parse_sc_state;

    #[test]
    fn windows_service_states() {
        let sample = "SERVICE_NAME: MySQL80\r\n    TYPE : 10 WIN32_OWN_PROCESS\r\n    STATE              : 4  RUNNING\r\n    WIN32_EXIT_CODE : 0";
        assert_eq!(parse_sc_state(sample), Some(true));
        assert_eq!(parse_sc_state("STATE : 1  STOPPED"), Some(false));
        assert_eq!(parse_sc_state("STATE : 2  START_PENDING"), Some(false));
        assert_eq!(parse_sc_state("[SC] OpenService FAILED 1060"), None);
    }
}
