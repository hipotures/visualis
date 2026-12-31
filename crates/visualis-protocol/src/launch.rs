//! Publish only a definition. Producers still own measurements and solver state.
use super::{
    check_layout,
    spool::{json_paths, read_document},
};
use anyhow::{Context, Result, ensure};
use clap::{Parser, ValueEnum};
use serde_json::{Value, json};
use std::{
    collections::BTreeSet,
    ffi::OsString,
    fs,
    io::Write,
    path::{Path, PathBuf},
    time::SystemTime,
};
use uuid::Uuid;
use visualis_protocol::{
    MAX_FILE_BYTES, compatible, continuation, id, valid_id, validate_definition, version,
};

#[derive(Clone, ValueEnum)]
enum Action {
    Start,
    Link,
}

#[derive(Parser)]
#[command(
    name = "visualis",
    bin_name = "visualis",
    about = "Publish a fresh definition or link an existing dashboard to a predecessor"
)]
struct Options {
    action: Action,
    /// Definition template for start, or the new experiment ID for link.
    input: String,
    /// Continue the specified ID, or the latest local run of the same work.
    #[arg(long, num_args=0..=1)]
    resume: Option<Option<String>>,
    /// Local elapsed time column in seconds. Repeat for multiple names.
    #[arg(long)]
    elapsed: Vec<String>,
    /// Stable problem and objective identity for automatic selection.
    #[arg(long)]
    work_id: Option<String>,
    /// Wall-time budget in seconds for the new run only.
    #[arg(long)]
    budget_s: Option<f64>,
    #[arg(long, env = "VISUALIS_SPOOL", hide_env_values = true)]
    spool: PathBuf,
}

fn history(root: &Path, key: &str) -> Result<Vec<Value>> {
    ensure!(valid_id(key), "invalid experiment ID");
    let base = root.join(key);
    ensure!(
        fs::symlink_metadata(&base)?.is_dir(),
        "expected experiment directory"
    );
    let mut defs = Vec::new();
    for file in json_paths(&base.join("definitions"))? {
        let v = read_document(&file)?;
        validate_definition(&v)?;
        check_layout(&file, &v, true, true)?;
        for old in &defs {
            compatible(old, &v)?;
        }
        defs.push(v);
    }
    ensure!(!defs.is_empty(), "missing definitions for {key}");
    Ok(defs)
}

fn created(root: &Path, key: &str) -> Result<SystemTime> {
    let paths = json_paths(&root.join(key).join("definitions"))?;
    Ok(fs::symlink_metadata(paths.first().context("missing initial definition")?)?.modified()?)
}

fn latest(root: &Path, d: &Value, before: SystemTime) -> Result<String> {
    ensure!(d["session"].is_object(), "bare --resume requires a session");
    let work = d["run"]["work_id"]
        .as_str()
        .context("bare --resume requires run.work_id or an explicit predecessor ID")?;
    let mut matches = Vec::new();
    for entry in fs::read_dir(root)? {
        let entry = entry?;
        let key = entry.file_name().to_string_lossy().into_owned();
        if !valid_id(&key) || key == d["experiment_id"] || !entry.file_type()?.is_dir() {
            continue;
        }
        let Ok(start) = created(root, &key) else {
            continue;
        };
        if start > before {
            continue;
        }
        let Ok(defs) = history(root, &key) else {
            continue;
        };
        let old = defs.last().unwrap();
        if old["run"]["work_id"] == work && old["session"] == d["session"] {
            matches.push((start, key));
        }
    }
    matches.sort_unstable();
    let (stamp, key) = matches
        .pop()
        .context("no earlier matching local experiment")?;
    ensure!(
        matches.last().is_none_or(|(other, _)| *other != stamp) && stamp < before,
        "ambiguous start times, specify --resume ID"
    );
    Ok(key)
}

fn write_once(path: &Path, def: &Value) -> Result<()> {
    let data = serde_json::to_vec(def)?;
    ensure!(data.len() <= MAX_FILE_BYTES, "oversized definition");
    let dir = path.parent().unwrap();
    let tmp = dir.join(format!(".{}.tmp", Uuid::new_v4()));
    let mut f = fs::File::create_new(&tmp)?;
    let result = (|| -> Result<()> {
        f.write_all(&data)?;
        f.sync_all()?;
        // A competing publisher must never replace a version.
        fs::hard_link(&tmp, path)?;
        Ok(())
    })();
    let _ = fs::remove_file(tmp);
    result?;
    fs::File::open(dir)?.sync_all()?;
    Ok(())
}

