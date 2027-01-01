//! File operations shared by the spool inspector, source and local publishers.
use crate::{MAX_FILE_BYTES, parse_json};
use anyhow::{Context, Result, ensure};
use serde_json::Value;
use std::{
    fs,
    io::{Read, Write},
    path::Path,
};
use uuid::Uuid;

/// Read a single bounded, regular definition or measurement from a trusted spool.
pub fn read_document(path: &Path) -> Result<Value> {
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

/// Atomically publish a validated document without replacing a concurrent writer.
pub fn publish_document(path: &Path, document: &Value) -> Result<()> {
    let data = serde_json::to_vec(document)?;
    ensure!(data.len() <= MAX_FILE_BYTES, "oversized JSON document");
    let dir = path.parent().context("missing parent directory")?;
    let tmp = dir.join(format!(".{}.tmp", Uuid::new_v4()));
    let mut file = fs::File::create_new(&tmp)?;
    let result = (|| -> std::io::Result<()> {
        file.write_all(&data)?;
        file.sync_all()?;
        fs::hard_link(&tmp, path)
    })();
    let _ = fs::remove_file(tmp);
    result.with_context(|| format!("publishing {}", path.display()))?;
    fs::File::open(dir)?.sync_all()?;
    Ok(())
}
