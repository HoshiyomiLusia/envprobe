use super::{groups, memory, source, version};
use crate::model::{Finding, FindingKind, HostInfo, Status};
use crate::probe::global_pkgs::Inventory;
use comfy_table::{
    presets::{ASCII_FULL, UTF8_FULL},
    Cell, Color, ContentArrangement, Table, TableComponent,
};
use std::fmt::Write;

pub fn render(
    host: &HostInfo,
    findings: &[Finding],
    verbose: bool,
    color: bool,
    ascii: bool,
    inventories: &[Inventory],
) -> String {
    let preset = if ascii { ASCII_FULL } else { UTF8_FULL };
    let dash = if ascii { "-" } else { "—" };
    let mut out = header(host, ascii);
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
            .load_preset(preset)
            .set_content_arrangement(ContentArrangement::Dynamic)
            .set_header(columns);
        // ASCII_FULL draws the header separator as one solid line; give it the same
        // column crossings as the top and bottom borders so all three lines match.
        if ascii {
            table.set_style(TableComponent::MiddleHeaderIntersections, '+');
        }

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
            "Global packages ({}) {dash} {dir}",
            inventory.manager.name()
        )
        .unwrap();
        table
            .load_preset(preset)
            .set_content_arrangement(ContentArrangement::Dynamic)
            .set_header(["Package", "Version"]);
        if ascii {
            table.set_style(TableComponent::MiddleHeaderIntersections, '+');
        }
        for (name, version) in &inventory.packages {
            table.add_row([name, version]);
        }
        writeln!(out, "{table}\n").unwrap();
    }
    out
}

fn header(host: &HostInfo, ascii: bool) -> String {
    let (dash, dot) = if ascii { ("-", "|") } else { ("—", "·") };
    let mut out = format!("envprobe {dash} {}", host.os);
    if let Some(version) = &host.os_version {
        write!(out, " {version}").unwrap();
    }
    write!(out, " {} on {}", host.arch, host.hostname).unwrap();
    if let Some(kernel) = &host.kernel {
        write!(out, " {dot} kernel {kernel}").unwrap();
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
    let join = format!(" {dot} ");
    for line in [hardware, environment] {
        if !line.is_empty() {
            out.push('\n');
            out.push_str(&line.join(&join).replace(['\r', '\n'], " "));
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
