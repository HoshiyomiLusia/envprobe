use crate::model::{Category, Finding, FindingKind, Status};
use std::collections::HashSet;
use std::path::PathBuf;
use std::time::Duration;
use tokio::{process::Command, time::timeout};

struct App {
    name: &'static str,
    category: Category,
    product: &'static str,
}

impl App {
    const fn browser(name: &'static str, product: &'static str) -> Self {
        Self {
            name,
            category: Category::Browser,
            product,
        }
    }

    const fn editor(name: &'static str, product: &'static str) -> Self {
        Self {
            name,
            category: Category::Editor,
            product,
        }
    }

    fn finding(&self, version: Option<String>, path: Option<PathBuf>) -> Finding {
        Finding {
            name: self.name.into(),
            category: self.category.clone(),
            kind: FindingKind::Binary,
            status: Status::Installed,
            version,
            path,
            source: Some("app".into()),
            detail: None,
        }
    }
}

const APPS: &[App] = &[
    App::browser("chrome", "Google Chrome"),
    App::browser("chromium", "Chromium"),
    App::browser("firefox", "Firefox"),
    App::browser("edge", "Microsoft Edge"),
    App::browser("safari", "Safari"),
    App::browser("brave", "Brave Browser"),
    App::editor("vscode", "Visual Studio Code"),
    App::editor("cursor", "Cursor"),
    App::editor("intellij-idea", "IntelliJ IDEA"),
    App::editor("pycharm", "PyCharm"),
    App::editor("goland", "GoLand"),
    App::editor("webstorm", "WebStorm"),
    App::editor("clion", "CLion"),
    App::editor("rustrover", "RustRover"),
    App::editor("xcode", "Xcode"),
    App::editor("android-studio", "Android Studio"),
    App::editor("sublime-text", "Sublime Text"),
    App::editor("zed", "Zed"),
];

fn command_name(name: &str) -> &str {
    match name {
        "vscode" => "code",
        "intellij-idea" => "idea",
        "sublime-text" => "subl",
        _ => name,
    }
}

