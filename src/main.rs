use anyhow::{Context, Result};
use clap::{Parser, Subcommand};
use futures::{stream, StreamExt};
use std::collections::HashSet;
use std::io::IsTerminal;
use std::path::PathBuf;
use std::process::ExitCode;

mod catalog;
mod check;
mod model;
mod output;
mod probe;
mod self_update;

#[derive(Parser, Debug)]
#[command(
    version,
    args_conflicts_with_subcommands = true,
    about = "Inventory developer tools, services, and language runtimes with versions"
)]
struct Cli {
    #[command(subcommand)]
    command: Option<Command>,

    /// Check installed tools against a TOML manifest
    #[arg(long, value_name = "PATH", conflicts_with_all = ["freeze", "markdown", "global_packages"])]
    check: Option<PathBuf>,

    /// Export installed tools as a TOML manifest
    #[arg(long, conflicts_with_all = ["json", "markdown", "global_packages"])]
    freeze: bool,

    /// Include global packages, optionally limited to a comma-separated list
    #[arg(long, num_args = 0..=1, value_delimiter = ',', value_enum, value_name = "MANAGERS")]
    global_packages: Option<Vec<probe::global_pkgs::Manager>>,

    /// Output as JSON (suitable for piping into other tools)
    #[arg(long)]
    json: bool,

    /// Output as Markdown for a GitHub issue
    #[arg(long, conflicts_with = "json")]
    markdown: bool,

    /// Write the report to a file instead of stdout
    #[arg(long, value_name = "PATH")]
    output: Option<PathBuf>,

    /// Disable table colors
    #[arg(long)]
    no_color: bool,

    /// Filter to specific categories, e.g. --category lang,db
    #[arg(long, value_delimiter = ',', value_parser = parse_category)]
    category: Vec<model::Category>,

    /// Probe only specific tool names, e.g. --only git,python
    #[arg(long, value_delimiter = ',')]
    only: Vec<String>,

    /// Show entries that were not found on this system
    #[arg(short, long)]
    verbose: bool,

    /// Skip service detection (launchctl / systemctl / sc)
    #[arg(long)]
    no_services: bool,

    /// Skip version-manager probes
    #[arg(long)]
    no_version_managers: bool,

    /// Path to a custom catalog TOML file (overrides/extends builtin)
    #[arg(long)]
    catalog: Option<PathBuf>,

    /// Per-probe timeout in milliseconds
    #[arg(long, default_value_t = 5000, value_parser = parse_positive_u64)]
    timeout_ms: u64,

    /// Maximum number of binary probes running at the same time
    #[arg(long, default_value_t = 32, value_parser = parse_jobs)]
    jobs: usize,
}

#[derive(Subcommand, Debug)]
enum Command {
    /// Check whether a newer envprobe version is available
    CheckUpdate,
    /// Update envprobe from the latest GitHub release
    Update,
}

fn parse_category(value: &str) -> std::result::Result<model::Category, String> {
    model::Category::parse(value).ok_or_else(|| {
        format!(
            "unknown category {:?}; expected one of: {}",
            value,
            model::Category::accepted_values().join(", ")
        )
    })
}

fn parse_jobs(value: &str) -> std::result::Result<usize, String> {
    let jobs = value
        .parse::<usize>()
        .map_err(|_| format!("invalid jobs value {value:?}; expected a positive integer"))?;
    if jobs == 0 {
        Err("jobs must be greater than 0".to_string())
    } else {
        Ok(jobs)
    }
}

fn parse_positive_u64(value: &str) -> std::result::Result<u64, String> {
    let number = value
        .parse::<u64>()
        .map_err(|_| format!("invalid value {value:?}; expected a positive integer"))?;
    if number == 0 {
        Err("value must be greater than 0".to_string())
    } else {
        Ok(number)
    }
}

