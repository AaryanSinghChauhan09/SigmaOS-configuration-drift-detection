#![forbid(unsafe_code)]
// SPDX-License-Identifier: GPL-3.0-or-later
//! SigmaOS-configuration-drift-detection: real file-integrity drift
//! detection (aide/etckeeper-style).
//!
//! `snapshot` walks configured paths and records `sha256:size:mtime`
//! per file into a TSV manifest. `check` re-walks and reports
//! added/removed/changed entries. `diff` shows old-vs-new field
//! changes. Manifests live under XDG state
//! (`$SIGMAOS_DRIFT_DIR` override).
//!
//! Hashing uses the system `sha256sum(1)` (env `SIGMAOS_SHA256SUM`),
//! like aide's sha256 helper — no crypto deps.

use std::collections::BTreeMap;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::UNIX_EPOCH;

/// One file's recorded state.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    /// SHA-256 hex.
    pub sha256: String,
    /// Size bytes.
    pub size: u64,
    /// mtime secs.
    pub mtime: u64,
}

/// Manifest name → sorted path→entry map.
pub type Manifest = BTreeMap<String, Entry>;

/// Default state dir.
pub fn state_dir() -> PathBuf {
    if let Ok(d) = std::env::var("SIGMAOS_DRIFT_DIR") {
        return PathBuf::from(d);
    }
    std::env::var("XDG_STATE_HOME")
        .map(PathBuf::from)
        .or_else(|_| std::env::var("HOME").map(|h| PathBuf::from(h).join(".local/state")))
        .unwrap_or_else(|_| PathBuf::from("/tmp"))
        .join("sigmaos/config-drift")
}

/// Manifest file path (callers must `validate_name` first).
pub fn manifest_path(name: &str) -> PathBuf {
    state_dir().join(format!("{name}.tsv"))
}

fn sha256_bin() -> String {
    std::env::var("SIGMAOS_SHA256SUM").unwrap_or_else(|_| "sha256sum".to_string())
}

/// sha256 hex of a file via sha256sum(1).
pub fn hash_file(path: &Path) -> io::Result<String> {
    let out = Command::new(sha256_bin()).arg("--").arg(path).output()?;
    if !out.status.success() {
        return Err(io::Error::other(format!(
            "sha256sum failed for {}: {}",
            path.display(),
            String::from_utf8_lossy(&out.stderr).trim()
        )));
    }
    let text = String::from_utf8_lossy(&out.stdout);
    // "<hex>  <path>" or "<hex> *<path>"
    Ok(text.split_whitespace().next().unwrap_or("").to_string())
}

/// mtime secs since epoch.
pub fn mtime_secs(path: &Path) -> u64 {
    fs::metadata(path)
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// Recursively collect regular files under `root` → sorted relpaths.
/// Skips symlinks, hidden dirs named in `skip_dirs`.
pub fn collect_files(root: &Path, skip_dirs: &[String]) -> io::Result<Vec<(String, PathBuf)>> {
    let mut out = Vec::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let entries = match fs::read_dir(&dir) {
            Ok(e) => e,
            Err(e) => {
                return Err(io::Error::new(
                    e.kind(),
                    format!("cannot read {}: {e}", dir.display()),
                ));
            }
        };
        for e in entries.flatten() {
            let p = e.path();
            let Ok(ft) = e.file_type() else { continue };
            if ft.is_symlink() {
                continue;
            }
            if ft.is_dir() {
                let name = e.file_name().to_string_lossy().to_string();
                if skip_dirs.iter().any(|s| s == &name) {
                    continue;
                }
                stack.push(p);
            } else if ft.is_file() {
                let Ok(rel) = p.strip_prefix(root) else {
                    continue;
                };
                let rel = rel.to_string_lossy().replace('\\', "/");
                if !rel.contains('\t') && !rel.contains('\n') {
                    out.push((rel, p));
                }
            }
        }
    }
    out.sort();
    Ok(out)
}

/// Snapshot `root` into a manifest named `name`.
/// `prefix` is prepended to relpaths (e.g. "/etc").
pub fn snapshot(
    root: &Path,
    prefix: &str,
    name: &str,
    skip_dirs: &[String],
) -> io::Result<(Manifest, usize)> {
    validate_name(name)?;
    let files = collect_files(root, skip_dirs)?;
    let mut m = Manifest::new();
    let mut errors = 0usize;
    for (rel, path) in &files {
        let key = format!("{prefix}/{rel}");
        match (hash_file(path), fs::metadata(path)) {
            (Ok(h), Ok(md)) => {
                let mtime = md
                    .modified()
                    .ok()
                    .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                    .map(|d| d.as_secs())
                    .unwrap_or(0);
                m.insert(
                    key,
                    Entry {
                        sha256: h,
                        size: md.len(),
                        mtime,
                    },
                );
            }
            _ => errors += 1,
        }
    }
    save_manifest(name, &m)?;
    Ok((m, errors))
}

