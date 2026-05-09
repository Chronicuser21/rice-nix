//! Preview / install / uninstall pipeline.

use std::fs;
use std::io::Write;
use std::path::Path;
use std::process::Command;

use anyhow::{Context, Result, anyhow};
use serde::Serialize;

use crate::catalog::{Catalog, RiceEntry};
use crate::events::{Event, EventWriter, Step, StepState};
use crate::nix;
use crate::paths::{Paths, expand_config_path};

use super::record::{
    InstallRecord, NixDiff, SCHEMA_VERSION, clear_current,
    load_record, read_current, save_record, write_current,
};
use super::symlink as symlink_shape;

#[derive(Debug, Clone, Copy, Default)]
pub struct Flags {
    pub force: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ListRow {
    pub name: String,
    pub display_name: String,
    pub creator_name: String,
    pub repo: String,
    pub installed: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct StatusRow {
    pub installed: Option<InstallRecord>,
}

macro_rules! try_stage {
    ($events:expr, $stage:literal, $expr:expr $(,)?) => {
        match $expr {
            Ok(v) => v,
            Err(e) => {
                emit_fail($events, $stage, &format!("{e:#}"), None)?;
                return Ok(false);
            }
        }
    };
}

pub fn run_install<W: Write>(
    cat: &Catalog,
    paths: &Paths,
    name: &str,
    events: &mut EventWriter<W>,
) -> Result<bool> {
    run_activate(cat, paths, name, true, events)
}

pub fn run_preview<W: Write>(
    cat: &Catalog,
    paths: &Paths,
    name: &str,
    events: &mut EventWriter<W>,
) -> Result<bool> {
    run_activate(cat, paths, name, false, events)
}

fn run_activate<W: Write>(
    cat: &Catalog,
    paths: &Paths,
    name: &str,
    full: bool,
    events: &mut EventWriter<W>,
) -> Result<bool> {
    let sub = if full { "install" } else { "preview" };
    hello(events, sub)?;
    try_stage!(events, "init", paths.ensure_rices());
    try_stage!(events, "init", paths.ensure_installs());

    let entry = match cat.get(name) {
        Some(e) => e,
        None => {
            emit_fail(events, "preflight", &format!("{name}: not in catalog"), None)?;
            return Ok(false);
        }
    };

    step(events, Step::Preflight, StepState::Start)?;
    try_stage!(events, "preflight", git_preflight());
    try_stage!(events, "preflight", nix::preflight());
    let current = try_stage!(events, "preflight", read_current(paths));
    step(events, Step::Preflight, StepState::Done)?;

    // Evict outgoing rice.
    if let Some(outgoing) = current.as_deref() {
        if outgoing != name {
            step(events, Step::Preflight, StepState::Start)?;
            try_stage!(events, "preflight", run_uninstall(paths, Flags::default(), events, outgoing));
            step(events, Step::Preflight, StepState::Done)?;
        }
    }

    step(events, Step::Clone, StepState::Start)?;
    try_stage!(events, "clone", do_clone(paths, name, entry));
    step(events, Step::Clone, StepState::Done)?;

    // Install packages if this is a full install with packages.
    let packages: Vec<String> = if full {
        entry.packages.clone()
    } else {
        entry.preview_packages.clone()
    };

    let mut nix_diff = NixDiff::default();
    if !packages.is_empty() {
        step(events, Step::NixProfile, StepState::Start)?;
        let missing = try_stage!(events, "nix_profile", nix::missing(&packages));
        if !missing.is_empty() {
            let install_result = nix::install_packages(&missing);
            nix_diff.added = missing;
            if install_result.is_err() {
                step(events, Step::NixProfile, StepState::Done)?;
                emit_fail(events, "nix_profile", &install_result.unwrap_err().to_string(), None)?;
                return Ok(false);
            }
        }
        step(events, Step::NixProfile, StepState::Done)?;
    }

    // Record before symlink so uninstall can roll back packages.
    step(events, Step::Record, StepState::Start)?;
    let record = InstallRecord {
        schema_version: SCHEMA_VERSION,
        name: name.to_string(),
        commit: entry.commit.clone(),
        installed_at: InstallRecord::now_rfc3339(),
        symlink_path: Some(expand_config_path(
            &entry.symlink_dst,
            &paths.home,
            &paths.config_home,
        )),
        symlink_target: Some(paths.clone_dir(name)?),
        added_packages: nix_diff.added.clone(),
        removed_packages: vec![],
        flake: entry.flake.clone(),
    };
    let record_path = try_stage!(events, "record", paths.record_json(name));
    try_stage!(events, "record", save_record(&record_path, &record));
    try_stage!(events, "record", write_current(paths, name));
    step(events, Step::Record, StepState::Done)?;

    // Symlink the rice config directory.
    step(events, Step::Symlink, StepState::Start)?;
    if let Err(e) = symlink_shape::create_symlink(
        &paths.clone_dir(name)?,
        entry,
        &paths.home,
        &paths.config_home,
    ) {
        emit_fail(events, "symlink", &format!("{e:#}"), None)?;
        return Ok(false);
    }
    step(events, Step::Symlink, StepState::Done)?;

    // Launch the rice.
    step(events, Step::Launch, StepState::Start)?;
    let log_file = paths.last_run_log();
    if let Err(e) = do_launch(paths, name, entry, &log_file) {
        let tail = read_tail(&log_file);
        emit_fail(events, "launch", &format!("{e:#}"), Some(tail))?;
        return Ok(false);
    }
    step(events, Step::Launch, StepState::Done)?;

    // Verify it's alive.
    step(events, Step::Verify, StepState::Start)?;
    match do_verify(name, &log_file) {
        Ok(true) => {}
        Ok(false) => {
            let tail = read_tail(&log_file);
            emit_fail(events, "verify", "rice process exited", Some(tail))?;
            return Ok(false);
        }
        Err(e) => {
            let tail = read_tail(&log_file);
            emit_fail(events, "verify", &format!("{e:#}"), Some(tail))?;
            return Ok(false);
        }
    }
    step(events, Step::Verify, StepState::Done)?;

    events.emit(&Event::Success {
        active: Some(name.to_string()),
    })?;
    Ok(true)
}

pub fn run_uninstall<W: Write>(
    paths: &Paths,
    flags: Flags,
    events: &mut EventWriter<W>,
    name: &str,
) -> Result<bool> {
    let record_path = match paths.record_json(name) {
        Ok(p) => p,
        Err(e) => {
            emit_fail(events, "record", &format!("{e:#}"), None)?;
            return Ok(false);
        }
    };

    let record: InstallRecord = match load_record(&record_path) {
        Ok(r) => r,
        Err(e) if flags.force => {
            eprintln!("rice-nix: warning: could not load record for {name}: {e}");
            let dummy = InstallRecord {
                schema_version: SCHEMA_VERSION,
                name: name.to_string(),
                commit: String::new(),
                installed_at: String::new(),
                symlink_path: None,
                symlink_target: None,
                added_packages: vec![],
                removed_packages: vec![],
                flake: None,
            };
            dummy
        }
        Err(e) => {
            emit_fail(events, "record", &format!("{e:#}"), None)?;
            return Ok(false);
        }
    };

    // Remove symlink if it's still pointing at our clone.
    if let Some(ref sp) = record.symlink_path {
        if let Some(ref st) = record.symlink_target {
            if fs::read_link(sp).ok().as_ref() == Some(st) {
                let _ = fs::remove_file(sp);
            }
        }
    }

    // Remove added packages.
    if !record.added_packages.is_empty() {
        step(events, Step::NixProfile, StepState::Start)?;
        if let Err(e) = nix::remove_packages(&record.added_packages) {
            eprintln!("rice-nix: warning: failed to remove packages: {e}");
        }
        step(events, Step::NixProfile, StepState::Done)?;
    }

    try_stage!(events, "record", clear_current(paths));
    let _ = fs::remove_file(record_path);
    events.emit(&Event::Success { active: None })?;
    Ok(true)
}

pub fn list(cat: &Catalog, paths: &Paths) -> Result<Vec<ListRow>> {
    let current = read_current(paths)?;
    Ok(cat.rices.iter().map(|(name, entry)| ListRow {
        name: name.clone(),
        display_name: entry.display_name.clone(),
        creator_name: entry.creator_name.clone(),
        repo: entry.repo.clone(),
        installed: current.as_deref() == Some(name.as_str()),
    }).collect())
}

pub fn status(paths: &Paths) -> Result<StatusRow> {
    let Some(name) = read_current(paths)? else {
        return Ok(StatusRow { installed: None });
    };
    Ok(StatusRow {
        installed: Some(load_record(&paths.record_json(&name)?)?),
    })
}

pub fn init_flake(cat_path: &Path, name: &str, entry: &RiceEntry) -> Result<()> {
    let flake = format!(r#"# flake.nix for {name} — {display_name}
# by {creator_name}
# repo: {repo}
# commit: {commit}

{{
  description = "{display_name} — a rice from rice-nix";
  inputs.nixpkgs.url = "github:NixOS/nixpkgs/nixos-unstable";
  inputs.flake-utils.url = "github:numtide/flake-utils";

  outputs = {{ self, nixpkgs, flake-utils }}:
    flake-utils.lib.eachDefaultSystem (system:
      let
        pkgs = import nixpkgs {{ inherit system; }};
      in {{
        devShells.default = pkgs.mkShell {{
          buildInputs = with pkgs; [
            # Add rice dependencies here
{packages}
          ];
        }};
      }}
    );
}}"#,
        name = name,
        display_name = entry.display_name,
        creator_name = entry.creator_name,
        repo = entry.repo,
        commit = entry.commit,
        packages = entry.packages.iter()
            .map(|p| format!("            {p}", p))
            .collect::<Vec<_>>()
            .join("\n")
    );

    let flake_path = cat_path.parent()
        .unwrap_or(std::path::Path::new("."))
        .join("flake.nix");
    fs::write(&flake_path, flake)
        .with_context(|| format!("writing flake.nix to {}", flake_path.display()))?;
    Ok(())
}

// ── helpers ──────────────────────────────────────────────────────────────────

fn hello<W: Write>(events: &mut EventWriter<W>, subcommand: &str) -> Result<()> {
    events.emit(&Event::Hello { version: 1, subcommand: subcommand.to_string() })
}

fn step<W: Write>(events: &mut EventWriter<W>, step: Step, state: StepState) -> Result<()> {
    events.emit(&Event::Step { step, state })
}

fn emit_fail<W: Write>(
    events: &mut EventWriter<W>,
    stage: &str,
    reason: &str,
    log_tail: Option<String>,
) -> Result<()> {
    events.emit(&Event::Fail {
        stage: stage.to_string(),
        reason: reason.to_string(),
        log_tail,
    })
}

fn git_preflight() -> Result<()> {
    let status = Command::new("git")
        .arg("--version")
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()?;
    if !status.success() {
        return Err(anyhow!("git is required but failed --version"));
    }
    Ok(())
}

fn do_clone(paths: &Paths, name: &str, entry: &RiceEntry) -> Result<()> {
    let dest = paths.clone_dir(name)?;
    if !dest.join(".git").exists() {
        let parent = dest.parent()
            .ok_or_else(|| anyhow!("no parent for clone dest"))?;
        fs::create_dir_all(parent)
            .with_context(|| format!("creating {parent}", parent.display()))?;

        let status = git_cmd()
            .args(["clone", "--no-checkout", "--", &entry.repo])
            .arg(&dest)
            .status()
            .context("git clone")?;
        if !status.success() {
            return Err(anyhow!("git clone failed"));
        }
    }

    let status = git_cmd()
        .args(["-C"]).arg(&dest)
        .args(["checkout", "--detach", &entry.commit])
        .status()
        .context("git checkout")?;
    if !status.success() {
        return Err(anyhow!("git checkout {commit} failed", commit = entry.commit));
    }
    Ok(())
}

fn git_cmd() -> Command {
    let mut cmd = Command::new("git");
    cmd.args(["-c", "protocol.ext.allow=never"]);
    cmd
}

fn do_launch(paths: &Paths, name: &str, entry: &RiceEntry, log_file: &Path) -> Result<()> {
    let clone_dir = paths.clone_dir(name)?;

    // Use flake activation if specified.
    if let Some(ref flake) = entry.flake {
        let status = Command::new("nix")
            .args(["run", flake])
            .current_dir(&clone_dir)
            .stdout(std::process::Stdio::inherit())
            .stderr(std::process::Stdio::inherit())
            .status()
            .with_context(|| format!("nix run {flake}"))?;
        if !status.success() {
            return Err(anyhow!("nix run {flake} failed"));
        }
        return Ok(());
    }

    // Use custom activation command if specified.
    if let Some(ref cmd) = entry.activate_cmd {
        if cmd.is_empty() {
            return Err(anyhow!("activate_cmd is empty"));
        }
        let (argv0, rest) = cmd.split_first().unwrap();
        let mut c = Command::new(argv0);
        c.args(rest)
         .current_dir(&clone_dir)
         .env("HOME", &paths.home);
        let log = fs::File::create(log_file)
            .with_context(|| format!("opening {log}", log_file.display()))?;
        c.stdout(log.try_clone().context("cloning log handle")?);
        c.stderr(log);
        c.stdin(std::process::Stdio::null());
        let status = c.status()
            .with_context(|| format!("spawning {argv0}"))?;
        if !status.success() {
            return Err(anyhow!("{argv0} exited non-zero"));
        }
        return Ok(());
    }

    // Default: try quickshell -c <name>
    let argv = vec!["quickshell".to_string(), "-c".to_string(), name.to_string()];
    launch_argv(&argv, &paths.home, log_file)
}

fn launch_argv(argv: &[String], cwd: &Path, log_file: &Path) -> Result<()> {
    let (argv0, rest) = argv.split_first()
        .ok_or_else(|| anyhow!("empty argv"))?;
    let log = fs::File::create(log_file)
        .with_context(|| format!("opening {log}", log_file.display()))?;
    let log_out = log.try_clone()
        .with_context(|| "cloning log handle")?;
    let status = Command::new("setsid")
        .arg("-f")
        .arg(argv0)
        .args(rest)
        .env("QT_FORCE_STDERR_LOGGING", "1")
        .current_dir(cwd)
        .stdin(std::process::Stdio::null())
        .stdout(log_out)
        .stderr(log)
        .status()
        .with_context(|| format!("spawning setsid {argv0}"))?;
    if !status.success() {
        return Err(anyhow!("setsid failed to spawn"));
    }
    Ok(())
}

fn do_verify(name: &str, log_file: &Path) -> Result<bool> {
    // Wait up to 10s for the process to show up in pgrep.
    let pattern = format!("quickshell -c {}", name);
    let start = std::time::Instant::now();
    loop {
        let status = Command::new("pgrep")
            .args(["-f", &pattern])
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status()?;
        if status.code() == Some(0) {
            return Ok(true);
        }
        if start.elapsed().as_millis() > 10_000 {
            // Timeout — check if there's a log tail
            return Ok(false);
        }
        std::thread::sleep(std::time::Duration::from_millis(250));
    }
}

fn read_tail(log_file: &Path) -> Option<String> {
    let content = fs::read_to_string(log_file).ok()?;
    let lines: Vec<&str> = content.lines().collect();
    let start = lines.len().saturating_sub(20);
    Some(lines[start..].join("\n"))
}

// read_current imported from super::record above