#[tokio::main]
async fn main() -> Result<ExitCode> {
    // On Windows an update leaves the previous exe as envprobe.old (locked until the
    // updating process exits); clear it on the next run so it doesn't linger. Before
    // arg parsing so even `--version`/`--help` (clap exits early) still clears it.
    #[cfg(windows)]
    self_update::cleanup_stale_backup();

    let cli = Cli::parse();

    if let Some(command) = cli.command {
        match command {
            Command::CheckUpdate => self_update::check_update()?,
            Command::Update => self_update::update()?,
        }
        return Ok(ExitCode::SUCCESS);
    }

    let manifest = cli.check.as_deref().map(check::load).transpose()?;
    let mut loaded = catalog::load_builtin()?;
    if let Some(path) = &cli.catalog {
        let user_loaded = catalog::load_user(path)?;
        loaded = catalog::merge(loaded, user_loaded);
    }

    let wanted_names: HashSet<&str> = cli.only.iter().map(|s| s.as_str()).collect();
    let wanted_cats: Option<&[model::Category]> = if cli.category.is_empty() {
        None
    } else {
        Some(&cli.category)
    };

    let mut tools = loaded.tools;
    let mut services = loaded.services;

    if !cli.only.is_empty() {
        tools.retain(|e| wanted_names.contains(e.name.as_str()));
        services.retain(|e| wanted_names.contains(e.name.as_str()));
    }

    if let Some(cats) = wanted_cats {
        tools.retain(|e| cats.contains(&e.category));
        services.retain(|e| cats.contains(&e.category));
    }

    let binary_findings = stream::iter(tools.iter())
        .map(|e| probe::binary::probe(e, cli.timeout_ms))
        .buffer_unordered(cli.jobs)
        .collect::<Vec<_>>();

    let service_findings = async {
        if cli.no_services || services.is_empty() {
            Vec::new()
        } else {
            probe::service::probe_all(&services, cli.timeout_ms).await
        }
    };

    let vm_findings = async {
        if cli.no_version_managers || !version_managers_may_match(&wanted_names, wanted_cats) {
            Vec::new()
        } else {
            probe::version_mgr::probe_all(cli.timeout_ms).await
        }
    };

    let apps = probe::app::probe_all(&wanted_names, wanted_cats, cli.timeout_ms, cli.jobs);
    let (mut findings, services, vms, apps) =
        tokio::join!(binary_findings, service_findings, vm_findings, apps);

    probe::app::merge(&mut findings, apps);
    findings.extend(services);
    for vm in vms {
        if matches!(vm.kind, model::FindingKind::VersionManager) {
            if let Some(existing) = findings
                .iter_mut()
                .find(|f| f.name == vm.name && f.path == vm.path)
            {
                if existing.status == model::Status::Installed {
                    existing.kind = vm.kind;
                } else {
                    *existing = vm;
                }
                continue;
            }
        }
        findings.push(vm);
    }

    if let Some(cats) = wanted_cats {
        findings.retain(|f| cats.contains(&f.category));
    }
    if !cli.only.is_empty() {
        findings.retain(|f| wanted_names.contains(f.name.as_str()));
    }

    let mut exit = ExitCode::SUCCESS;
    let rendered = if let Some(manifest) = manifest {
        let report = check::check(&manifest, &findings)?;
        if !report.ok {
            exit = ExitCode::FAILURE;
        }
        report.render(cli.json)?
    } else if cli.freeze {
        check::freeze(&findings)?
    } else {
        let packages = match &cli.global_packages {
            Some(filter) => Some(probe::global_pkgs::probe_all(filter, cli.timeout_ms).await),
            None => None,
        };
        render_inventory(&cli, findings, packages.as_deref())?
    };

    if let Some(path) = cli.output {
        std::fs::write(&path, rendered)
            .with_context(|| format!("failed to write {}", path.display()))?;
    } else {
        print!("{rendered}");
    }
    Ok(exit)
}

fn render_inventory(
    cli: &Cli,
    mut findings: Vec<model::Finding>,
    packages: Option<&[probe::global_pkgs::Inventory]>,
) -> Result<String> {
    let host = model::HostInfo::detect();
    if cli.json {
        if !cli.verbose {
            findings.retain(|f| f.status != model::Status::NotFound);
        }
        Ok(output::json::render(&host, &findings, packages)?)
    } else if cli.markdown {
        Ok(output::markdown::render(
            &host,
            &findings,
            cli.verbose,
            packages.unwrap_or_default(),
        ))
    } else {
        // Box-drawing glyphs and color only when writing to a real terminal;
        // piped or redirected output is plain ASCII, which a legacy Windows code
        // page (e.g. GBK on PowerShell 5.1) can't mangle.
        let terminal = cli.output.is_none() && std::io::stdout().is_terminal();
        let color = terminal
            && !cli.no_color
            && !std::env::var_os("NO_COLOR").is_some_and(|s| !s.is_empty());
        Ok(output::table::render(
            &host,
            &findings,
            cli.verbose,
            color,
            !terminal,
            packages.unwrap_or_default(),
        ))
    }
}

