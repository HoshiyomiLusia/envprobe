use clap::ValueEnum;
use futures::{stream, StreamExt};
use serde::Serialize;
use serde_json::Value;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::Duration;
use tokio::{process::Command, time::timeout};

#[derive(Clone, Copy, Debug, PartialEq, Eq, ValueEnum, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Manager {
    Npm,
    Pipx,
    Cargo,
    Gem,
    Go,
    Composer,
}

impl Manager {
    pub fn name(self) -> &'static str {
        match self {
            Self::Npm => "npm",
            Self::Pipx => "pipx",
            Self::Cargo => "cargo",
            Self::Gem => "gem",
            Self::Go => "go",
            Self::Composer => "composer",
        }
    }
}

#[derive(Debug, Serialize)]
pub struct Inventory {
    pub manager: Manager,
    pub directory: Option<PathBuf>,
    pub packages: BTreeMap<String, String>,
}

pub async fn probe_all(filter: &[Manager], timeout_ms: u64) -> Vec<Inventory> {
    stream::iter(Manager::value_variants().iter().copied())
        .filter(|m| std::future::ready(filter.is_empty() || filter.contains(m)))
        .map(|manager| probe(manager, timeout_ms))
        .buffered(Manager::value_variants().len())
        .filter_map(std::future::ready)
        .collect()
        .await
}

async fn run(path: &Path, args: &[&str], ms: u64) -> Option<String> {
    let output = timeout(
        Duration::from_millis(ms),
        Command::new(path)
            .args(args)
            .stdin(std::process::Stdio::null())
            .kill_on_drop(true)
            .env("COMPOSER_DISABLE_NETWORK", "1")
            .env("CARGO_NET_OFFLINE", "true")
            .env("npm_config_offline", "true")
            .env("npm_config_update_notifier", "false")
            .env("GOTOOLCHAIN", "local")
            .output(),
    )
    .await
    .ok()?
    .ok()?;
    output
        .status
        .success()
        .then(|| String::from_utf8_lossy(&output.stdout).trim().to_owned())
}

async fn directory(path: &Path, args: &[&str], ms: u64) -> Option<PathBuf> {
    let output = run(path, args, ms).await?;
    output
        .lines()
        .next()
        .filter(|s| !s.is_empty())
        .map(PathBuf::from)
}

async fn probe(manager: Manager, ms: u64) -> Option<Inventory> {
    let path = which::which(manager.name()).ok()?;
    let (directory, packages) = match manager {
        Manager::Npm => {
            let text = run(&path, &["ls", "-g", "--depth=0", "--json"], ms).await?;
            let data: Value = serde_json::from_str(&text).ok()?;
            let dir = directory(&path, &["root", "-g"], ms).await;
            (dir, json_packages(manager, &data))
        }
        Manager::Pipx => {
            let text = run(&path, &["list", "--json"], ms).await?;
            let data: Value = serde_json::from_str(&text).ok()?;
            let dir = directory(&path, &["environment", "--value", "PIPX_HOME"], ms)
                .await
                .or_else(|| std::env::var_os("PIPX_HOME").map(PathBuf::from))
                .or_else(|| std::env::home_dir().map(|p| p.join(".local/share/pipx")));
            (dir.map(|p| p.join("venvs")), json_packages(manager, &data))
        }
        Manager::Cargo => {
            let text = run(&path, &["install", "--list"], ms).await?;
            let root = std::env::var_os("CARGO_INSTALL_ROOT")
                .or_else(|| std::env::var_os("CARGO_HOME"))
                .map(PathBuf::from)
                .or_else(|| std::env::home_dir().map(|home| home.join(".cargo")));
            (root.map(|p| p.join("bin")), parse_cargo(&text))
        }
        Manager::Gem => {
            let text = run(&path, &["list"], ms).await?;
            let dir = directory(&path, &["env", "gemdir"], ms).await;
            (dir, parse_gems(&text))
        }
        Manager::Go => {
            let bin = run(&path, &["env", "GOBIN"], ms).await?;
            let dir = if bin.is_empty() {
                let paths = match std::env::var_os("GOPATH") {
                    Some(paths) => paths,
                    None => run(&path, &["env", "GOPATH"], ms).await?.into(),
                };
                std::env::split_paths(&paths)
                    .find(|p| !p.as_os_str().is_empty())?
                    .join("bin")
            } else {
                PathBuf::from(bin)
            };
            let packages = go_binaries(&path, &dir, ms).await;
            (Some(dir), packages)
        }
        Manager::Composer => {
            let text = run(&path, &["global", "show", "--format=json"], ms).await?;
            let data: Value = serde_json::from_str(&text).ok()?;
            let dir = directory(&path, &["global", "config", "vendor-dir", "--absolute"], ms).await;
            (dir, json_packages(manager, &data))
        }
    };
    Some(Inventory {
        manager,
        directory,
        packages,
    })
}

