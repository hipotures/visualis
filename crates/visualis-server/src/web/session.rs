//! Compact session export from a single SQLite read snapshot. Keep row arrays
//! as validated JSON so a large distribution never expands into a tree of cells.
use super::{ApiError, App, Path, Response, State, StatusCode, bad, header, missing};
use axum::response::IntoResponse;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json, value::RawValue};
use std::collections::BTreeMap;
use tokio_stream::StreamExt;

const MAX_INPUT: usize = 64 * 1024 * 1024;
const MAX_OUTPUT: usize = 16 * 1024 * 1024;

fn too_large() -> ApiError {
    ApiError(
        StatusCode::PAYLOAD_TOO_LARGE,
        "Session summary exceeds the size limit; use individual experiment archives".into(),
    )
}

#[derive(Deserialize)]
struct Definition {
    version: u64,
    title: String,
    description: Option<String>,
    session: Value,
    datasets: Vec<Box<RawValue>>,
}

#[derive(Deserialize)]
struct Dataset {
    id: String,
    mode: String,
}

#[derive(Deserialize)]
struct Measurement {
    observed_at: String,
    measurement_id: String,
    status: Option<String>,
    datasets: BTreeMap<String, Box<RawValue>>,
}

#[derive(Serialize)]
struct Batch {
    observed_at: String,
    measurement_id: String,
    rows: Box<RawValue>,
}

#[derive(Serialize, Default)]
struct History {
    first_observation: Option<String>,
    last_observation: Option<String>,
    status: Option<String>,
    measurement_count: u64,
    snapshots: BTreeMap<String, Batch>,
    append: BTreeMap<String, Vec<Batch>>,
}

#[derive(Serialize)]
struct Experiment {
    id: String,
    title: String,
    description: Option<String>,
    definition_version: u64,
    session: Value,
    dataset_definitions: Vec<Box<RawValue>>,
    #[serde(flatten)]
    history: History,
}

#[derive(Serialize)]
struct Summary {
    schema_version: u8,
    kind: &'static str,
    session: Value,
    exported_at: String,
    coverage: Value,
    experiments: Vec<Experiment>,
}

fn read_input<T: serde::de::DeserializeOwned>(
    raw: &str,
    remaining: &mut usize,
) -> Result<T, ApiError> {
    *remaining = remaining.checked_sub(raw.len()).ok_or_else(too_large)?;
    Ok(serde_json::from_str(raw)?)
}

async fn experiment(
    db: &mut sqlx::SqliteConnection,
    id: String,
    input_left: &mut usize,
    output_left: &mut usize,
) -> Result<Experiment, ApiError> {
    let mut modes = BTreeMap::new();
    let mut datasets = Vec::new();
    let mut latest = None;
    {
        // Layouts may drop datasets. Declarations are immutable across versions,
        // so retain each ID once, in the latest layout's order first.
        let mut defs = sqlx::query_scalar::<_, String>(
            "SELECT payload FROM definitions WHERE experiment_id=? ORDER BY version DESC",
        )
        .bind(&id)
        .fetch(&mut *db);
        while let Some(raw) = defs.try_next().await? {
            let mut def: Definition = read_input(&raw, input_left)?;
            for schema in def.datasets.drain(..) {
                let dataset: Dataset = serde_json::from_str(schema.get())?;
                if let std::collections::btree_map::Entry::Vacant(slot) = modes.entry(dataset.id) {
                    slot.insert(dataset.mode);
                    *output_left = output_left
                        .checked_sub(schema.get().len())
                        .ok_or_else(too_large)?;
                    datasets.push(schema);
                }
            }
            latest.get_or_insert(def);
        }
    }
    let def = latest.ok_or_else(missing)?;
    let mut history = History::default();
    let mut rows = sqlx::query_scalar::<_, String>(
        "SELECT payload FROM measurements WHERE experiment_id=? ORDER BY observed_ms,id",
    )
    .bind(&id)
    .fetch(db);
    while let Some(raw) = rows.try_next().await? {
        let m: Measurement = read_input(&raw, input_left)?;
        history
            .first_observation
            .get_or_insert_with(|| m.observed_at.clone());
        history.measurement_count += 1;
        history.status = m.status;
        for (name, values) in m.datasets {
            let batch = Batch {
                observed_at: m.observed_at.clone(),
                measurement_id: m.measurement_id.clone(),
                rows: values,
            };
            match modes.get(&name).map(String::as_str) {
                Some("snapshot") => {
                    history.snapshots.insert(name, batch);
                }
                Some("append") => {
                    // Append data cannot shrink. Reject oversized histories during
                    // the scan, but only count replacement snapshots at the end.
                    let bytes = batch.rows.get().len()
                        + batch.measurement_id.len()
                        + batch.observed_at.len();
                    *output_left = output_left.checked_sub(bytes).ok_or_else(too_large)?;
                    history.append.entry(name).or_default().push(batch);
                }
                _ => return Err(bad("unknown stored dataset mode")),
            }
        }
        history.last_observation = Some(m.observed_at);
    }
    drop(rows);
    for batch in history.snapshots.values() {
        *output_left = output_left
            .checked_sub(batch.rows.get().len())
            .ok_or_else(too_large)?;
    }
    Ok(Experiment {
        id,
        title: def.title,
        description: def.description,
        definition_version: def.version,
        session: def.session,
        dataset_definitions: datasets,
        history,
    })
}

pub(super) async fn export(
    State(a): State<App>,
    Path(id): Path<String>,
) -> Result<Response, ApiError> {
    static SLOT: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(1);
    let slot = SLOT.try_acquire().map_err(|_| {
        ApiError(
            StatusCode::TOO_MANY_REQUESTS,
            "Another session summary is running".into(),
        )
    })?;
    if !visualis_protocol::valid_id(&id) {
        return Err(bad("invalid session ID"));
    }
    let mut tx = a.db.begin().await?;
    // Only collect bounded IDs up front. Each definition can be 1 MiB.
    let ids = sqlx::query_scalar::<_, String>(
        "SELECT DISTINCT experiment_id FROM definitions WHERE json_extract(payload,'$.session.id')=?
         ORDER BY experiment_id LIMIT 1001",
    )
    .bind(&id)
    .fetch_all(&mut *tx)
    .await?;
    if ids.len() > 1000 {
        return Err(too_large());
    }
    let mut input_left = MAX_INPUT;
    let mut output_left = MAX_OUTPUT;
    let mut experiments = Vec::with_capacity(ids.len());
    for eid in ids {
        experiments.push(experiment(&mut tx, eid, &mut input_left, &mut output_left).await?);
    }
    tx.commit().await?;
    let title = &experiments.first().ok_or_else(missing)?.session["title"];
    let summary = Summary {
        schema_version: 1,
        kind: "visualis-session-summary",
        session: json!({"id":id,"title":title}),
        exported_at: chrono::Utc::now().to_rfc3339(),
        coverage: json!({"append":"all collected batches","snapshots":"latest collected batch per dataset",
            "resources":"omitted","witnesses":"not included","planned_unregistered":"not included as experiments"}),
        experiments,
    };
    let body = serde_json::to_string(&summary)?;
    if body.len() > MAX_OUTPUT {
        return Err(too_large());
    }
    Ok((
        [
            (header::CONTENT_TYPE, "application/json".to_owned()),
            (
                header::CONTENT_DISPOSITION,
                format!("attachment; filename=\"{id}-summary.json\""),
            ),
            (header::CACHE_CONTROL, "no-store".to_owned()),
        ],
        axum::body::Bytes::from_owner(super::WindowBody(body, slot)),
    )
        .into_response())
}
