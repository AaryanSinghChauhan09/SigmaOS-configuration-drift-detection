#![forbid(unsafe_code)]
//! SigmaOS-configuration-drift-detection — aide/etckeeper-style CLI.
//!
//! Commands:
//!   snapshot <root> <name> [--prefix P] [--skip DIR]...
//!   check <root> <name> [--prefix P] [--skip DIR]...
//!   show <name>                              dump manifest
//!   list                                   list manifests
//!   delete <name>
//!
//! Manifests: $SIGMAOS_DRIFT_DIR or
//! $XDG_STATE_HOME/sigmaos/config-drift/<name>.tsv.

use std::path::Path;
use std::process::ExitCode;

use configuration_drift_detection::{
    check, delete_manifest, list_manifests, load_manifest, snapshot, Change,
};

fn fail(msg: impl std::fmt::Display) -> ExitCode {
    eprintln!("sigmaos-drift: {msg}");
    ExitCode::from(1)
}

fn usage() -> ExitCode {
    eprintln!(
        "usage: sigmaos-drift <snapshot|check|show|list|delete> ...\n\
         \x20 snapshot <root> <name> [--prefix P] [--skip DIR]...\n\
         \x20 check <root> <name> [--prefix P] [--skip DIR]...\n\
         \x20 show <name>\n\
         \x20 list\n\
         \x20 delete <name>"
    );
    ExitCode::from(2)
}

fn flag_value(args: &[String], name: &str) -> Option<String> {
    args.iter()
        .position(|a| a == name)
        .and_then(|i| args.get(i + 1))
        .cloned()
}

fn skips(args: &[String]) -> Vec<String> {
    let mut out = Vec::new();
    let mut i = 0;
    while i < args.len() {
        if args[i] == "--skip" {
            if let Some(v) = args.get(i + 1) {
                out.push(v.clone());
                i += 2;
                continue;
            }
        }
        i += 1;
    }
    out
}

fn print_change(path: &str, c: &Change) {
    match c {
        Change::Added => println!("ADDED    {path}"),
        Change::Removed => println!("REMOVED  {path}"),
        Change::Changed { old, new } => println!(
            "CHANGED  {path}\t{} -> {} B\tsha {} -> {}",
            old.size,
            new.size,
            &old.sha256[..old.sha256.len().min(12)],
            &new.sha256[..new.sha256.len().min(12)]
        ),
    }
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let Some(cmd) = args.first() else {
        return usage();
    };
    match cmd.as_str() {
        "snapshot" => {
            let (Some(root), Some(name)) = (args.get(1), args.get(2)) else {
                return usage();
            };
            let prefix = flag_value(&args, "--prefix").unwrap_or_else(|| root.clone());
            let skip = skips(&args);
            let root_path = Path::new(root);
            if !root_path.is_dir() {
                return fail(format!("{root}: not a directory"));
            }
            match snapshot(root_path, &prefix, name, &skip) {
                Ok((m, errs)) => {
                    println!("{}: {} files recorded ({} errors)", name, m.len(), errs);
                    if errs > 0 {
                        return ExitCode::from(1);
                    }
                    ExitCode::SUCCESS
                }
                Err(e) => fail(format!("snapshot failed: {e}")),
            }
        }
        "check" => {
            let (Some(root), Some(name)) = (args.get(1), args.get(2)) else {
                return usage();
            };
            let prefix = flag_value(&args, "--prefix").unwrap_or_else(|| root.clone());
            let skip = skips(&args);
            let baseline = match load_manifest(name) {
                Ok(m) => m,
                Err(e) => return fail(format!("cannot load manifest {name}: {e}")),
            };
            match check(Path::new(root), &prefix, &baseline, &skip) {
                Ok((changes, errs)) => {
                    for (path, c) in &changes {
                        print_change(path, c);
                    }
                    println!(
                        "{}: {} changes ({} files hashed, {} errors)",
                        name,
                        changes.len(),
                        baseline.len(),
                        errs
                    );
                    if changes.is_empty() && errs == 0 {
                        ExitCode::SUCCESS
                    } else {
                        ExitCode::from(1)
                    }
                }
                Err(e) => fail(format!("check failed: {e}")),
            }
        }
        "show" => {
            let Some(name) = args.get(1) else {
                return usage();
            };
            match load_manifest(name) {
                Ok(m) => {
                    for (path, e) in &m {
                        println!("{path}\t{}\t{}\t{}", e.sha256, e.size, e.mtime);
                    }
                    println!("{} entries", m.len());
                    ExitCode::SUCCESS
                }
                Err(e) => fail(format!("cannot load {name}: {e}")),
            }
        }
        "list" => match list_manifests() {
            Ok(names) => {
                for n in names {
                    match load_manifest(&n) {
                        Ok(m) => println!("{n}\t{} entries", m.len()),
                        Err(_) => println!("{n}"),
                    }
                }
                ExitCode::SUCCESS
            }
            Err(e) => fail(format!("cannot list: {e}")),
        },
        "delete" => {
            let Some(name) = args.get(1) else {
                return usage();
            };
            match delete_manifest(name) {
                Ok(()) => {
                    println!("deleted {name}");
                    ExitCode::SUCCESS
                }
                Err(e) => fail(format!("delete failed: {e}")),
            }
        }
        _ => usage(),
    }
}
