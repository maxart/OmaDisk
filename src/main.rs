use omadisk::{
    disk,
    scan::{self, Progress, ROOT},
};
use std::path::PathBuf;
use std::process::ExitCode;

const HELP: &str = "OmaDisk — disk space map for Omarchy Linux

Usage
  omadisk [PATH…]                   Open the overview or scan folders
  omadisk scan PATH [--json]        Print a read-only disk report
  omadisk --help | --version

Options
  --apparent                         Count logical file lengths
  --clones                           Check full Btrfs and XFS file clones
  --top N                            Limit the report to N children (default 20)
  --json                             Machine-readable report

Scans include hidden files and skip symlink targets. Deletion is only
available through the graphical Collector, with a five-second stop timer.";

fn run() -> Result<(), String> {
    let mut args = std::env::args_os().skip(1).peekable();
    let cli = args.peek().is_some_and(|a| a == "scan");
    if cli {
        args.next();
    }
    let mut json = false;
    let mut apparent = false;
    let mut top: usize = 20;
    let mut progress = Progress::default();
    let mut paths = vec![];
    while let Some(arg) = args.next() {
        match arg.to_str() {
            Some("--version" | "-V") => {
                println!("omadisk {}", env!("CARGO_PKG_VERSION"));
                return Ok(());
            }
            Some("--help" | "-h") => {
                println!("{HELP}");
                return Ok(());
            }
            Some("--apparent") => apparent = true,
            Some("--json") if cli => json = true,
            Some("--clones") if cli => progress.look_for_clones = true,
            Some("--top") if cli => {
                top = args
                    .next()
                    .and_then(|s| s.to_str().and_then(|n| n.parse().ok()))
                    .ok_or("--top expects a non-negative integer")?;
            }
            Some("--") => {
                paths.extend(args.map(PathBuf::from));
                break;
            }
            Some(s) if s.starts_with('-') => {
                return Err(format!(
                    "Unknown option {}\n{HELP}",
                    disk::display_name(&arg)
                ));
            }
            _ => paths.push(PathBuf::from(arg)),
        }
    }
    if !cli {
        return omadisk::desktop::run(paths, apparent);
    }
    if paths.len() != 1 {
        return Err("Expected one directory. Try omadisk scan .".into());
    }
    if progress.look_for_clones && apparent {
        return Err("Use --clones with allocated sizes.".into());
    }
    let tree = scan::scan(&paths[0], apparent, &progress)
        .map_err(|e| format!("{} — {e}", disk::display_name(paths[0].as_os_str())))?;
    let root = tree.node(ROOT);
    let items = tree.children(ROOT).iter().copied().take(top);
    if json {
        let report = serde_json::json!({
            "path": tree.path.to_string_lossy(),
            "allocated": !tree.apparent,
            "bytes": root.bytes,
            "files": root.files,
            "entries": tree.count(),
            "index_bytes": tree.memory(),
            "elapsed_ms": tree.elapsed.as_millis(),
            "workers": scan::worker_count(),
            "skipped_mounts": tree.omitted_mounts,
            "issues": tree.issues,
            "hard_links_excluded": tree.hardlinks,
            "full_clones_excluded": tree.clones.as_ref().map(|c|c.owners.len()),
            "clone_bytes_excluded": tree.clones.as_ref().map(|c|c.bytes),
            "clone_checks_skipped": tree.clones.as_ref().map(|c|c.skipped),
            "hidden_bytes": tree.hidden(),
            "is_volume": tree.is_volume,
            "volume_total_bytes": tree.space.map(|s| s.total),
            "volume_used_bytes": tree.space.map(|s| s.used()),
            "volume_free_bytes": tree.space.map(|s| s.free),
            "available_bytes": tree.space.map(|s| s.available),
            "children": items.map(|i| serde_json::json!({
                "name": tree.label(i), "bytes": tree.node(i).bytes, "directory": tree.node(i).dir(),
                "incomplete": tree.node(i).incomplete()
            })).collect::<Vec<_>>()
        });
        println!("{report}");
    } else {
        println!(
            "{}   {}   {} entries   {:.3} s",
            disk::display_name(tree.path.as_os_str()),
            disk::size(root.bytes),
            disk::number(tree.count() as u64),
            tree.elapsed.as_secs_f64()
        );
        if tree.is_volume
            && let Some(space) = tree.space
        {
            println!(
                "Volume    {} used  ·  {} free  ·  {} available",
                disk::size(space.used()),
                disk::size(space.free),
                disk::size(space.available)
            );
            if tree.exceeds_volume_usage() {
                eprintln!(
                    "Indexed allocations exceed volume usage. Shared or compressed data can account for the difference."
                );
            }
        }
        if let Some(c) = &tree.clones {
            println!(
                "{} full clones · {} counted once · {} checks skipped",
                c.owners.len(),
                disk::size(c.bytes),
                c.skipped
            );
        } else if progress.look_for_clones {
            eprintln!("Clone accounting requires Btrfs or XFS.");
        }
        for i in items {
            let n = tree.node(i);
            println!(
                "{:>11}   {}{}{}",
                disk::size(n.bytes),
                tree.label(i),
                if n.dir() { "/" } else { "" },
                if n.incomplete() { " (partial)" } else { "" }
            );
        }
        if tree.issues > 0 || tree.omitted_mounts > 0 {
            eprintln!(
                "{} read errors, {} other mounts excluded",
                tree.issues, tree.omitted_mounts
            );
        }
    }
    Ok(())
}

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("omadisk: {e}");
            ExitCode::FAILURE
        }
    }
}
