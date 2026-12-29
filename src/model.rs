use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::PathBuf;

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Stream {
    Stdout,
    Stderr,
    Both,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Hash)]
#[serde(rename_all = "kebab-case")]
pub enum Category {
    Vcs,
    Language,
    #[serde(alias = "ide")]
    Editor,
    Browser,
    Container,
    WebServer,
    Database,
    BuildTool,
    PackageManager,
    #[serde(rename = "devops")]
    DevOps,
    VersionManager,
    Service,
    Utility,
    Other,
}

impl Category {
    pub fn parse(s: &str) -> Option<Self> {
        match s.to_lowercase().as_str() {
            "vcs" => Some(Self::Vcs),
            "language" | "lang" => Some(Self::Language),
            "editor" | "ide" => Some(Self::Editor),
            "browser" => Some(Self::Browser),
            "container" => Some(Self::Container),
            "web-server" | "web" => Some(Self::WebServer),
            "database" | "db" => Some(Self::Database),
            "build-tool" | "build" => Some(Self::BuildTool),
            "package-manager" | "pkg" => Some(Self::PackageManager),
            "devops" => Some(Self::DevOps),
            "version-manager" | "vm" => Some(Self::VersionManager),
            "service" => Some(Self::Service),
            "utility" | "util" => Some(Self::Utility),
            "other" => Some(Self::Other),
            _ => None,
        }
    }

    pub fn accepted_values() -> &'static [&'static str] {
        &[
            "vcs",
            "language",
            "lang",
            "editor",
            "ide",
            "browser",
            "container",
            "web-server",
            "web",
            "database",
            "db",
            "build-tool",
            "build",
            "package-manager",
            "pkg",
            "devops",
            "version-manager",
            "vm",
            "service",
            "utility",
            "util",
            "other",
        ]
    }

    pub fn label(&self) -> &'static str {
        match self {
            Self::Vcs => "VCS",
            Self::Language => "Language",
            Self::Editor => "Editor",
            Self::Browser => "Browser",
            Self::Container => "Container",
            Self::WebServer => "Web Server",
            Self::Database => "Database",
            Self::BuildTool => "Build Tool",
            Self::PackageManager => "Package Manager",
            Self::DevOps => "DevOps",
            Self::VersionManager => "Version Manager",
            Self::Service => "Service",
            Self::Utility => "Utility",
            Self::Other => "Other",
        }
    }

    pub fn display_order(&self) -> u8 {
        match self {
            Self::Vcs => 0,
            Self::Language => 1,
            Self::Editor => 2,
            Self::VersionManager => 3,
            Self::PackageManager => 4,
            Self::BuildTool => 5,
            Self::Container => 6,
            Self::WebServer => 7,
            Self::Database => 8,
            Self::DevOps => 9,
            Self::Utility => 10,
            Self::Browser => 11,
            Self::Service => 12,
            Self::Other => 13,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CatalogEntry {
    pub name: String,
    pub command: String,
    /// Extra commands tried in order when `command` is missing or yields no version.
    #[serde(default)]
    pub alt_commands: Vec<String>,
    #[serde(default = "default_args")]
    pub args: Vec<String>,
    #[serde(default = "default_stream")]
    pub stream: Stream,
    pub version_regex: String,
    #[serde(default)]
    pub not_found_regex: Option<String>,
    /// If the command resolves through symlinks to one of these names, treat it as not installed.
    #[serde(default)]
    pub skip_if_realpath: Vec<String>,
    /// Extra environment variables to set for the probe process.
    #[serde(default)]
    pub env: BTreeMap<String, String>,
    pub category: Category,
}

fn default_args() -> Vec<String> {
    vec!["--version".to_string()]
}

fn default_stream() -> Stream {
    Stream::Stdout
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ServiceEntry {
    pub name: String,
    pub category: Category,
    /// Substring match against labels in `launchctl list` output (macOS).
    #[serde(default)]
    pub macos_match: Option<String>,
    /// Candidate systemd unit names tried in order (Linux).
    #[serde(default)]
    pub linux_units: Vec<String>,
    #[serde(default)]
    pub windows_services: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct Finding {
    pub name: String,
    pub category: Category,
    pub kind: FindingKind,
    pub status: Status,
    pub version: Option<String>,
    pub path: Option<PathBuf>,
    pub source: Option<String>,
    pub detail: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum FindingKind {
    Binary,
    #[cfg_attr(
        not(any(target_os = "macos", target_os = "linux", windows)),
        allow(dead_code)
    )]
    Service {
        running: bool,
    },
    VersionManager,
    ManagedRuntime {
        manager: String,
    },
}

impl FindingKind {
    pub fn sort_order(&self) -> u8 {
        match self {
            Self::Binary => 0,
            Self::Service { .. } => 1,
            Self::VersionManager => 0,
            Self::ManagedRuntime { .. } => 2,
        }
    }
}

#[derive(Debug, Clone, Copy, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    Installed,
    NotFound,
    Timeout,
    ProbeError,
}

#[derive(Debug, Clone, Serialize)]
pub struct HostInfo {
    pub os: String,
    pub arch: String,
    pub hostname: String,
    pub os_version: Option<String>,
    pub kernel: Option<String>,
    pub cpu_model: Option<String>,
    pub cpu_cores: Option<usize>,
    pub memory_bytes: Option<u64>,
    pub shell: Option<String>,
    pub virtualization: Option<String>,
}

#[derive(Debug, Serialize)]
pub struct Report<'a> {
    pub host: HostInfo,
    pub findings: &'a [Finding],
    #[serde(skip_serializing_if = "Option::is_none")]
    pub global_packages: Option<&'a [crate::probe::global_pkgs::Inventory]>,
}
