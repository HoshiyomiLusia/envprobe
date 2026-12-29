use super::{groups, memory, source, version};
use crate::model::{Finding, HostInfo};
use crate::probe::global_pkgs::Inventory;
use std::fmt::Write;

pub fn render(
    host: &HostInfo,
    findings: &[Finding],
    verbose: bool,
    inventories: &[Inventory],
) -> String {
    let mut out = String::from("## System\n\n");
    let mut field = |label: &str, value: &str| {
        writeln!(out, "- **{label}**: {}", escape(value)).unwrap();
    };
    field("OS", &host.os);
    field("Architecture", &host.arch);
    field("Hostname", &host.hostname);
    if let Some(v) = &host.os_version {
        field("OS version", v);
    }
    if let Some(v) = &host.kernel {
        field("Kernel", v);
    }
    if let Some(v) = &host.cpu_model {
        field("CPU", v);
    }
    if let Some(n) = host.cpu_cores {
        field("Logical cores", &n.to_string());
    }
    if let Some(bytes) = host.memory_bytes {
        field("Memory", &memory(bytes));
    }
    if let Some(v) = &host.shell {
        field("Shell", v);
    }
    if let Some(v) = &host.virtualization {
        field("Virtualization", v);
    }

    for ((_, label), items) in groups(findings, verbose) {
        writeln!(out, "\n## {label}\n").unwrap();
        out.push_str("| Name | Version | Source |\n| --- | --- | --- |\n");
        for f in items {
            writeln!(
                out,
                "| {} | {} | {} |",
                escape(&f.name),
                escape(version(f)),
                escape(source(f))
            )
            .unwrap();
        }
    }
    for inventory in inventories {
        writeln!(out, "\n## Global packages ({})\n", inventory.manager.name()).unwrap();
        if let Some(dir) = &inventory.directory {
            writeln!(out, "Directory: {}\n", escape(&dir.display().to_string())).unwrap();
        }
        out.push_str("| Package | Version |\n| --- | --- |\n");
        for (name, version) in &inventory.packages {
            writeln!(out, "| {} | {} |", escape(name), escape(version)).unwrap();
        }
    }
    out
}

fn escape(text: &str) -> String {
    text.replace('\\', "\\\\")
        .replace('|', "\\|")
        .replace(['\r', '\n'], " ")
        .replace('<', "&lt;")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Category, FindingKind, Status};

    #[test]
    fn renders_system_and_visible_tools() {
        let host = HostInfo::detect();
        let tool = Finding {
            name: "my|editor".into(),
            category: Category::Editor,
            kind: FindingKind::Binary,
            status: Status::Installed,
            version: Some("1.2".into()),
            path: Some("/usr/bin/editor".into()),
            source: Some("system".into()),
            detail: None,
        };
        let missing = Finding {
            name: "missing".into(),
            category: Category::Browser,
            status: Status::NotFound,
            version: None,
            path: None,
            source: None,
            ..tool.clone()
        };
        let findings = [tool, missing];
        let md = render(&host, &findings, false, &[]);
        assert!(md.starts_with("## System\n"));
        assert!(md.contains("## Editor\n\n| Name | Version | Source |"));
        assert!(md.contains("| my\\|editor | 1.2 | system |"));
        assert!(!md.contains("## Browser"));
        assert!(render(&host, &findings, true, &[]).contains("| missing | not found |"));
    }

    #[test]
    fn timeout_renders_distinctly_from_error() {
        let host = HostInfo::detect();
        let timed_out = Finding {
            name: "slowtool".into(),
            category: Category::Utility,
            kind: FindingKind::Binary,
            status: Status::Timeout,
            version: None,
            path: Some("/usr/bin/slowtool".into()),
            source: Some("system".into()),
            detail: Some("timed out after 5000ms".into()),
        };
        let md = render(&host, &[timed_out], false, &[]);
        assert!(md.contains("| slowtool | timeout | system |"));
        assert!(!md.contains("error"));
    }
}
