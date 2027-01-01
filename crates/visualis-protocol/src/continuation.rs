//! Links join dashboard views. Each producer keeps an independent raw archive.
use super::{array, compatible_datasets, id, object};
use anyhow::{Result, ensure};
use serde_json::Value;
use std::collections::BTreeSet;

pub fn parent(def: &Value) -> Option<&str> {
    def["continuation"]["from"].as_str()
}

pub(super) fn validate(def: &Value) -> Result<()> {
    let Some(link) = def.get("continuation") else {
        return Ok(());
    };
    object(link, &["from"], &["elapsed"])?;
    ensure!(
        def["session"].is_object(),
        "a continuation requires a session"
    );
    ensure!(
        id(&link["from"])? != id(&def["experiment_id"])?,
        "self continuation"
    );
    let mut names = BTreeSet::new();
    if let Some(fields) = link.get("elapsed") {
        for field in array(fields)? {
            ensure!(names.insert(id(field)?), "duplicate elapsed field");
        }
    }
    check_clocks(&names, def, true)
}

fn check_clocks(names: &BTreeSet<&str>, def: &Value, required: bool) -> Result<()> {
    let mut matched = BTreeSet::new();
    for dataset in array(&def["datasets"])? {
        for dim in array(&dataset["dimensions"])? {
            let key = id(&dim["id"])?;
            if names.contains(key) {
                ensure!(
                    matches!(dim["type"].as_str(), Some("number" | "integer"))
                        && dim["unit"] == "s",
                    "elapsed fields must be numeric seconds"
                );
                matched.insert(key);
            }
        }
    }
    ensure!(
        !required || matched.len() == names.len(),
        "unknown elapsed field"
    );
    Ok(())
}

/// Test every ancestor, including datasets hidden by intervening layouts.
/// Session and work identity are constraints, never evidence of a link by themselves.
pub fn check_ancestor(child: &Value, ancestor: &Value) -> Result<()> {
    ensure!(
        child["experiment_id"] != ancestor["experiment_id"],
        "continuation cycle"
    );
    ensure!(
        ancestor["session"].is_object() && child["session"] == ancestor["session"],
        "continuation must preserve the entire session, including its group"
    );
    ensure!(
        child["run"]["work_id"] == ancestor["run"]["work_id"],
        "different work IDs"
    );
    compatible_datasets(child, ancestor)?;
    check_elapsed(child, ancestor)
}

pub(super) fn check_elapsed(linked: &Value, prior: &Value) -> Result<()> {
    if let Some(elapsed) = linked["continuation"]["elapsed"].as_array() {
        let names = elapsed.iter().map(id).collect::<Result<_>>()?;
        check_clocks(&names, prior, false)?;
    }
    Ok(())
}