pub fn publish(args: impl Iterator<Item = OsString>) -> Result<()> {
    let opt = Options::parse_from(args);
    let root = &opt.spool;
    ensure!(
        opt.resume.is_some() || opt.elapsed.is_empty(),
        "--elapsed requires --resume"
    );
    let mut earlier = Vec::new();
    let (mut d, before) = match opt.action {
        Action::Start => {
            let mut d = read_document(Path::new(&opt.input))?;
            let obj = d.as_object_mut().context("definition must be an object")?;
            obj.remove("continuation");
            obj.insert("experiment_id".into(), json!(Uuid::new_v4().to_string()));
            obj.insert("version".into(), json!(1));
            ensure!(
                obj.get("run").is_none_or(Value::is_object),
                "invalid run metadata"
            );
            if let Some(work) = opt.work_id {
                d["run"]["work_id"] = json!(work);
            }
            if let Some(budget) = opt.budget_s {
                d["run"]["budget_s"] = json!(budget);
            }
            fs::create_dir_all(root)?;
            (d, SystemTime::now())
        }
        Action::Link => {
            ensure!(opt.resume.is_some(), "link requires --resume [ID]");
            ensure!(
                opt.work_id.is_none() && opt.budget_s.is_none(),
                "link cannot change run metadata"
            );
            earlier = history(root, &opt.input)?;
            let mut d = earlier.last().unwrap().clone();
            ensure!(
                continuation::parent(&d).is_none(),
                "experiment is already linked"
            );
            d["version"] = json!(version(&d["version"])? + 1);
            (d, created(root, &opt.input)?)
        }
    };
    validate_definition(&d)?;
    if let Some(request) = opt.resume {
        let key = match request {
            Some(key) => key,
            None => latest(root, &d, before)?,
        };
        let mut next = Some(key.clone());
        let mut seen = BTreeSet::new();
        d["continuation"] = json!({"from":key});
        if !opt.elapsed.is_empty() {
            d["continuation"]["elapsed"] = json!(opt.elapsed);
        }
        while let Some(parent) = next {
            ensure!(seen.insert(parent.clone()), "continuation cycle");
            let prior =
                history(root, &parent).with_context(|| format!("reading predecessor {parent}"))?;
            let prev = prior.last().unwrap();
            if seen.len() == 1 && earlier.is_empty() && d.get("session").is_none() {
                d["session"] = prev["session"].clone();
            }
            if seen.len() == 1 && opt.elapsed.is_empty() {
                let mut fields = BTreeSet::new();
                for dataset in d["datasets"].as_array().unwrap() {
                    for dim in dataset["dimensions"].as_array().unwrap() {
                        let name = id(&dim["id"])?;
                        let inherited = prev["continuation"]["elapsed"]
                            .as_array()
                            .is_some_and(|names| names.contains(&dim["id"]));
                        if inherited || (matches!(name, "wall" | "elapsed_s") && dim["unit"] == "s")
                        {
                            fields.insert(name);
                        }
                    }
                }
                if !fields.is_empty() {
                    let elapsed = json!(fields);
                    d["continuation"]["elapsed"] = elapsed;
                }
            }
            for ancestor in &prior {
                continuation::check_ancestor(&d, ancestor)?;
            }
            next = continuation::parent(prev).map(str::to_owned);
        }
        validate_definition(&d)?;
    }
    for old in &earlier {
        compatible(old, &d)?;
    }
    let key = id(&d["experiment_id"])?;
    let base = root.join(key);
    if earlier.is_empty() {
        fs::create_dir(&base)?;
        fs::create_dir(base.join("pending"))?;
        fs::create_dir(base.join("definitions"))?;
    }
    write_once(
        &base.join(format!("definitions/{:08}.json", version(&d["version"])?)),
        &d,
    )?;
    println!("{key}");
    Ok(())
}
