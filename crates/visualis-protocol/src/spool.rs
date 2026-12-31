//! Read-only inspection of a spool while producers and the collector are active.
use super::check_layout;
use anyhow::{Context, Result, ensure};
use visualis_protocol::{
    MAX_FILE_BYTES, compatible, parse_json, valid_id, validate_definition, validate_measurement,
    version,
};
use serde_json::Value;
use std::{
    collections::BTreeMap,
    ffi::OsString,
    fs,
    io::{self, Read},
    path::{Path, PathBuf},
};

pub(super) fn json_paths(dir: &Path) -> Result<Vec<PathBuf>> {
    match fs::symlink_metadata(dir) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        result => ensure!(
            result?.is_dir(),
            "{} is not a regular directory",
            dir.display()
        ),
    }
    let mut paths = Vec::new();
    for entry in fs::read_dir(dir)? {
        let path = entry?.path();
        if path.extension().is_some_and(|ext| ext == "json") {
            paths.push(path);
        }
    }
    paths.sort();
    Ok(paths)
}

pub(super) fn read_document(path: &Path) -> Result<Value> {
    let metadata = fs::symlink_metadata(path)?;
    ensure!(
        metadata.is_file() && metadata.len() <= MAX_FILE_BYTES as u64,
        "invalid or oversized JSON file"
    );
    let mut bytes = Vec::new();
    fs::File::open(path)?
        .take(MAX_FILE_BYTES as u64 + 1)
        .read_to_end(&mut bytes)?;
    ensure!(bytes.len() <= MAX_FILE_BYTES, "oversized JSON file");
    Ok(parse_json(&bytes)?)
}

fn disappeared(error: &anyhow::Error) -> bool {
    error
        .downcast_ref::<io::Error>()
        .is_some_and(|e| e.kind() == io::ErrorKind::NotFound)
}

#[derive(Default)]
struct Queue {
    pending: usize,
    rejected: usize,
    oldest_seconds: u64,
    stale: usize,
}

fn inspect(experiment: &Path, max_age: Option<u64>) -> Result<Queue> {
    let mut queue = Queue::default();
    // Snapshot pending names first: producers publish their definitions before samples.
    let pending = json_paths(&experiment.join("pending"))?;
    let mut definitions = BTreeMap::new();
    for path in json_paths(&experiment.join("definitions"))? {
        let result = (|| -> Result<()> {
            let document = read_document(&path)?;
            validate_definition(&document)?;
            check_layout(&path, &document, true, true)?;
            let v = version(&document["version"])?;
            for previous in definitions.values() {
                compatible(previous, &document)?;
            }
            definitions.insert(v, document);
            Ok(())
        })();
        if let Err(e) = result {
            queue.rejected += 1;
            eprintln!("REJECTED {}: {e:#}", path.display());
        }
    }
    for path in pending {
        let metadata = match fs::symlink_metadata(&path) {
            Ok(metadata) => metadata,
            Err(e) if e.kind() == io::ErrorKind::NotFound => continue,
            Err(e) => {
                queue.pending += 1;
                queue.rejected += 1;
                eprintln!("REJECTED {}: {e}", path.display());
                continue;
            }
        };
        let age = metadata.modified()?.elapsed().unwrap_or_default().as_secs();
        let result = (|| -> Result<()> {
            let document = read_document(&path)?;
            check_layout(&path, &document, false, true)?;
            let v = version(&document["definition_version"])?;
            let definition = definitions
                .get(&v)
                .with_context(|| format!("missing or invalid definition version {v}"))?;
            validate_measurement(&document, definition)
        })();
        // A successful ACK may remove a file at any point in this scan.
        if matches!(&result, Err(e) if disappeared(e)) {
            continue;
        }
        queue.pending += 1;
        queue.oldest_seconds = queue.oldest_seconds.max(age);
        if max_age.is_some_and(|limit| age > limit) {
            queue.stale += 1;
        }
        if let Err(e) = result {
            queue.rejected += 1;
            eprintln!("REJECTED {}: {e:#}", path.display());
        }
    }
    Ok(queue)
}

pub fn status(mut args: impl Iterator<Item = OsString>) -> Result<()> {
    let root = PathBuf::from(args.next().context("missing spool root")?);
    ensure!(fs::metadata(&root)?.is_dir(), "invalid spool root");
    let mut experiment = None;
    let mut max_age = None;
    while let Some(arg) = args.next() {
        if arg == "--max-age" {
            let value = args.next().context("--max-age requires seconds")?;
            max_age = Some(value.to_str().context("invalid max age")?.parse::<u64>()?);
        } else {
            let id = arg.to_str().context("invalid experiment ID")?;
            ensure!(
                experiment.is_none() && valid_id(id),
                "expected one experiment ID or --max-age SECONDS"
            );
            experiment = Some(id.to_owned());
        }
    }
    let mut experiments = Vec::new();
    let mut total = Queue::default();
    if let Some(id) = &experiment {
        let dir = root.join(id);
        ensure!(
            fs::symlink_metadata(&dir)?.is_dir(),
            "invalid experiment directory"
        );
        experiments.push(dir);
    } else {
        for entry in fs::read_dir(&root)? {
            let entry = entry?;
            let kind = entry.file_type()?;
            if kind.is_symlink()
                || (kind.is_dir() && !entry.file_name().to_str().is_some_and(valid_id))
            {
                eprintln!(
                    "REJECTED {}: invalid experiment directory",
                    entry.path().display()
                );
                total.rejected += 1;
            } else if kind.is_dir() {
                experiments.push(entry.path());
            }
        }
    }
    experiments.sort();
    for path in experiments {
        let name = path.file_name().unwrap().to_string_lossy();
        let queue = match inspect(&path, max_age) {
            Ok(queue) => queue,
            Err(e) => {
                eprintln!("REJECTED {}: {e:#}", path.display());
                total.rejected += 1;
                continue;
            }
        };
        if experiment.is_none() && queue.pending == 0 && queue.rejected == 0 {
            continue;
        }
        println!(
            "{name}: pending={} rejected={} oldest={}s stale={}",
            queue.pending, queue.rejected, queue.oldest_seconds, queue.stale
        );
        total.pending += queue.pending;
        total.rejected += queue.rejected;
        total.oldest_seconds = total.oldest_seconds.max(queue.oldest_seconds);
        total.stale += queue.stale;
    }
    println!(
        "TOTAL pending={} rejected={} oldest={}s stale={}",
        total.pending, total.rejected, total.oldest_seconds, total.stale
    );
    ensure!(
        total.rejected == 0 && total.stale == 0,
        "spool has rejected or overdue files"
    );
    Ok(())
}