fn json_packages(manager: Manager, data: &Value) -> BTreeMap<String, String> {
    let mut packages = BTreeMap::new();
    match manager {
        Manager::Npm => {
            if let Some(deps) = data["dependencies"].as_object() {
                for (name, info) in deps {
                    if let Some(v) = info["version"].as_str() {
                        packages.insert(name.clone(), v.into());
                    }
                }
            }
        }
        Manager::Pipx => {
            if let Some(venvs) = data["venvs"].as_object() {
                for (name, info) in venvs {
                    let main = &info["metadata"]["main_package"];
                    if let Some(v) = main["package_version"].as_str() {
                        packages.insert(main["package"].as_str().unwrap_or(name).into(), v.into());
                    }
                }
            }
        }
        Manager::Composer => {
            if let Some(entries) = data["installed"].as_array() {
                for entry in entries {
                    if let (Some(name), Some(v)) =
                        (entry["name"].as_str(), entry["version"].as_str())
                    {
                        packages.insert(name.into(), v.into());
                    }
                }
            }
        }
        _ => unreachable!(),
    }
    packages
}

fn parse_cargo(text: &str) -> BTreeMap<String, String> {
    text.lines()
        .filter_map(|line| {
            let (name, rest) = line.strip_suffix(':')?.split_once(" v")?;
            Some((name.to_owned(), rest.split_whitespace().next()?.to_string()))
        })
        .collect()
}

fn parse_gems(text: &str) -> BTreeMap<String, String> {
    text.lines()
        .filter_map(|line| {
            let (name, versions) = line.split_once(" (")?;
            Some((
                name.to_owned(),
                versions.strip_suffix(')')?.replace("default: ", ""),
            ))
        })
        .collect()
}

async fn go_binaries(go: &Path, dir: &Path, ms: u64) -> BTreeMap<String, String> {
    let mut packages = BTreeMap::new();
    let Ok(entries) = std::fs::read_dir(dir) else {
        return packages;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if !path.is_file() {
            continue;
        }
        let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        packages.insert(name.to_string(), "unknown".into());
    }
    if packages.is_empty() {
        return packages;
    }
    let paths: Vec<_> = packages.keys().map(|name| dir.join(name)).collect();
    let mut args = vec!["version", "-m"];
    args.extend(paths.iter().filter_map(|p| p.to_str()));
    if let Some(text) = run(go, &args, ms).await {
        let mut current = None;
        for line in text.lines() {
            if !line.starts_with('\t') {
                current = line
                    .split_once(": ")
                    .and_then(|(file, _)| Path::new(file).file_name()?.to_str());
            } else if let Some(name) = current {
                let mut fields = line.split_whitespace();
                if fields.next() == Some("mod") {
                    if let (Some(version), Some(value)) = (fields.nth(1), packages.get_mut(name)) {
                        *value = version.to_string();
                    }
                }
            }
        }
    }
    packages
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_global_package_versions() {
        let composer = serde_json::json!({"installed":[{"name":"vendor/pkg", "version":"1.2.3"}]});
        assert_eq!(
            json_packages(Manager::Composer, &composer)["vendor/pkg"],
            "1.2.3"
        );
        let npm = serde_json::json!({"dependencies":{"@scope/tool":{"version":"2.1.0"}}});
        assert_eq!(json_packages(Manager::Npm, &npm)["@scope/tool"], "2.1.0");
        let pipx = serde_json::json!({"venvs":{"app":{"metadata":{"main_package":{"package_version":"2.0"}}}}});
        assert_eq!(json_packages(Manager::Pipx, &pipx)["app"], "2.0");
        assert_eq!(parse_cargo("rg v1.2.3:\n    rg\n")["rg"], "1.2.3");
        assert_eq!(parse_gems("foo (default: 1.2, 1.1)")["foo"], "1.2, 1.1");
    }
}
