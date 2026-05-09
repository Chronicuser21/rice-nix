//! Nix package management layer — replaces Arch pacman/paru/yay.
//!
//! On NixOS, packages come from nixpkgs via the user's profile.
//! We use `nix profile install` (preferred on flakes) or `nix-env -i`.
//! Neither requires root — user profile installs are fully unprivileged.

use std::env;
use std::process::{Command, Stdio};

use anyhow::{Context, Result, anyhow};

/// Detect whether `nix` is available on PATH.
pub fn is_available() -> bool {
    let path = match env::var_os("PATH") {
        Some(p) => p,
        None => return false,
    };
    for dir in env::split_paths(&path) {
        let candidate = dir.join("nix");
        if std::fs::metadata(&candidate).is_ok_and(|m| m.is_file()) {
            return true;
        }
    }
    false
}

/// Ensure nix is present. Call this before any install/remove.
pub fn preflight() -> Result<()> {
    if !is_available() {
        return Err(anyhow!(
            "nix not found in PATH — ensure Nix is installed:\n  \
             curl --proto '=https' --tlsv1.2 -sSf -L https://nixos.org/nix/install | sh"
        ));
    }
    let status = Command::new("nix")
        .arg("--version")
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .context("running nix --version")?;
    if !status.success() {
        return Err(anyhow!("nix --version failed"));
    }
    Ok(())
}

/// Resolve attribute paths to full flake refs before installing.
/// "hyprland" -> "nixpkgs#hyprland"
/// "github:foo/bar#pkg" -> as-is
/// "nixpkgs#waybar" -> as-is
fn resolve_pkg(pkg: &str) -> String {
    if pkg.contains('#') || pkg.starts_with("github:") || pkg.starts_with("git+") {
        pkg.to_string()
    } else {
        format!("nixpkgs#{pkg}")
    }
}

/// Install packages into the user profile via `nix profile install`.
pub fn install_packages(pkgs: &[String]) -> Result<()> {
    if pkgs.is_empty() {
        return Ok(());
    }
    validate_pkgs(pkgs)?;

    preflight()?;

    let resolved: Vec<String> = pkgs.iter().map(|p| resolve_pkg(p)).collect();

    // Determine profile path.
    let profile = env::var("RICE_NIX_PROFILE")
        .map(PathBuf::from)
        .unwrap_or_else(|_| {
            let home = env::var("HOME").unwrap_or_default();
            PathBuf::from(home).join(".nix-profile")
        });

    let mut cmd = Command::new("nix");
    cmd.arg("profile");
    if let Ok(p) = env::var("RICE_NIX_PROFILE") {
        cmd.arg("--profile").arg(&p);
    }
    cmd.arg("install");
    cmd.args(&resolved);
    cmd.stdin(Stdio::null())
       .stdout(Stdio::inherit())
       .stderr(Stdio::inherit());

    let status = cmd.status()
        .with_context(|| "spawning nix profile install".to_string())?;
    if !status.success() {
        return Err(nix_fail(status, "nix profile install"));
    }
    Ok(())
}

/// Remove packages from the user profile.
pub fn remove_packages(pkgs: &[String]) -> Result<()> {
    if pkgs.is_empty() {
        return Ok(());
    }
    validate_pkgs(pkgs)?;
    preflight()?;

    let resolved: Vec<String> = pkgs.iter().map(|p| resolve_pkg(p)).collect();

    let mut cmd = Command::new("nix");
    cmd.arg("profile");
    if let Ok(p) = env::var("RICE_NIX_PROFILE") {
        cmd.arg("--profile").arg(&p);
    }
    cmd.arg("remove");
    cmd.args(&resolved);
    cmd.stdin(Stdio::null())
       .stdout(Stdio::inherit())
       .stderr(Stdio::inherit());

    let status = cmd.status()
        .with_context(|| "spawning nix profile remove".to_string())?;
    if !status.success() {
        return Err(nix_fail(status, "nix profile remove"));
    }
    Ok(())
}

/// Check if a resolved package path is installed.
pub fn is_installed(flake_ref: &str) -> Result<bool> {
    preflight()?;
    let out = Command::new("nix")
        .args(["profile", "list", "--json"])
        .output()
        .context("running nix profile list --json")?;

    // Simple grep approach — parse JSON if available
    let body = String::from_utf8_lossy(&out.stdout);
    // Check if any installed package matches the flake ref
    if body.contains(flake_ref) {
        return Ok(true);
    }

    // Fallback: try nix-env -q
    let pkg_name = flake_ref.split('#').last().unwrap_or(flake_ref);
    let status = Command::new("nix-env")
        .args(["-q", pkg_name])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .context("running nix-env -q")?;
    Ok(status.code() == Some(0))
}

/// Which packages from `pkgs` are NOT installed.
pub fn missing(pkgs: &[String]) -> Result<Vec<String>> {
    let mut out = Vec::new();
    for p in pkgs {
        let resolved = resolve_pkg(p);
        if !is_installed(&resolved)? {
            out.push(p.clone());
        }
    }
    Ok(out)
}

/// Are all packages satisfied?
pub fn deps_satisfied(pkgs: &[String]) -> Result<bool> {
    Ok(missing(pkgs)?.is_empty())
}

fn nix_fail(status: std::process::ExitStatus, label: &str) -> anyhow::Error {
    if let Some(sig) = status.signal() {
        anyhow!("{label} killed by signal {sig}")
    } else {
        match status.code() {
            Some(0) => anyhow!("{label} exited 0 (unexpected)"),
            Some(n) => anyhow!("{label} failed (exit {n}) — see output above"),
            None => anyhow!("{label} exited without status"),
        }
    }
}

fn validate_pkgs(pkgs: &[String]) -> Result<()> {
    for p in pkgs {
        if p.is_empty() {
            return Err(anyhow!("empty package name"));
        }
        if p.starts_with('-') {
            return Err(anyhow!("package name cannot start with '-': {p}"));
        }
        // Reject shell injection chars
        if p.contains(';') || p.contains('`') || p.contains('$') || p.contains('(') || p.contains(')') {
            return Err(anyhow!("refusing package name with shell chars: {p}"));
        }
        // Attribute paths have dots, dashes, underscores, @ — that's fine
        if !p.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-' | '#' | '@' | '/')) {
            return Err(anyhow!("unexpected chars in package name: {p}"));
        }
    }
    Ok(())
}

use std::path::PathBuf;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolve_pkg_cases() {
        assert_eq!(resolve_pkg("hyprland"), "nixpkgs#hyprland");
        assert_eq!(resolve_pkg("nixpkgs#waybar"), "nixpkgs#waybar");
        assert_eq!(resolve_pkg("github:foo/bar#pkg"), "github:foo/bar#pkg");
    }

    #[test]
    fn validate_rejects_empty() {
        assert!(validate_pkgs(&[]).is_ok());
        assert!(validate_pkgs(&["hyprland".into()]).is_ok());
        assert!(validate_pkgs(&["".into()]).is_err());
    }
}