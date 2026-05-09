//! Atomic symlink install for rice config directories.

use std::fs;
use std::os::unix::fs::symlink;
use std::path::Path;

use anyhow::{Context, Result, anyhow};

use crate::catalog::RiceEntry;
use crate::paths::expand_config_path;

/// Create `symlink_dst` → `<clone>/<symlink_src>`. Creates parent dirs.
/// Overwrites stale rice-nix symlinks. Refuses to replace user-owned files.
pub fn create_symlink(
    clone_dir: &Path,
    entry: &RiceEntry,
    home: &Path,
    config_home: &Path,
) -> Result<()> {
    let src = clone_dir.join(&entry.symlink_src);
    let dst = expand_config_path(&entry.symlink_dst, home, config_home);
    let parent = dst.parent()
        .ok_or_else(|| anyhow!("{}: no parent dir", dst.display()))?;
    let file_name = dst.file_name()
        .ok_or_else(|| anyhow!("{}: no file name", dst.display()))?;

    fs::create_dir_all(parent)
        .with_context(|| format!("creating parent of {}", dst.display()))?;

    match fs::symlink_metadata(&dst) {
        Ok(md) if md.is_dir() => {
            return Err(anyhow!("{} exists as a directory — move or remove it first", dst.display()));
        }
        Ok(md) if !md.file_type().is_symlink() => {
            return Err(anyhow!("{} exists as a regular file", dst.display()));
        }
        Ok(_) => {} // stale symlink — replace atomically
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => return Err(e).with_context(|| format!("reading {dst}", dst.display())),
    }

    // Atomic-rename: write to sibling .rctmp, then rename over dst.
    let mut tmp_name = file_name.to_os_string();
    tmp_name.push(".rctmp");
    let tmp = parent.join(tmp_name);
    let _ = fs::remove_file(&tmp);
    symlink(&src, &tmp)
        .with_context(|| format!("symlink {tmp} -> {src}", tmp.display(), src.display()))?;
    fs::rename(&tmp, &dst).map_err(|e| {
        let _ = fs::remove_file(&tmp);
        anyhow!("renaming {tmp} -> {dst}: {e}", tmp.display(), dst.display())
    })?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mk_entry(src: &str, dst: &str) -> RiceEntry {
        RiceEntry {
            display_name: "X".into(),
            creator_name: "x".into(),
            repo: "https://x".into(),
            commit: "abc123".into(),
            symlink_src: src.into(),
            symlink_dst: dst.into(),
            packages: vec![],
            preview_packages: vec![],
            flake: None,
            activate_cmd: None,
        }
    }

    #[test]
    fn writes_symlink_into_config() {
        use tempfile::tempdir;
        let t = tempdir().unwrap();
        let home = t.path();
        let clone = home.join("clone");
        fs::create_dir_all(&clone).unwrap();
        create_symlink(&clone, &mk_entry(".", "~/.config/qs/x"), home, &home.join(".config")).unwrap();
        assert_eq!(fs::read_link(home.join(".config/qs/x")).unwrap(), clone);
    }

    #[test]
    fn overwrites_stale_symlink() {
        use tempfile::tempdir;
        let t = tempdir().unwrap();
        let home = t.path();
        let clone = home.join("clone");
        fs::create_dir_all(&clone).unwrap();
        fs::create_dir_all(home.join(".config/qs")).unwrap();
        symlink("/nonexistent", home.join(".config/qs/x")).unwrap();
        create_symlink(&clone, &mk_entry(".", "~/.config/qs/x"), home, &home.join(".config")).unwrap();
        assert_eq!(fs::read_link(home.join(".config/qs/x")).unwrap(), clone);
    }

    #[test]
    fn refuses_directory() {
        use tempfile::tempdir;
        let t = tempdir().unwrap();
        let home = t.path();
        let clone = home.join("clone");
        fs::create_dir_all(&clone).unwrap();
        let user_dir = home.join(".config/qs/x");
        fs::create_dir_all(&user_dir).unwrap();
        let err = create_symlink(&clone, &mk_entry(".", "~/.config/qs/x"), home, &home.join(".config")).unwrap_err();
        assert!(err.to_string().contains("directory"));
    }
}