fn version_managers_may_match(
    wanted_names: &HashSet<&str>,
    wanted_cats: Option<&[model::Category]>,
) -> bool {
    let category_match = match wanted_cats {
        None => true,
        Some(cats) => cats.iter().any(|cat| {
            matches!(
                cat,
                model::Category::VersionManager
                    | model::Category::Language
                    | model::Category::Other
            )
        }),
    };

    if !category_match {
        return false;
    }

    wanted_names.is_empty()
        || wanted_names.iter().any(|name| {
            matches!(
                *name,
                "pyenv"
                    | "nvm"
                    | "rbenv"
                    | "asdf"
                    | "conda"
                    | "mise"
                    | "volta"
                    | "fnm"
                    | "jenv"
                    | "rustup"
                    | "sdkman"
                    | "proto"
                    | "vfox"
                    | "kotlin"
                    | "scala"
                    | "groovy"
                    | "gradle"
                    | "maven"
                    | "elixir"
                    | "erlang"
                    | "npm"
                    | "yarn"
                    | "pnpm"
                    | "python"
                    | "node"
                    | "ruby"
                    | "go"
                    | "java"
                    | "php"
                    | "rust"
                    | "deno"
                    | "bun"
                    | "lua"
            ) || name.starts_with("conda:")
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::error::ErrorKind;

    #[test]
    fn global_packages_are_opt_in() {
        assert!(Cli::try_parse_from(["envprobe"])
            .unwrap()
            .global_packages
            .is_none());
        let all = Cli::try_parse_from(["envprobe", "--global-packages"]).unwrap();
        assert_eq!(all.global_packages, Some(vec![]));
        let some = Cli::try_parse_from(["envprobe", "--global-packages", "npm,pipx"]).unwrap();
        use probe::global_pkgs::Manager;
        assert_eq!(
            some.global_packages,
            Some(vec![Manager::Npm, Manager::Pipx])
        );
    }

    #[test]
    fn rejects_conflicting_manifest_modes() {
        for args in [
            vec!["envprobe", "--freeze", "--check", "tools.toml"],
            vec!["envprobe", "--check", "tools.toml", "check-update"],
            vec!["envprobe", "--freeze", "update"],
        ] {
            assert!(Cli::try_parse_from(args).is_err());
        }
    }

    #[test]
    fn parses_category_aliases() {
        let cli = Cli::try_parse_from(["envprobe", "--category", "lang,db"]).unwrap();

        assert_eq!(
            cli.category,
            vec![model::Category::Language, model::Category::Database]
        );
    }

    #[test]
    fn parses_editor_and_browser() {
        use model::Category;
        assert_eq!(Category::parse("editor"), Some(Category::Editor));
        assert_eq!(Category::parse("ide"), Some(Category::Editor));
        assert_eq!(Category::parse("browser"), Some(Category::Browser));
    }

    #[test]
    fn rejects_conflicting_formats() {
        let err = Cli::try_parse_from(["envprobe", "--json", "--markdown"]).unwrap_err();
        assert_eq!(err.kind(), ErrorKind::ArgumentConflict);
    }

    #[test]
    fn rejects_unknown_category() {
        let err = Cli::try_parse_from(["envprobe", "--category", "lang,nope"]).unwrap_err();

        assert_eq!(err.kind(), ErrorKind::ValueValidation);
    }

    #[test]
    fn parses_check_update_subcommand() {
        let cli = Cli::try_parse_from(["envprobe", "check-update"]).unwrap();

        assert!(matches!(cli.command, Some(Command::CheckUpdate)));
    }

    #[test]
    fn parses_jobs_option() {
        let cli = Cli::try_parse_from(["envprobe", "--jobs", "8"]).unwrap();

        assert_eq!(cli.jobs, 8);
    }

    #[test]
    fn rejects_zero_jobs() {
        let err = Cli::try_parse_from(["envprobe", "--jobs", "0"]).unwrap_err();

        assert_eq!(err.kind(), ErrorKind::ValueValidation);
    }

    #[test]
    fn rejects_zero_timeout() {
        let err = Cli::try_parse_from(["envprobe", "--timeout-ms", "0"]).unwrap_err();

        assert_eq!(err.kind(), ErrorKind::ValueValidation);
    }

    #[test]
    fn skips_version_managers_for_unrelated_only_filter() {
        let wanted_names = HashSet::from(["git"]);

        assert!(!version_managers_may_match(&wanted_names, None));
    }

    #[test]
    fn keeps_deep_probes_for_all_new_managers() {
        for name in [
            "mise", "volta", "fnm", "jenv", "rustup", "sdkman", "proto", "vfox",
        ] {
            assert!(version_managers_may_match(&HashSet::from([name]), None));
        }
    }

    #[test]
    fn keeps_version_managers_for_managed_runtime_filter() {
        let wanted_names = HashSet::from(["python"]);

        assert!(version_managers_may_match(&wanted_names, None));
    }
}
