use std::path::PathBuf;
use std::process::ExitCode;

use anyhow::Result;
use clap::{Parser, Subcommand};

use rice_nix::catalog::Catalog;
use rice_nix::events::EventWriter;
use rice_nix::install::{self, Flags};
use rice_nix::paths::Paths;

#[derive(Parser)]
#[command(name = "rice-nix", about = "Rice manager for NixOS — browse, preview, install dotfiles rices")]
struct Cli {
    /// Alternate catalog file (default: ./catalog.yaml in CWD).
    #[arg(long, global = true)]
    catalog: Option<PathBuf>,
    /// Nix profile to install into (default: ~/.nix-profile).
    #[arg(long, global = true)]
    profile: Option<PathBuf>,
    #[command(subcommand)]
    cmd: Cmd,
}

#[derive(Subcommand)]
enum Cmd {
    /// Browse available rices in a TUI (or list via --json).
    List {
        /// Output JSON list of rices.
        #[arg(long)]
        json: bool,
    },
    /// Preview a rice — apply it live, don't persist.
    Preview { name: String },
    /// Install a rice and activate it.
    Install { name: String },
    /// Uninstall the active rice and restore previous state.
    Uninstall { #[arg(long)] force: bool },
    /// Show current active rice info.
    Status,
    /// Generate a Nix flake for a rice (scaffolding).
    Init { name: String },
}

fn main() -> ExitCode {
    match run() {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => ExitCode::from(1),
        Err(e) => {
            eprintln!("rice-nix: {e:#}");
            ExitCode::from(1)
        }
    }
}

fn run() -> Result<bool> {
    let cli = Cli::parse();

    // Propagate profile to install pipeline via env.
    if let Some(ref p) = cli.profile {
        std::env::set_var("RICE_NIX_PROFILE", p.to_string_lossy().as_ref());
    }

    let paths = Paths::from_env()?;
    let cat_path = cli.catalog
        .or_else(|| find_default_catalog())
        .ok_or_else(|| anyhow::anyhow!("no catalog found — pass --catalog or add catalog.yaml to CWD"))?;

    let cat = Catalog::from_file(&cat_path)?;
    let stdout = std::io::stdout();
    let mut lock = stdout.lock();
    let mut events = EventWriter::new(&mut lock);

    match &cli.cmd {
        Cmd::List { json } => {
            let rows = install::list(&cat, &paths)?;
            if json {
                serde_json::to_writer_pretty(std::io::stdout(), &rows)?;
                println!();
            } else {
                for row in rows {
                    let installed = if row.installed { " [active]" } else { "" };
                    println!("{} — {}{}", row.name, row.display_name, installed);
                    println!("  by {}  |  {}", row.creator_name, row.repo);
                    println!();
                }
            }
            Ok(true)
        }
        Cmd::Preview { name } => install::run_preview(&cat, &paths, name, &mut events),
        Cmd::Install { name } => install::run_install(&cat, &paths, name, &mut events),
        Cmd::Uninstall { force } => install::run_uninstall(&paths, Flags { force: *force }, &mut events),
        Cmd::Status => {
            let row = install::status(&paths)?;
            serde_json::to_writer_pretty(std::io::stdout(), &row)?;
            println!();
            Ok(true)
        }
        Cmd::Init { name } => {
            let entry = cat.get(name)
                .ok_or_else(|| anyhow::anyhow!("{name}: not in catalog"))?;
            install::init_flake(&cat_path, name, entry)?;
            println!("Generated flake.nix for '{name}' — review and commit!");
            Ok(true)
        }
    }
}

fn find_default_catalog() -> Option<PathBuf> {
    let cwd = std::env::current_dir().ok()?;
    for name in ["catalog.yaml", "rices.yaml", "rices.yml"] {
        let p = cwd.join(name);
        if p.is_file() {
            return Some(p);
        }
    }
    None
}