use super::{groups, memory, source, version};
use crate::model::{Finding, FindingKind, HostInfo, Status};
use crate::probe::global_pkgs::Inventory;
use comfy_table::{presets::UTF8_FULL, Cell, Color, ContentArrangement, Table};
use std::fmt::Write;

pub fn render(
    host: &HostInfo,
    findings: &[Finding],
    verbose: bool,
    color: bool,
    inventories: &[Inventory],
) -> String {
    let mut out = header(host);
    let categories = groups(findings, verbose);
    if categories.is_empty() {
        out.push_str("No tools detected.\n");
    }

    for ((_, label), items) in categories {
        let mut table = Table::new();
        let mut columns = vec![label, "Version", "Source"];
        if verbose {
            columns.push("Path");
        }
        table
            .load_preset(UTF8_FULL)
            .set_content_arrangement(ContentArrangement::Dynamic)
            .set_header(columns);

        for f in items {
            let mut row = vec![
                Cell::new(&f.name),
                version_cell(f, color),
                Cell::new(source(f)),
            ];
            if verbose {
                row.push(Cell::new(
                    f.path
                        .as_ref()
                        .map(|p| p.display().to_string())
                        .unwrap_or_default(),
                ));
            }
            table.add_row(row);
        }
        writeln!(out, "{table}\n").unwrap();
    }
    for inventory in inventories {
        let mut table = Table::new();
        let dir = inventory
            .directory
            .as_deref()
            .map(|p| p.display().to_string())
            .unwrap_or_else(|| "unknown".into());
        writeln!(
            out,
            "Global packages ({}) — {dir}",
            inventory.manager.name()
        )
        .unwrap();
        table
            .load_preset(UTF8_FULL)
            .set_content_arrangement(ContentArrangement::Dynamic)
            .set_header(["Package", "Version"]);
        for (name, version) in &inventory.packages {
            table.add_row([name, version]);
        }
        writeln!(out, "{table}\n").unwrap();
    }
    out
}

fn header(host: &HostInfo) -> String {
    let mut out = format!("envprobe — {}", host.os);
    if let Some(version) = &host.os_version {
        write!(out, " {version}").unwrap();
    }
    write!(out, " {} on {}", host.arch, host.hostname).unwrap();
    if let Some(kernel) = &host.kernel {
        write!(out, " · kernel {kernel}").unwrap();
    }

    out = out.replace(['\r', '\n'], " ");

    let mut hardware = Vec::new();
    if let Some(cpu) = &host.cpu_model {
        hardware.push(cpu.clone());
    }
    if let Some(cores) = host.cpu_cores {
        hardware.push(format!("{cores} cores"));
    }
    if let Some(bytes) = host.memory_bytes {
        hardware.push(format!("{} RAM", memory(bytes)));
    }
    let mut environment = Vec::new();
    if let Some(shell) = &host.shell {
        environment.push(format!("shell {shell}"));
    }
    if let Some(virt) = &host.virtualization {
        environment.push(virt.clone());
    }
    for line in [hardware, environment] {
        if !line.is_empty() {
            out.push('\n');
            out.push_str(&line.join(" · ").replace(['\r', '\n'], " "));
        }
    }
    out.push_str("\n\n");
    out
}

fn version_cell(f: &Finding, color: bool) -> Cell {
    let cell = Cell::new(version(f));
    if !color {
        return cell;
    }
    cell.fg(match (&f.kind, f.status) {
        (_, Status::ProbeError) => Color::Yellow,
        (_, Status::Timeout) => Color::Cyan,
        (_, Status::NotFound) | (FindingKind::Service { running: false }, _) => Color::DarkGrey,
        _ => Color::Green,
    })
}
