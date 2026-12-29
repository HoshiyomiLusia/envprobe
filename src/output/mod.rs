pub mod json;
pub mod markdown;
pub mod table;

use crate::model::{Finding, FindingKind, Status};
use std::collections::BTreeMap;

fn groups(findings: &[Finding], verbose: bool) -> BTreeMap<(u8, &'static str), Vec<&Finding>> {
    let mut groups = BTreeMap::new();
    for f in findings {
        if verbose || f.status != Status::NotFound {
            groups
                .entry((f.category.display_order(), f.category.label()))
                .or_insert_with(Vec::new)
                .push(f);
        }
    }
    for items in groups.values_mut() {
        items.sort_by(|a, b| {
            a.name
                .cmp(&b.name)
                .then_with(|| a.kind.sort_order().cmp(&b.kind.sort_order()))
                .then_with(|| b.version.cmp(&a.version))
        });
    }
    groups
}

fn version(f: &Finding) -> &str {
    match f.status {
        Status::NotFound => "not found",
        Status::Timeout => "timeout",
        Status::ProbeError => "error",
        Status::Installed => match f.kind {
            FindingKind::Service { running: true } => "running",
            FindingKind::Service { running: false } => "stopped",
            _ => f.version.as_deref().unwrap_or("installed"),
        },
    }
}

fn source(f: &Finding) -> &str {
    match &f.kind {
        FindingKind::Service { .. } => f.detail.as_deref().unwrap_or("service"),
        FindingKind::ManagedRuntime { manager } => manager,
        _ => f.source.as_deref().unwrap_or_default(),
    }
}

fn memory(bytes: u64) -> String {
    format!("{:.1} GiB", bytes as f64 / 1_073_741_824.0)
}
