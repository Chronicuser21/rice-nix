//! Filesystem layout for rice-nix state.

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, anyhow};
use serde::{Deserialize, Serialize};
use xdg::BaseDirectories;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct OriginalShell {
    pub argv: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cwd: Option<String>,
}

pub struct Paths {
    pub home: PathBuf,
    pub config_home: PathBuf,
    pub cache_home: PathBuf,
    pub data_home: PathBuf,
    xdg: Option<BaseDirectories>,
}

impl Paths {
    pub fn from_env() -> Result<Self> {
        let home = resolve_home_from(std::env::var("HOME").ok().as_deref())?;
        let config_home = resolve_config_home_from(
            std::env::var("XDG_CONFIG_HOME").ok().as_deref(),
            &home,
        )?;
        let xdg = BaseDirectories::with_prefix("rice-nix").ok();
        let cache_home = xdg.as_ref()
            .and_then(|x| x.get_cache_home().ok())
            .ok_or_else(|| anyhow!("cannot resolve cache home — set XDG_CACHE_HOME or ensure HOME is set"))?;
        let data_home = xdg.as_ref()
            .and_then(|x| x.get_data_home().ok())
            .ok_or_else(|| anyhow!("cannot resolve data home — set XDG_DATA_HOME or ensure HOME is set"))?;
        Ok(Self { home, config_home, cache_home, data_home, xdg })
    }

    pub fn lock(&self) -> PathBuf { self.cache_home.join("lock") }
    pub fn rices_dir(&self) -> PathBuf { self.cache_home.join("rices") }
    pub fn clone_dir(&self, name: &str) -> Result<PathBuf> {
        validate_name(name)?;
        Ok(self.rices_dir().join(name))
    }
    pub fn last_run_log(&self) -> PathBuf { self.cache_home.join("last-run.log") }
    pub fn installs_dir(&self) -> PathBuf { self.data_home.join("installs") }
    pub fn current_json(&self) -> PathBuf { self.installs_dir().join("current.json") }
    pub fn record_json(&self, name: &str) -> Result<PathBuf> {
        validate_name(name)?;
        Ok(self.installs_dir().join(format!("{name}.json")))
    }
    pub fn original_file(&self) -> PathBuf { self.cache_home.join("original") }

    pub fn ensure_rices(&self) -> Result<()> {
        fs::create_dir_all(self.rices_dir())
            .with_context(|| format!("creating {}", self.rices_dir().display()))
    }
    pub fn ensure_installs(&self) -> Result<()> {
        fs::create_dir_all(self.installs_dir())
            .with_context(|| format!("creating {}", self.installs_dir().display()))
    }

    pub fn original(&self) -> Result<Option<OriginalShell>> {
        let path = self.original_file();
        let s = match fs::read_to_string(&path) {
            Ok(s) => s,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(e).with_context(|| format!("reading {}", path.display())),
        };
        Ok(serde_json::from_str::<Option<OriginalShell>>(s.trim()).unwrap_or(None))
    }

    pub fn set_original(&self, shell: Option<&OriginalShell>) -> Result<()> {
        let body = serde_json::to_string(&shell).context("serializing original shell")?;
        write_line_file(&self.original_file(), &body)
    }

    pub fn clear_original(&self) -> Result<()> {
        match fs::remove_file(self.original_file()) {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(e).with_context(|| format!("removing {}", self.original_file().display())),
        }
    }
}

fn resolve_home_from(home: Option<&str>) -> Result<PathBuf> {
    let home = home.filter(|s| !s.is_empty())
        .ok_or_else(|| anyhow!("HOME must be set"))?;
    let home = PathBuf::from(home);
    if home.as_os_str() == "/" {
        return Err(anyhow!("HOME is '/' — refusing"));
    }
    Ok(home)
}

fn resolve_config_home_from(config_home: Option<&str>, home: &Path) -> Result<PathBuf> {
    match config_home.filter(|s| !s.is_empty()) {
        Some(raw) => {
            let p = PathBuf::from(raw);
            if p.is_absolute() { Ok(p) }
            else { Err(anyhow!("XDG_CONFIG_HOME must be absolute")) }
        }
        None => Ok(home.join(".config")),
    }
}

fn validate_name(name: &str) -> Result<()> {
    if name.is_empty() || name == "." || name == ".."
        || name.chars().any(|c| matches!(c, '/' | '\\' | '\0'))
    {
        return Err(anyhow!("invalid rice name: {name:?}"));
    }
    Ok(())
}

pub fn expand_home(raw: &str, home: &Path) -> PathBuf {
    if let Some(rest) = raw.strip_prefix("~/") {
        home.join(rest)
    } else if raw == "~" {
        home.to_path_buf()
    } else {
        PathBuf::from(raw)
    }
}

pub fn expand_config_path(raw: &str, home: &Path, config_home: &Path) -> PathBuf {
    if let Some(rest) = raw.strip_prefix("~/.config/") {
        config_home.join(rest)
    } else {
        expand_home(raw, home)
    }
}

fn write_line_file(path: &Path, contents: &str) -> Result<()> {
    let mut tmp = path.as_os_str().to_os_string();
    tmp.push(".tmp");
    let tmp = PathBuf::from(tmp);
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).with_context(|| format!("creating {parent}", parent.display()))?;
    }
    let mut f = fs::OpenOptions::new()
        .create(true).truncate(true).write(true)
        .open(&tmp)
        .with_context(|| format!("opening {tmp}", tmp.display()))?;
    let res = f.write_all(contents.as_bytes())
        .and_then(|_| f.write_all(b"\n"))
        .and_then(|_| f.sync_all());
    if let Err(e) = res {
        let _ = fs::remove_file(&tmp);
        return Err(e).with_context(|| format!("writing {tmp}", tmp.display()));
    }
    drop(f);
    if let Err(e) = fs::rename(&tmp, path) {
        let _ = fs::remove_file(&tmp);
        return Err(e).with_context(|| format!("renaming {tmp} -> {path}", tmp.display(), path.display()));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp_paths() -> (tempfile::TempDir, Paths) {
        use std::fs;
        let t = tempfile::tempdir().unwrap();
        let home = t.path().to_path_buf();
        let cache = home.join(".cache/rice-nix");
        let data = home.join(".local/share/rice-nix");
        fs::create_dir_all(&cache).unwrap();
        fs::create_dir_all(&data).unwrap();
        let p = Paths::at_roots(home.clone(), cache, data);
        p.ensure_rices().unwrap();
        p.ensure_installs().unwrap();
        (t, p)
    }

    impl Paths {
        fn at_roots(home: PathBuf, cache_home: PathBuf, data_home: PathBuf) -> Self {
            let config_home = home.join(".config");
            Self { home, config_home, cache_home, data_home, xdg: None }
        }
    }

    #[test]
    fn expand_home_cases() {
        let h = std::path::Path::new("/h");
        assert_eq!(expand_home("~/x", h), PathBuf::from("/h/x"));
        assert_eq!(expand_home("~", h), PathBuf::from("/h"));
        assert_eq!(expand_home("/etc/hypr", h), PathBuf::from("/etc/hypr"));
    }

    #[test]
    fn clone_dir_rejects_traversal() {
        let (_t, p) = tmp_paths();
        for bad in ["", ".", "..", "a/b", "a\\b", "a\0b"] {
            assert!(p.clone_dir(bad).is_err(), "accepted: {bad:?}");
        }
        for good in ["caelestia", "noctalia-2", "rice_v1", "Foo.Bar"] {
            assert!(p.clone_dir(good).is_ok());
        }
    }
}