pub async fn probe_all(
    names: &HashSet<&str>,
    categories: Option<&[Category]>,
    timeout_ms: u64,
    jobs: usize,
) -> Vec<Finding> {
    let apps: Vec<_> = APPS
        .iter()
        .filter(|app| {
            (names.is_empty() || names.contains(app.name) || names.contains(command_name(app.name)))
                && categories.is_none_or(|cats| cats.contains(&app.category))
        })
        .collect();
    if apps.is_empty() {
        return Vec::new();
    }
    #[cfg(any(target_os = "linux", target_os = "macos", windows))]
    {
        let mut findings = platform::scan(&apps, timeout_ms, jobs).await;
        for finding in &mut findings {
            let command = command_name(&finding.name);
            if !names.contains(finding.name.as_str()) && names.contains(command) {
                finding.name = command.to_owned();
            }
        }
        findings
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
    {
        let _ = (timeout_ms, jobs);
        Vec::new()
    }
}

pub fn merge(findings: &mut Vec<Finding>, apps: Vec<Finding>) {
    for app in apps {
        let existing = findings.iter_mut().find(|f| {
            f.category == app.category && (f.name == app.name || f.name == command_name(&app.name))
        });
        match existing {
            Some(f) if f.status == Status::Installed => {}
            Some(f) => *f = app,
            None => findings.push(app),
        }
    }
}

#[cfg(any(target_os = "linux", target_os = "macos", windows))]
async fn output(mut command: Command, timeout_ms: u64) -> Option<String> {
    command.kill_on_drop(true);
    command.stdin(std::process::Stdio::null());
    command.env("LC_ALL", "C").env("LANG", "C");
    let result = timeout(Duration::from_millis(timeout_ms), command.output())
        .await
        .ok()?
        .ok()?;
    result
        .status
        .success()
        .then(|| String::from_utf8_lossy(&result.stdout).into_owned())
}

// Identify the editor by its product.json, since the `code` command may belong to a fork.
#[cfg(any(target_os = "linux", test))]
fn linux_product(cli: &std::path::Path) -> Option<String> {
    let real = std::fs::canonicalize(cli).ok()?;
    for dir in real.ancestors() {
        let text = match std::fs::read_to_string(dir.join("resources/app/product.json")) {
            Ok(text) => text,
            Err(_) => continue,
        };
        let value: serde_json::Value = serde_json::from_str(&text).ok()?;
        return value
            .get("nameLong")
            .or_else(|| value.get("nameShort"))
            .and_then(|v| v.as_str())
            .map(str::to_owned);
    }
    None
}

#[cfg(any(target_os = "linux", windows, test))]
fn parse_version(text: &str) -> Option<String> {
    text.split_whitespace().find_map(|word| {
        let word = word.trim_start_matches('v');
        let end = word
            .find(|c: char| !c.is_ascii_digit() && c != '.')
            .unwrap_or(word.len());
        let number = word[..end].trim_end_matches('.');
        (number.contains('.') && number.split('.').all(|n| !n.is_empty()))
            .then(|| number.to_owned())
    })
}

#[cfg(target_os = "linux")]
mod platform {
    use super::*;
    use futures::{stream, StreamExt};
    use std::path::Path;

    pub(super) async fn scan(apps: &[&App], timeout_ms: u64, jobs: usize) -> Vec<Finding> {
        let mut findings = stream::iter(apps.iter().filter(|a| a.category == Category::Browser))
            .map(|app| browser(app, timeout_ms))
            .buffered(jobs)
            .filter_map(std::future::ready)
            .collect::<Vec<_>>()
            .await;

        // GUI editors have no app bundle on Linux, so detect them by their CLI.
        for app in apps
            .iter()
            .filter(|a| matches!(a.name, "vscode" | "cursor"))
        {
            if let Some(finding) = editor_cli(app, timeout_ms).await {
                findings.push(finding);
            }
        }

        let jetbrains: Vec<_> = apps
            .iter()
            .copied()
            .filter(|a| {
                matches!(
                    a.name,
                    "intellij-idea" | "pycharm" | "goland" | "webstorm" | "clion" | "rustrover"
                )
            })
            .collect();
        if !jetbrains.is_empty() {
            if let Some(home) = std::env::home_dir() {
                let share = home.join(".local/share");
                toolbox(&share.join("JetBrains"), &jetbrains, &mut findings);
                desktop_files(&share.join("applications"), &jetbrains, &mut findings);
            }
        }
        findings
    }

    async fn editor_cli(app: &App, timeout_ms: u64) -> Option<Finding> {
        let path = which::which(command_name(app.name)).ok()?;
        // Only claim this command for the product whose identity it carries.
        if linux_product(&path).is_some_and(|product| product != app.product) {
            return None;
        }
        let mut command = Command::new(&path);
        command.arg("--version");
        let version = output(command, timeout_ms)
            .await
            .and_then(|s| parse_version(&s));
        Some(app.finding(version, Some(path)))
    }

    async fn browser(app: &App, timeout_ms: u64) -> Option<Finding> {
        let candidates: &[&str] = match app.name {
            "chrome" => &["google-chrome", "google-chrome-stable"],
            "chromium" => &["chromium", "chromium-browser"],
            "firefox" => &["firefox"],
            "edge" => &["microsoft-edge", "microsoft-edge-stable"],
            "brave" => &["brave-browser", "brave-browser-stable"],
            _ => return None,
        };
        for name in candidates {
            let Ok(path) = which::which(name) else {
                continue;
            };
            let mut command = Command::new(&path);
            command.arg("--version");
            if let Some(version) = output(command, timeout_ms)
                .await
                .and_then(|s| parse_version(&s))
            {
                return Some(app.finding(Some(version), Some(path)));
            }
        }
        None
    }

    fn toolbox(root: &Path, apps: &[&App], findings: &mut Vec<Finding>) {
        let mut dirs = vec![root.to_owned()];
        while let Some(dir) = dirs.pop() {
            if let Ok(text) = std::fs::read_to_string(dir.join("product-info.json")) {
                let Ok(info) = serde_json::from_str::<serde_json::Value>(&text) else {
                    continue;
                };
                if let Some(name) = info["name"].as_str() {
                    let version = info["version"].as_str().map(str::to_owned);
                    record(apps, findings, name, version, dir);
                }
                continue;
            }
            let Ok(entries) = std::fs::read_dir(dir) else {
                continue;
            };
            for entry in entries.flatten() {
                if entry.file_type().is_ok_and(|t| t.is_dir()) {
                    dirs.push(entry.path());
                }
            }
        }
    }

    fn desktop_files(dir: &Path, apps: &[&App], findings: &mut Vec<Finding>) {
        let Ok(entries) = std::fs::read_dir(dir) else {
            return;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if !path.extension().is_some_and(|ext| ext == "desktop") {
                continue;
            }
            let Ok(text) = std::fs::read_to_string(&path) else {
                continue;
            };
            let Some(name) = text.lines().find_map(|l| l.strip_prefix("Name=")) else {
                continue;
            };
            let Some(exec) = text.lines().find_map(|l| l.strip_prefix("Exec=")) else {
                continue;
            };
            let bin = match exec.strip_prefix('"') {
                Some(quoted) => quoted.split('"').next(),
                None => exec.split_whitespace().next(),
            };
            if let Some(path) = bin.and_then(|bin| which::which(bin).ok()) {
                record(apps, findings, name, parse_version(name), path);
            }
        }
    }

    fn record(
        apps: &[&App],
        findings: &mut Vec<Finding>,
        name: &str,
        version: Option<String>,
        path: PathBuf,
    ) {
        let name = name.strip_prefix("JetBrains ").unwrap_or(name);
        if let Some(app) = apps
            .iter()
            .find(|a| name.starts_with(a.product) && !findings.iter().any(|f| f.name == a.name))
        {
            findings.push(app.finding(version, Some(path)));
        }
    }
}

#[cfg(any(target_os = "macos", test))]
fn plist_version(text: &str) -> Option<String> {
    let (_, after_key) = text.split_once("<key>CFBundleShortVersionString</key>")?;
    let value = after_key
        .trim_start()
        .strip_prefix("<string>")?
        .split_once("</string>")?
        .0
        .trim();
    (!value.is_empty()).then(|| value.to_owned())
}

#[cfg(target_os = "macos")]
mod platform {
    use super::*;
    use futures::{stream, StreamExt};
    use std::path::Path;

    pub(super) async fn scan(apps: &[&App], timeout_ms: u64, jobs: usize) -> Vec<Finding> {
        let mut dirs = vec![PathBuf::from("/Applications")];
        if let Some(home) = std::env::home_dir() {
            dirs.push(home.join("Applications"));
        }
        stream::iter(apps)
            .map(|app| bundle(app, &dirs, timeout_ms))
            .buffered(jobs)
            .filter_map(std::future::ready)
            .collect()
            .await
    }

    async fn bundle(app: &App, dirs: &[PathBuf], timeout_ms: u64) -> Option<Finding> {
        let mut names = vec![app.product];
        match app.name {
            "vscode" => names.push("Code"),
            "intellij-idea" => {
                names.extend(["IntelliJ IDEA CE", "IntelliJ IDEA Community Edition"])
            }
            "pycharm" => names.push("PyCharm CE"),
            _ => {}
        }
        for dir in dirs {
            for name in &names {
                let path = dir.join(format!("{name}.app"));
                if path.join("Contents/Info.plist").is_file() {
                    let version = bundle_version(&path, timeout_ms).await;
                    return Some(app.finding(version, Some(path)));
                }
            }
        }
        None
    }

    async fn bundle_version(bundle: &Path, timeout_ms: u64) -> Option<String> {
        let info = bundle.join("Contents/Info");
        let mut defaults = std::process::Command::new("defaults");
        defaults
            .arg("read")
            .arg(&info)
            .arg("CFBundleShortVersionString");
        if let Some(text) = output(defaults.into(), timeout_ms).await {
            let version = text.trim();
            if !version.is_empty() {
                return Some(version.to_owned());
            }
        }
        let text = std::fs::read_to_string(info.with_extension("plist")).ok()?;
        plist_version(&text)
    }
}

#[cfg(any(windows, test))]
fn uninstall_entries(text: &str) -> Vec<(String, String, Option<String>)> {
    text.split("HKEY_")
        .skip(1)
        .filter_map(|entry| {
            let mut name = None;
            let mut version = None;
            let mut location = None;
            for line in entry.lines() {
                let Some((field, data)) = line.split_once("REG_SZ") else {
                    continue;
                };
                match field.trim() {
                    "DisplayName" => name = Some(data.trim().to_owned()),
                    "DisplayVersion" => {
                        let value = data.trim();
                        version = if !value.is_empty() && value.bytes().all(|c| c.is_ascii_digit())
                        {
                            Some(value.to_owned())
                        } else {
                            parse_version(value)
                        };
                    }
                    "InstallLocation" => {
                        let value = data.trim();
                        if !value.is_empty() {
                            location = Some(value.to_owned());
                        }
                    }
                    _ => {}
                }
            }
            name.zip(version).map(|(n, v)| (n, v, location))
        })
        .collect()
}

// Electron editors self-update without updating the registry version, so read package.json.
#[cfg(any(windows, test))]
fn package_json_version(install_dir: &str) -> Option<String> {
    let path = std::path::Path::new(install_dir)
        .join("resources")
        .join("app")
        .join("package.json");
    let text = std::fs::read_to_string(path).ok()?;
    let value: serde_json::Value = serde_json::from_str(&text).ok()?;
    value.get("version")?.as_str().map(str::to_owned)
}

#[cfg(any(windows, test))]
fn app_paths(text: &str) -> impl Iterator<Item = (&str, &str)> {
    text.split("HKEY_").skip(1).filter_map(|entry| {
        let mut lines = entry.lines();
        let exe = lines.next()?.rsplit('\\').next()?;
        let name = match exe.to_ascii_lowercase().as_str() {
            "chrome.exe" => "chrome",
            "firefox.exe" => "firefox",
            "msedge.exe" => "edge",
            "brave.exe" => "brave",
            "code.exe" => "vscode",
            "cursor.exe" => "cursor",
            "idea64.exe" => "intellij-idea",
            "pycharm64.exe" => "pycharm",
            "goland64.exe" => "goland",
            "webstorm64.exe" => "webstorm",
            "clion64.exe" => "clion",
            "rustrover64.exe" => "rustrover",
            "studio64.exe" => "android-studio",
            "sublime_text.exe" => "sublime-text",
            "zed.exe" => "zed",
            _ => return None,
        };
        let path = lines.find_map(|line| {
            let (field, data) = line.split_once("REG_SZ")?;
            (field.trim() != "Path").then(|| data.trim().trim_matches('"'))
        })?;
        Some((name, path))
    })
}

#[cfg(windows)]
mod platform {
    use super::*;

    pub(super) async fn scan(apps: &[&App], timeout_ms: u64, jobs: usize) -> Vec<Finding> {
        use futures::{stream, StreamExt};
        let roots = [
            r"HKCU\Software",
            r"HKLM\Software",
            r"HKLM\Software\WOW6432Node",
        ];
        let queries = roots.into_iter().map(|root| async move {
            let key = format!(r"{root}\Microsoft\Windows\CurrentVersion");
            let mut uninstall = Command::new("reg.exe");
            uninstall.args(["query", &format!(r"{key}\Uninstall"), "/s"]);
            let mut paths = Command::new("reg.exe");
            paths.args(["query", &format!(r"{key}\App Paths"), "/s"]);
            (
                output(uninstall, timeout_ms).await,
                output(paths, timeout_ms).await,
            )
        });
        let results = stream::iter(queries)
            .buffered(jobs)
            .collect::<Vec<_>>()
            .await;
        let mut products = Vec::new();
        let mut paths = Vec::new();
        for (uninstall, registered) in &results {
            if let Some(text) = uninstall {
                products.extend(uninstall_entries(text));
            }
            if let Some(text) = registered {
                paths.extend(app_paths(text));
            }
        }
        apps.iter()
            .filter_map(|app| {
                let product = products
                    .iter()
                    .find(|(name, _, _)| matches_product(app, name));
                let version = product.map(|(_, version, location)| {
                    location
                        .as_deref()
                        .and_then(package_json_version)
                        .unwrap_or_else(|| version.clone())
                });
                let path = paths
                    .iter()
                    .filter(|(name, _)| *name == app.name)
                    .map(|(_, path)| PathBuf::from(path))
                    .find(|path| path.is_file())
                    .or_else(|| {
                        let location = product.and_then(|(_, _, loc)| loc.as_deref())?;
                        let candidate = PathBuf::from(location).join(windows_exe(app.name)?);
                        candidate.is_file().then_some(candidate)
                    });
                (version.is_some() || path.is_some()).then(|| app.finding(version, path))
            })
            .collect()
    }
}

// Executable path under InstallLocation, a path fallback for editors with no App Paths entry.
#[cfg(any(windows, test))]
fn windows_exe(name: &str) -> Option<&'static str> {
    Some(match name {
        "vscode" => "Code.exe",
        "cursor" => "Cursor.exe",
        "intellij-idea" => r"bin\idea64.exe",
        "pycharm" => r"bin\pycharm64.exe",
        "goland" => r"bin\goland64.exe",
        "webstorm" => r"bin\webstorm64.exe",
        "clion" => r"bin\clion64.exe",
        "rustrover" => r"bin\rustrover64.exe",
        "android-studio" => r"bin\studio64.exe",
        _ => return None,
    })
}