/// Validate manifest name (no traversal).
fn validate_name(name: &str) -> io::Result<()> {
    if name.is_empty()
        || name.contains('/')
        || name.contains('\\')
        || name.contains("..")
        || !name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_' || c == '.')
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("bad manifest name: {name:?}"),
        ));
    }
    Ok(())
}

/// Render manifest TSV: `P\t<path>` header? Keep simple:
/// lines `<path>\t<sha256>\t<size>\t<mtime>` sorted by path.
pub fn render_manifest(m: &Manifest) -> String {
    let mut s = String::new();
    for (path, e) in m {
        s.push_str(&format!(
            "{}\t{}\t{}\t{}\n",
            path, e.sha256, e.size, e.mtime
        ));
    }
    s
}

/// Parse manifest TSV.
pub fn parse_manifest(text: &str) -> io::Result<Manifest> {
    let mut m = Manifest::new();
    for (i, line) in text.lines().enumerate() {
        if line.is_empty() {
            continue;
        }
        let mut it = line.split('\t');
        let (Some(path), Some(sha), Some(size), Some(mtime)) =
            (it.next(), it.next(), it.next(), it.next())
        else {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!("bad manifest line {}", i + 1),
            ));
        };
        m.insert(
            path.to_string(),
            Entry {
                sha256: sha.to_string(),
                size: size.parse().unwrap_or(0),
                mtime: mtime.parse().unwrap_or(0),
            },
        );
    }
    Ok(m)
}

/// Save manifest atomically (tmp+rename).
pub fn save_manifest(name: &str, m: &Manifest) -> io::Result<()> {
    validate_name(name)?;
    let dir = state_dir();
    fs::create_dir_all(&dir)?;
    let path = manifest_path(name);
    let tmp = path.with_extension("tmp");
    fs::write(&tmp, render_manifest(m))?;
    fs::rename(&tmp, &path)
}

/// Load manifest by name.
pub fn load_manifest(name: &str) -> io::Result<Manifest> {
    validate_name(name)?;
    parse_manifest(&fs::read_to_string(manifest_path(name))?)
}

/// List manifest names (sorted).
pub fn list_manifests() -> io::Result<Vec<String>> {
    let mut names = Vec::new();
    let dir = state_dir();
    match fs::read_dir(&dir) {
        Ok(entries) => {
            for e in entries.flatten() {
                let p = e.path();
                if p.extension().is_some_and(|x| x == "tsv") {
                    if let Some(stem) = p.file_stem().and_then(|s| s.to_str()) {
                        names.push(stem.to_string());
                    }
                }
            }
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => {}
        Err(e) => return Err(e),
    }
    names.sort();
    Ok(names)
}

/// Delete manifest.
pub fn delete_manifest(name: &str) -> io::Result<()> {
    validate_name(name)?;
    match fs::remove_file(manifest_path(name)) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Err(io::Error::new(
            io::ErrorKind::NotFound,
            format!("no manifest {name}"),
        )),
        Err(e) => Err(e),
    }
}

/// What changed for one path.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Change {
    /// New path not in baseline.
    Added,
    /// Path missing now.
    Removed,
    /// Content/size/mtime differs.
    Changed {
        /// Old entry.
        old: Entry,
        /// New entry.
        new: Entry,
    },
}

