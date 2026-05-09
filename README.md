# rice-nix

Rice manager for NixOS — browse community dotfiles rices, preview them live, and install with `nix profile`.

## Why

rice-cooker is Arch + Hyprland only. rice-nix is its NixOS spiritual successor.

- Installs packages via `nix profile install` instead of `paru/yay`
- No polkit, no AUR helpers, no pacman
- Symlinks dotfiles just like rice-cooker (the good part)
- Flake-aware: can launch `nix run <flake#output>` if the rice ships as a flake

## Build

```bash
# With flakes + Nix 2.18+:
nix build

# Or with cargo:
cargo build --release
```

## Catalog

Edit `catalog.yaml` to add your rice. Each entry needs:

```yaml
rices:
  my-rice:
    display_name: "My Rice"
    creator_name: "you"
    repo: "https://github.com/you/dotfiles"
    commit: "main"        # pinned git ref
    symlink_src: "."      # path inside clone → symlinked
    symlink_dst: "~/.config/quickshell/my-rice"
    packages:            # nixpkgs attribute paths
      - nixpkgs#hyprland
      - nixpkgs#waybar
    preview_packages:    # optional, for lighter preview
      - nixpkgs#fontconfig
    flake: "github:you/dotfiles#rice"   # optional, overrides launch
    activate_cmd: ["./activate.sh"]    # optional, custom launch
```

## CLI

```bash
rice-nix list                  # list available rices
rice-nix list --json           # JSON output
rice-nix preview <name>        # preview a rice live
rice-nix install <name>         # install and activate
rice-nix uninstall             # uninstall active rice
rice-nix status                 # show current rice
rice-nix init <name>            # scaffold a flake.nix for a rice
rice-nix --catalog ./my.yaml    # use alternate catalog
rice-nix --profile ~/.profiles/rice  # install to alternate nix profile
```

## Architecture

```
src/
├── main.rs        — CLI entry point (clap)
├── catalog.rs     — YAML catalog parsing + validation
├── events.rs      — NDJSON event protocol (Hello/Step/Success/Fail)
├── paths.rs       — XDG-based filesystem layout
├── nix.rs         — nix profile install/remove
└── install/
    ├── pipeline.rs  — install/preview/uninstall orchestration
    ├── record.rs    — install records (JSON, schema-versioned)
    └── symlink.rs   — atomic symlink installs
```

## Key design decisions

- **No polkit**: user-profile `nix profile` installs don't need root
- **Atomic records**: install record written before symlink, so uninstall can always roll back packages
- **No Hyprland assumption**: compositor-agnostic session check
- **Flakes-first**: `nix run <flake#output>` for fully-managed rices, symlinks for manual dotfiles
- **YAML catalog**: easier to hand-edit and diff than TOML for community contributions