#[cfg(any(windows, test))]
fn matches_product(app: &App, name: &str) -> bool {
    let name = name.strip_prefix("Mozilla ").unwrap_or(name);
    let product = match app.name {
        "brave" if name == "Brave" => "Brave",
        "vscode" if name.starts_with("Microsoft ") => "Microsoft Visual Studio Code",
        _ => app.product,
    };
    name == product
        || name.strip_prefix(product).is_some_and(|suffix| {
            suffix.starts_with(" (")
                || suffix.starts_with(" Community")
                || suffix.starts_with(" Ultimate")
                || suffix.starts_with(" Professional")
                || suffix
                    .trim_start()
                    .starts_with(|c: char| c.is_ascii_digit())
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn browser_versions() {
        for (line, expected) in [
            ("Google Chrome 120.0.6099.129", "120.0.6099.129"),
            ("Mozilla Firefox 121.0", "121.0"),
            (
                "Chromium 119.0.6045.159 built on Debian 12",
                "119.0.6045.159",
            ),
            ("Microsoft Edge 121.0.2277.83", "121.0.2277.83"),
            ("Brave Browser 123.1.64.109", "123.1.64.109"),
        ] {
            assert_eq!(parse_version(line).as_deref(), Some(expected));
        }
        assert_eq!(parse_version("no version available"), None);
    }

    #[test]
    fn mac_short_version() {
        let plist = "<key>CFBundleVersion</key><string>230</string>\n<key>CFBundleShortVersionString</key>\n  <string>17.2</string>";
        assert_eq!(plist_version(plist).as_deref(), Some("17.2"));
        assert_eq!(
            plist_version("<key>CFBundleVersion</key><string>1</string>"),
            None
        );
    }

    #[test]
    fn windows_app_paths() {
        let text = r#"HKEY_LOCAL_MACHINE\Software\App Paths\Code.exe
    (Default)    REG_SZ    "C:\Program Files\Microsoft VS Code\Code.exe"
    Path    REG_SZ    C:\Program Files\Microsoft VS Code
"#;
        assert_eq!(
            app_paths(text).collect::<Vec<_>>(),
            vec![("vscode", r"C:\Program Files\Microsoft VS Code\Code.exe")]
        );
    }

    #[test]
    fn windows_display_names() {
        let matches = |id: &str, name: &str| {
            let app = APPS.iter().find(|a| a.name == id).unwrap();
            matches_product(app, name)
        };
        assert!(matches("firefox", "Mozilla Firefox (x64 en-US)"));
        assert!(matches("vscode", "Microsoft Visual Studio Code (User)"));
        assert!(matches(
            "intellij-idea",
            "IntelliJ IDEA Community Edition 2025.1"
        ));
        assert!(!matches("edge", "Microsoft Edge WebView2 Runtime"));
    }

    #[test]
    fn windows_registry_versions_stay_with_their_product() {
        let text = r"HKEY_LOCAL_MACHINE\Uninstall\Chrome
    DisplayName    REG_SZ    Google Chrome
    DisplayVersion    REG_SZ    120.0.6099.129

HKEY_LOCAL_MACHINE\Uninstall\Unrelated
    DisplayName    REG_SZ    Unrelated

HKEY_LOCAL_MACHINE\Uninstall\PyCharm
    DisplayVersion    REG_SZ    2025.1
    DisplayName    REG_SZ    PyCharm";
        assert_eq!(
            uninstall_entries(text),
            vec![
                ("Google Chrome".into(), "120.0.6099.129".into(), None),
                ("PyCharm".into(), "2025.1".into(), None),
            ]
        );
    }

    #[test]
    fn package_json_overrides_stale_registry_version() {
        let dir = std::env::temp_dir().join(format!("envprobe-pkg-{}", std::process::id()));
        let app = dir.join("resources").join("app");
        std::fs::create_dir_all(&app).unwrap();
        std::fs::write(
            app.join("package.json"),
            r#"{"name":"cursor","version":"3.27.12"}"#,
        )
        .unwrap();
        assert_eq!(
            package_json_version(dir.to_str().unwrap()).as_deref(),
            Some("3.27.12")
        );
        assert_eq!(package_json_version("/no/such/install/dir"), None);
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn linux_product_identifies_editor_from_product_json() {
        let dir = std::env::temp_dir().join(format!("envprobe-prod-{}", std::process::id()));
        let bin = dir.join("bin");
        let app = dir.join("resources").join("app");
        std::fs::create_dir_all(&bin).unwrap();
        std::fs::create_dir_all(&app).unwrap();
        std::fs::write(
            app.join("product.json"),
            r#"{"nameShort":"Cursor","nameLong":"Cursor"}"#,
        )
        .unwrap();
        let cli = bin.join("code");
        std::fs::write(&cli, b"#!/bin/sh\n").unwrap();
        assert_eq!(linux_product(&cli).as_deref(), Some("Cursor"));
        assert_eq!(linux_product(std::path::Path::new("/no/such/code")), None);
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn windows_exe_names() {
        assert_eq!(windows_exe("cursor"), Some("Cursor.exe"));
        assert_eq!(windows_exe("vscode"), Some("Code.exe"));
        assert_eq!(windows_exe("pycharm"), Some(r"bin\pycharm64.exe"));
        assert_eq!(windows_exe("goland"), Some(r"bin\goland64.exe"));
        assert_eq!(windows_exe("chrome"), None);
    }

    #[test]
    fn app_replaces_missing_cli_but_keeps_installed_cli() {
        let app = App::editor("vscode", "Visual Studio Code");
        let mut cli = app.finding(None, None);
        cli.name = "code".into();
        cli.source = Some("system".into());
        let mut findings = vec![cli];
        merge(&mut findings, vec![app.finding(None, None)]);
        assert_eq!(findings.len(), 1);
        assert_eq!(findings[0].source.as_deref(), Some("system"));
        findings[0].status = Status::NotFound;
        merge(&mut findings, vec![app.finding(None, None)]);
        assert_eq!(findings.len(), 1);
        assert_eq!(findings[0].source.as_deref(), Some("app"));
    }
}