/// Compare live scan of `root` (with same prefix/skip rules) against
/// `baseline` → map of path→Change. Returns (changes, scan_errors).
pub fn check(
    root: &Path,
    prefix: &str,
    baseline: &Manifest,
    skip_dirs: &[String],
) -> io::Result<(BTreeMap<String, Change>, usize)> {
    let files = collect_files(root, skip_dirs)?;
    let mut current = Manifest::new();
    let mut errors = 0usize;
    for (rel, path) in &files {
        let key = format!("{prefix}/{rel}");
        match (hash_file(path), fs::metadata(path)) {
            (Ok(h), Ok(md)) => {
                current.insert(
                    key.clone(),
                    Entry {
                        sha256: h,
                        size: md.len(),
                        mtime: mtime_secs(path),
                    },
                );
            }
            _ => errors += 1,
        }
    }
    // only consider baseline entries under this prefix — a manifest
    // may cover several roots, each checked separately
    let pfx = format!("{prefix}/");
    let scoped: Manifest = baseline
        .iter()
        .filter(|(k, _)| k.starts_with(&pfx))
        .map(|(k, v)| (k.clone(), v.clone()))
        .collect();

    let mut changes = BTreeMap::new();
    for (path, new) in &current {
        match scoped.get(path) {
            None => {
                changes.insert(path.clone(), Change::Added);
            }
            Some(old) if old != new => {
                changes.insert(
                    path.clone(),
                    Change::Changed {
                        old: old.clone(),
                        new: new.clone(),
                    },
                );
            }
            _ => {}
        }
    }
    for path in scoped.keys() {
        if !current.contains_key(path) {
            changes.insert(path.clone(), Change::Removed);
        }
    }
    Ok((changes, errors))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    static ENV_LOCK: Mutex<()> = Mutex::new(());

    fn fixture_env() -> (PathBuf, PathBuf) {
        let root = std::env::temp_dir().join(format!(
            "sigmaos-drift-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos()
        ));
        let cfg = root.join("cfg");
        let state = root.join("state");
        fs::create_dir_all(&cfg).unwrap();
        fs::create_dir_all(&state).unwrap();
        (cfg, state)
    }

    #[test]
    fn manifest_roundtrip() {
        let mut m = Manifest::new();
        m.insert(
            "/etc/hosts".into(),
            Entry {
                sha256: "ab".into(),
                size: 100,
                mtime: 123,
            },
        );
        let p = parse_manifest(&render_manifest(&m)).unwrap();
        assert_eq!(p, m);
    }

    #[test]
    fn name_validation() {
        assert!(validate_name("snap-1_2.3").is_ok());
        assert!(validate_name("../evil").is_err());
        assert!(validate_name("a/b").is_err());
        assert!(validate_name("").is_err());
    }

    #[test]
    fn snapshot_check_detects_drift() {
        let _g = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let (cfg, state) = fixture_env();
        std::env::set_var("SIGMAOS_DRIFT_DIR", &state);
        fs::write(cfg.join("a.conf"), "v1\n").unwrap();
        fs::create_dir_all(cfg.join("sub")).unwrap();
        fs::write(cfg.join("sub/b.conf"), "keep\n").unwrap();

        let (m, errs) = snapshot(&cfg, "/cfg", "base", &[]).unwrap();
        assert_eq!(errs, 0);
        assert_eq!(m.len(), 2);
        assert!(m.contains_key("/cfg/a.conf"));

        // no drift
        let (changes, _) = check(&cfg, "/cfg", &m, &[]).unwrap();
        assert!(changes.is_empty());

        // modify a.conf, delete sub/b.conf, add c.conf
        std::thread::sleep(std::time::Duration::from_millis(1100)); // mtime granularity
        fs::write(cfg.join("a.conf"), "v2-changed\n").unwrap();
        fs::remove_file(cfg.join("sub/b.conf")).unwrap();
        fs::write(cfg.join("c.conf"), "new\n").unwrap();

        let (changes, _) = check(&cfg, "/cfg", &m, &[]).unwrap();
        assert!(matches!(
            changes.get("/cfg/a.conf"),
            Some(Change::Changed { .. })
        ));
        assert_eq!(changes.get("/cfg/sub/b.conf"), Some(&Change::Removed));
        assert_eq!(changes.get("/cfg/c.conf"), Some(&Change::Added));

        // save/check roundtrip via manifest file
        save_manifest("snap2", &m).unwrap();
        assert_eq!(load_manifest("snap2").unwrap(), m);
        assert_eq!(
            list_manifests().unwrap(),
            vec!["base".to_string(), "snap2".to_string()]
        );
        delete_manifest("snap2").unwrap();
        assert_eq!(list_manifests().unwrap(), vec!["base".to_string()]);

        std::env::remove_var("SIGMAOS_DRIFT_DIR");
        let _ = fs::remove_dir_all(cfg.parent().unwrap());
    }

    #[test]
    fn skip_dirs_respected() {
        let root = std::env::temp_dir().join(format!("sigmaos-drift-skip-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(root.join("cache")).unwrap();
        fs::write(root.join("cache/x"), "junk").unwrap();
        fs::write(root.join("keep"), "yes").unwrap();
        let files = collect_files(&root, &["cache".to_string()]).unwrap();
        assert_eq!(files.len(), 1);
        assert!(files[0].0.ends_with("keep"));
        let _ = fs::remove_dir_all(&root);
    }
}
