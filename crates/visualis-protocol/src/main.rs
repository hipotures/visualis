//! Offline semantic validation for producers and static archive maintainers.
mod spool;
mod launch;
use anyhow::{Context, Result, ensure};
use visualis_protocol::{
    MAX_FILE_BYTES, parse_json, validate_archive, validate_definition, validate_measurement,
};
use serde_json::Value;
use std::{
    env, fs,
    path::{Path, PathBuf},
};

fn check_layout(path: &Path, document: &Value, definition: bool, strict: bool) -> Result<()> {
    let path = std::path::absolute(path)?;
    let parent = path.parent().context("missing parent directory")?;
    let directory = parent.file_name().and_then(|name| name.to_str());
    // Standalone fixtures and unpublished temporary files have no spool identity.
    if !strict
        && !(matches!(directory, Some("definitions" | "pending"))
            && path.extension().is_some_and(|ext| ext == "json"))
    {
        return Ok(());
    }
    let (expected_directory, expected_file) = if definition {
        (
            "definitions",
            format!("{:08}.json", visualis_protocol::version(&document["version"])?),
        )
    } else {
        (
            "pending",
            format!("{}.json", visualis_protocol::id(&document["measurement_id"])?),
        )
    };
    let experiment = visualis_protocol::id(&document["experiment_id"])?;
    ensure!(
        directory == Some(expected_directory),
        "expected {expected_directory} directory"
    );
    ensure!(
        path.file_name().and_then(|name| name.to_str()) == Some(expected_file.as_str()),
        "filename mismatch: expected {expected_file}"
    );
    let experiment_dir = parent.parent().context("missing experiment directory")?;
    ensure!(
        fs::symlink_metadata(&path)?.is_file(),
        "expected a regular file"
    );
    ensure!(
        fs::symlink_metadata(parent)?.is_dir(),
        "expected a regular {expected_directory} directory"
    );
    ensure!(
        fs::symlink_metadata(experiment_dir)?.is_dir(),
        "expected a regular experiment directory"
    );
    let actual_experiment = experiment_dir.canonicalize()?;
    ensure!(
        actual_experiment.file_name().and_then(|name| name.to_str()) == Some(experiment),
        "experiment directory mismatch: expected {experiment}"
    );
    Ok(())
}

fn main() -> Result<()> {
    let mut args = env::args_os().skip(1).peekable();
    if args.peek().is_some_and(|arg| arg == "--publish-definition") {
        return launch::publish(args);
    }
    if args.peek().is_some_and(|arg| arg == "--spool-status") {
        args.next();
        return spool::status(args);
    }
    let strict = args.peek().is_some_and(|arg| arg == "--check-layout");
    if strict {
        args.next();
    }
    let mut paths = args.map(PathBuf::from);
    let path = paths
        .next()
        .context("usage: visualis-protocol [--check-layout] DEFINITION [MEASUREMENT ...] | ARCHIVE")?;
    let bytes = fs::read(&path).with_context(|| path.display().to_string())?;
    let first = parse_json(&bytes).with_context(|| path.display().to_string())?;
    if first.get("definitions").is_some() {
        ensure!(
            !strict,
            "--check-layout requires spool definitions and measurements"
        );
        ensure!(paths.next().is_none(), "pass one archive at a time");
        return validate_archive(&first);
    }
    ensure!(
        bytes.len() <= MAX_FILE_BYTES,
        "definition exceeds file limit"
    );
    validate_definition(&first).with_context(|| path.display().to_string())?;
    check_layout(&path, &first, true, strict).with_context(|| path.display().to_string())?;
    let mut seen = std::collections::BTreeSet::new();
    for path in paths {
        let bytes = fs::read(&path).with_context(|| path.display().to_string())?;
        ensure!(
            bytes.len() <= MAX_FILE_BYTES,
            "oversized measurement {}",
            path.display()
        );
        let measurement = parse_json(&bytes).with_context(|| path.display().to_string())?;
        validate_measurement(&measurement, &first).with_context(|| path.display().to_string())?;
        check_layout(&path, &measurement, false, strict)
            .with_context(|| path.display().to_string())?;
        ensure!(
            seen.insert(measurement["measurement_id"].as_str().unwrap().to_owned()),
            "duplicate measurement ID"
        );
    }
    Ok(())
}
