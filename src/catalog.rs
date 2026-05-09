//! Rice catalog — YAML, Nix-native format.

use std::fs;
use std::path::Path;

use anyhow::{Context, Result, ensure};
use indexmap::IndexMap;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
pub struct Catalog {
    pub rices: IndexMap<String, RiceEntry>,
}

#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct RiceEntry {
    /// Human-readable display name.
    pub display_name: String,
    /// GitHub handle of the rice author.
    pub creator_name: String,
    /// Git repo URL.
    pub repo: String,
    /// Git ref (branch, tag, SHA) — passed to `git checkout --detach`.
    pub commit: String,
    /// Source path inside the clone, relative to root. Symlink this.
    pub symlink_src: String,
    /// Destination under $HOME. Must start with ~/.
    pub symlink_dst: String,
    /// Packages to install via `nix profile install`. Nixpkgs attribute paths.
    /// e.g. ["hyprland", "wl-clipboard", "nixpkgs#waybar"]
    #[serde(default)]
    pub packages: Vec<String>,
    /// CLI-only preview packages (lighter weight, for the preview step).
    #[serde(default)]
    pub preview_packages: Vec<String>,
    /// Nix flake reference for fully-managed rices. Overrides symlink_src/dst.
    /// e.g. "github:someuser/dotfiles#rice-name"
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub flake: Option<String>,
    /// Activation command (inside clone). Defaults to quickshell -c <name>.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub activate_cmd: Option<Vec<String>>,
}

impl Catalog {
    pub fn parse(s: &str) -> Result<Self> {
        let cat: Catalog = serde_yaml::from_str(s).context("parsing catalog YAML")?;
        for (name, entry) in &cat.rices {
            validate_name(name)?;
            validate_entry(name, entry)?;
        }
        Ok(cat)
    }

    pub fn from_file(path: &Path) -> Result<Self> {
        let body = fs::read_to_string(path)
            .with_context(|| format!("reading catalog {}", path.display()))?;
        Self::parse(&body)
    }

    pub fn get(&self, name: &str) -> Option<&RiceEntry> {
        self.rices.get(name)
    }
}

pub fn validate_name(name: &str) -> Result<()> {
    let bad = name.is_empty()
        || name == "."
        || name == ".."
        || name.starts_with('-')
        || name.chars().any(|c| matches!(c, '/' | '\\' | '\0'));
    ensure!(!bad, "invalid rice name {name:?}");
    Ok(())
}

fn validate_entry(name: &str, entry: &RiceEntry) -> Result<()> {
    ensure!(!entry.display_name.is_empty(), "{name}: display_name is empty");
    ensure!(!entry.creator_name.is_empty(), "{name}: creator_name is empty");
    ensure!(!entry.repo.is_empty(), "{name}: repo is empty");
    ensure!(!entry.commit.is_empty(), "{name}: commit is empty");

    let src = std::path::Path::new(&entry.symlink_src);
    ensure!(!src.is_absolute(), "{name}: symlink_src must be relative, got {:?}", entry.symlink_src);
    ensure!(
        !src.components().any(|c| matches!(c, std::path::Component::ParentDir)),
        "{name}: symlink_src must not contain .."
    );

    ensure!(!entry.symlink_dst.is_empty(), "{name}: symlink_dst is empty");
    ensure!(
        entry.symlink_dst.starts_with("~/"),
        "{name}: symlink_dst must start with ~/, got {:?}", entry.symlink_dst
    );

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const MINIMAL: &str = r#"
rices:
  dms:
    display_name: "DankMaterialShell"
    creator_name: "AvengeMedia"
    repo: "https://github.com/AvengeMedia/DankMaterialShell"
    commit: "c6ed64b24e414cd4b9588b645a6345b15fa697f4"
    symlink_src: "quickshell"
    symlink_dst: "~/.config/quickshell/dms"
"#;

    #[test]
    fn parses_minimal() {
        let c = Catalog::parse(MINIMAL).unwrap();
        let e = c.get("dms").unwrap();
        assert_eq!(e.display_name, "DankMaterialShell");
        assert!(e.packages.is_empty());
        assert!(e.flake.is_none());
    }

    #[test]
    fn parses_full_entry() {
        let t = r#"
rices:
  caelestia:
    display_name: "Caelestia"
    creator_name: "soramenew"
    repo: "https://github.com/caelestia-dots/shell"
    commit: "stable"
    symlink_src: "."
    symlink_dst: "~/.config/quickshell/caelestia"
    packages:
      - hyprland
      - wl-clipboard
      - wofi
    flake: "github:caelestia-dots/shell#caelestia"
"#;
        let c = Catalog::parse(t).unwrap();
        let e = c.get("caelestia").unwrap();
        assert_eq!(e.packages, vec!["hyprland", "wl-clipboard", "wofi"]);
        assert_eq!(e.flake.as_deref(), Some("github:caelestia-dots/shell#caelestia"));
    }

    #[test]
    fn rejects_bad_symlink_dst() {
        for bad in ["/etc/x", "~", "~/../escape"] {
            let t = format!(r#"
rices:
  x:
    display_name: "X"
    creator_name: "x"
    repo: "https://x"
    commit: "abc123"
    symlink_src: "."
    symlink_dst: "{bad}"
"#);
            assert!(Catalog::parse(&t).is_err(), "accepted {bad:?}");
        }
    }
}