//! Operator labels live outside immutable definitions and exported archives.
use super::{Api, ApiError, App, Json, Path, State, bad, json};
use axum::http::{Method, StatusCode};

pub(super) async fn experiment(
    State(app): State<App>,
    Path((id, tag)): Path<(String, String)>,
    method: Method,
) -> Api {
    change(app, "experiment", id, tag, method).await
}

pub(super) async fn session(
    State(app): State<App>,
    Path((id, tag)): Path<(String, String)>,
    method: Method,
) -> Api {
    change(app, "session", id, tag, method).await
}

async fn change(app: App, kind: &str, id: String, tag: String, method: Method) -> Api {
    if !visualis_protocol::valid_id(&id) {
        return Err(bad("Invalid ID"));
    }
    let tag = tag.trim().to_ascii_lowercase();
    if tag.len() > 32 || !visualis_protocol::valid_id(&tag) {
        return Err(bad(
            "Use 1–32 letters (a–z), digits, underscores or hyphens",
        ));
    }
    // Serialize with deletion and concurrent edits. Each request changes one
    // label so another operator's unrelated additions cannot be overwritten.
    let mut tx = app.db.begin_with("BEGIN IMMEDIATE").await?;
    let lookup = match kind {
        "session" => {
            "SELECT EXISTS(SELECT 1 FROM definitions WHERE json_extract(payload,'$.session.id')=?)"
        }
        _ => "SELECT EXISTS(SELECT 1 FROM definitions WHERE experiment_id=?)",
    };
    if !sqlx::query_scalar::<_, bool>(lookup)
        .bind(&id)
        .fetch_one(&mut *tx)
        .await?
    {
        return Err(ApiError(StatusCode::NOT_FOUND, format!("Unknown {kind}")));
    }
    let sql = if method == Method::PUT {
        "INSERT OR IGNORE INTO record_tags(kind,record_id,tag) VALUES(?,?,?)"
    } else {
        "DELETE FROM record_tags WHERE kind=? AND record_id=? AND tag=?"
    };
    sqlx::query(sql)
        .bind(kind)
        .bind(&id)
        .bind(tag)
        .execute(&mut *tx)
        .await?;
    let tags = sqlx::query_scalar::<_, String>(
        "SELECT tag FROM record_tags WHERE kind=? AND record_id=? ORDER BY tag",
    )
    .bind(kind)
    .bind(&id)
    .fetch_all(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(Json(json!({"tags": tags})))
}
