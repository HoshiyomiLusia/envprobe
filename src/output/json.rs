use crate::model::{Finding, HostInfo, Report};
use crate::probe::global_pkgs::Inventory;

pub fn render(
    host: &HostInfo,
    findings: &[Finding],
    global_packages: Option<&[Inventory]>,
) -> serde_json::Result<String> {
    let report = Report {
        host: host.clone(),
        findings,
        global_packages,
    };
    let mut json = serde_json::to_string_pretty(&report)?;
    json.push('\n');
    Ok(json)
}
