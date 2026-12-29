use std::env;
use std::path::Path;

pub fn classify(path: &Path) -> Option<String> {
    if path.as_os_str().is_empty() {
        return None;
    }
    let text = path.to_string_lossy();
    let normalized = text.replace('\\', "/");
    let lower = normalized.to_ascii_lowercase();
    for (segment, label) in [
        ("/scoop/shims/", "scoop"),
        ("/chocolatey/bin/", "choco"),
        ("/winget/", "winget"),
    ] {
        if lower.contains(segment) {
            return Some(label.into());
        }
    }

    // conda installs base and envs under these roots, so classify tools found there as conda.
    for marker in [
        "/miniconda",
        "/anaconda",
        "/miniforge",
        "/conda/",
        "/condabin/",
    ] {
        if lower.contains(marker) {
            return Some("conda".into());
        }
    }

    if normalized.contains("/pipx/venvs/") {
        return Some("pipx".into());
    }
    let from_nvm = normalized
        .split_once("/versions/node/")
        .and_then(|(_, rest)| rest.split_once('/'))
        .is_some_and(|(version, tail)| !version.is_empty() && tail.starts_with("bin/"));
    if normalized.contains("/node_modules/.bin/") || from_nvm {
        return Some("npm".into());
    }

    let relative = ["HOME", "USERPROFILE"]
        .into_iter()
        .filter_map(env::var_os)
        .filter(|v| !v.is_empty())
        .find_map(|home| path.strip_prefix(home).ok());
    if let Some(label) = relative.and_then(home_source) {
        return Some(label.into());
    }
    for (dir, label) in [
        ("/opt/homebrew", "brew"),
        ("/usr/local/Cellar", "brew"),
        ("/usr/local/opt", "brew"),
        ("/home/linuxbrew/.linuxbrew", "brew"),
        ("/usr/bin", "system"),
        ("/bin", "system"),
        ("/usr/sbin", "system"),
        ("/sbin", "system"),
        ("/usr/local/bin", "local"),
    ] {
        if path.starts_with(dir) {
            return Some(label.into());
        }
    }
    Some("manual".into())
}

fn home_source(relative: &Path) -> Option<&'static str> {
    [
        (".cargo/bin", "cargo"),
        (".local/pipx", "pipx"),
        (".pyenv", "pyenv"),
        (".rbenv", "rbenv"),
        (".asdf", "asdf"),
        (".local/share/mise", "mise"),
        (".volta", "volta"),
        (".rustup", "rustup"),
    ]
    .into_iter()
    .find_map(|(dir, label)| relative.starts_with(dir).then_some(label))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classifies_install_paths() {
        for (path, label) in [
            ("/opt/homebrew/bin/git", "brew"),
            ("/usr/local/Cellar/git/2/bin/git", "brew"),
            ("/usr/bin/git", "system"),
            ("/usr/local/bin/tool", "local"),
            ("/usr/binary/tool", "manual"),
            ("/opt/custom/bin/tool", "manual"),
            ("/tmp/pipx/venvs/black/bin/black", "pipx"),
            ("/project/node_modules/.bin/eslint", "npm"),
            ("/home/user/.nvm/versions/node/v24/bin/node", "npm"),
            ("/home/user/miniconda3/bin/python", "conda"),
            ("/home/user/miniconda3/envs/ml/bin/python", "conda"),
            ("/opt/conda/bin/python", "conda"),
            ("/Users/me/anaconda3/bin/conda", "conda"),
            (r"C:\Users\dev\miniforge3\python.exe", "conda"),
            (r"C:\Users\dev\scoop\shims\git.exe", "scoop"),
            (r"C:\ProgramData\chocolatey\bin\git.exe", "choco"),
            (r"C:\Users\dev\WinGet\Links\git.exe", "winget"),
        ] {
            assert_eq!(classify(Path::new(path)).as_deref(), Some(label), "{path}");
        }
    }

    #[test]
    fn classifies_home_paths() {
        let Some(home) = env::var_os("HOME").or_else(|| env::var_os("USERPROFILE")) else {
            return;
        };
        for (path, label) in [
            (".cargo/bin/rg", "cargo"),
            (".cargo/binary/rg", "manual"),
            (".local/share/mise/shims/go", "mise"),
            (".pyenv/shims/python", "pyenv"),
        ] {
            assert_eq!(
                classify(&Path::new(&home).join(path)).as_deref(),
                Some(label)
            );
        }
    }
}
