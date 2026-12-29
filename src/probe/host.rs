use crate::model::HostInfo;
use std::{env, fs, path::Path, process::Command};
use sysinfo::{CpuRefreshKind, MemoryRefreshKind, System};

impl HostInfo {
    pub fn detect() -> Self {
        let mut system = System::new();
        system.refresh_cpu_list(CpuRefreshKind::nothing());
        system.refresh_memory_specifics(MemoryRefreshKind::nothing().with_ram());
        let cpus = system.cpus();
        let memory = system.total_memory();

        Self {
            os: env::consts::OS.to_string(),
            arch: env::consts::ARCH.to_string(),
            hostname: System::host_name().unwrap_or_else(|| "unknown".to_string()),
            os_version: System::os_version(),
            kernel: System::kernel_version(),
            cpu_model: cpus
                .first()
                .map(|cpu| cpu.brand().trim().to_string())
                .filter(|s| !s.is_empty()),
            cpu_cores: (!cpus.is_empty()).then_some(cpus.len()),
            memory_bytes: (memory > 0).then_some(memory),
            shell: shell(),
            virtualization: virtualization(),
        }
    }
}

#[cfg(not(windows))]
fn shell() -> Option<String> {
    let path = env::var_os("SHELL")?;
    Path::new(&path).file_name()?.to_str().map(str::to_owned)
}

// Windows has no shell env var (ComSpec is always cmd.exe), so read the launching process name.
#[cfg(windows)]
fn shell() -> Option<String> {
    use sysinfo::{Pid, ProcessesToUpdate, System};
    let me = Pid::from_u32(std::process::id());
    let mut sys = System::new();
    sys.refresh_processes(ProcessesToUpdate::Some(&[me]), true);
    let parent = sys.process(me)?.parent()?;
    sys.refresh_processes(ProcessesToUpdate::Some(&[parent]), true);
    sys.process(parent)?.name().to_str().map(str::to_owned)
}

fn virtualization() -> Option<String> {
    if Path::new("/.dockerenv").exists() {
        return Some("docker".into());
    }
    if let Ok(cgroup) = fs::read_to_string("/proc/1/cgroup") {
        for name in ["docker", "containerd", "lxc"] {
            if cgroup.contains(name) {
                return Some(name.into());
            }
        }
    }
    for file in ["/proc/version", "/proc/sys/kernel/osrelease"] {
        if fs::read_to_string(file).is_ok_and(|s| s.to_ascii_lowercase().contains("microsoft")) {
            return Some("wsl".into());
        }
    }
    let output = Command::new("systemd-detect-virt")
        .stdin(std::process::Stdio::null())
        .output()
        .ok()?;
    let name = std::str::from_utf8(&output.stdout).ok()?.trim();
    (output.status.success() && !name.is_empty() && name != "none").then(|| name.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_host() {
        let host = HostInfo::detect();
        assert!(!host.os.is_empty());
    }
}
