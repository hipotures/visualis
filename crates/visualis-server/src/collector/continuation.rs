//! Validate links under the same write transaction as the definition or sample.
use anyhow::{Context, Result, ensure};
use serde_json::Value;
use sqlx::SqliteConnection;
use std::collections::BTreeSet;
use visualis_protocol::continuation::{check_ancestor, parent};

pub(crate) async fn has_successor(
    db: &mut SqliteConnection,
    id: &str,
) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM definitions WHERE json_extract(payload,'$.continuation.from')=?)")
        .bind(id).fetch_one(db).await
}

pub(super) async fn check_link(
    db: &mut SqliteConnection,
    def: &Value,
    layouts: &[Value],
) -> Result<()> {
    let id = def["experiment_id"]
        .as_str()
        .context("missing experiment")?;
    // A later layout must use a new child ID once a run forms part of history.
    ensure!(
        !has_successor(db, id).await?,
        "predecessor definition is sealed"
    );
    let mut next = parent(def)
        .or_else(|| layouts.iter().find_map(parent))
        .map(str::to_owned);
    let mut seen = BTreeSet::new();
    while let Some(key) = next.take() {
        ensure!(seen.insert(key.clone()), "continuation cycle");
        let rows: Vec<String> = sqlx::query_scalar(
            "SELECT payload FROM definitions WHERE experiment_id=? ORDER BY version",
        )
        .bind(&key)
        .fetch_all(&mut *db)
        .await?;
        ensure!(!rows.is_empty(), "missing predecessor {key}");
        for raw in rows {
            let prior: Value = serde_json::from_str(&raw)?;
            check_ancestor(def, &prior)?;
            for other in layouts {
                check_ancestor(other, &prior)?;
            }
            next = parent(&prior).map(str::to_owned);
        }
        if seen.len() == 1 {
            let (end, status): (i64, Option<String>) = sqlx::query_as(
                "SELECT observed_ms,payload->>'status' FROM measurements
                 WHERE experiment_id=? ORDER BY observed_ms DESC,id DESC LIMIT 1",
            )
            .bind(&key)
            .fetch_optional(&mut *db)
            .await?
            .context("no predecessor measurements")?;
            ensure!(
                matches!(
                    status.as_deref(),
                    Some("completed" | "interrupted" | "failed")
                ),
                "predecessor {key} has not finished"
            );
            let first: Option<i64> = sqlx::query_scalar(
                "SELECT MIN(observed_ms) FROM measurements WHERE experiment_id=?",
            )
            .bind(id)
            .fetch_one(&mut *db)
            .await?;
            ensure!(first.is_none_or(|t| t >= end), "overlapping runs");
        }
    }
    Ok(())
}

pub(super) struct Bounds {
    start: Option<i64>,
    last: Option<(i64, String)>,
}

impl Bounds {
    pub fn contains(&self, time: i64, id: &str) -> bool {
        self.start.is_none_or(|start| time >= start)
            && self
                .last
                .as_ref()
                .is_none_or(|(end, key)| (time, id) <= (*end, key.as_str()))
    }
}

/// Permit delayed pages and retries without moving a sealed terminal sample.
pub(super) async fn time_bounds(db: &mut SqliteConnection, id: &str) -> Result<Bounds> {
    let start = sqlx::query_scalar(
        "SELECT h.latest FROM definitions d JOIN history h
          ON h.experiment_id=json_extract(d.payload,'$.continuation.from')
          WHERE d.experiment_id=? ORDER BY d.version DESC LIMIT 1",
    )
    .bind(id)
    .fetch_optional(&mut *db)
    .await?;
    let last = if has_successor(db, id).await? {
        Some(
            sqlx::query_as(
                "SELECT observed_ms,id FROM measurements WHERE experiment_id=?
                             ORDER BY observed_ms DESC,id DESC LIMIT 1",
            )
            .bind(id)
            .fetch_one(&mut *db)
            .await?,
        )
    } else {
        None
    };
    Ok(Bounds { start, last })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use sqlx::Connection;

    #[tokio::test]
    async fn forged_chains_and_late_pages() -> Result<()> {
        let mut db = SqliteConnection::connect("sqlite::memory:").await?;
        sqlx::raw_sql(
            "CREATE TABLE definitions(experiment_id TEXT,version INTEGER,payload TEXT);
             CREATE TABLE measurements(experiment_id TEXT,id TEXT,observed_ms INTEGER,payload TEXT);
             CREATE VIEW history AS SELECT experiment_id,max(observed_ms) AS latest FROM measurements GROUP BY experiment_id;"
        ).execute(&mut db).await?;
        let root = json!({"experiment_id":"x", "session":{"id":"a","group_id":"g"},
                          "datasets":[{"id":"d","dimensions":[{"id":"wall","type":"number","unit":"s"}]}]});
        let mut child = root.clone();
        child["experiment_id"] = json!("y");
        child["continuation"] = json!({"from":"x"});
        assert!(check_link(&mut db, &child, &[]).await.is_err());
        sqlx::query("INSERT INTO definitions VALUES('x',1,?)")
            .bind(root.to_string())
            .execute(&mut db)
            .await?;
        sqlx::query("INSERT INTO measurements VALUES('x','start',0,'{\"status\":\"running\"}')")
            .execute(&mut db)
            .await?;
        assert!(check_link(&mut db, &child, &[]).await.is_err());
        sqlx::query(
            "INSERT INTO measurements VALUES('x','stop',120000,'{\"status\":\"completed\"}')",
        )
        .execute(&mut db)
        .await?;
        check_link(&mut db, &child, &[]).await?;
        // The current layout hides an older declaration that conflicts with x.
        // Verify both possible arrival orders of the link and the older version.
        let mut retired = child.clone();
        retired.as_object_mut().unwrap().remove("continuation");
        retired["datasets"][0]["dimensions"][0]["unit"] = json!("ms");
        let mut linked = child.clone();
        linked["datasets"][0]["id"] = json!("other");
        check_link(&mut db, &linked, &[]).await?;
        assert!(
            check_link(&mut db, &linked, std::slice::from_ref(&retired))
                .await
                .is_err()
        );
        assert!(check_link(&mut db, &retired, &[linked]).await.is_err());
        let mut other = child.clone();
        other["session"]["id"] = json!("b");
        assert!(check_link(&mut db, &other, &[]).await.is_err());
        sqlx::query(
            "INSERT INTO measurements VALUES('y','start',119999,'{\"status\":\"running\"}')",
        )
        .execute(&mut db)
        .await?;
        assert!(check_link(&mut db, &child, &[]).await.is_err());
        sqlx::query("UPDATE measurements SET observed_ms=120000,payload='{\"status\":\"interrupted\"}' WHERE experiment_id='y'").execute(&mut db).await?;
        check_link(&mut db, &child, &[]).await?;
        sqlx::query("INSERT INTO definitions VALUES('y',1,?)")
            .bind(child.to_string())
            .execute(&mut db)
            .await?;
        let x = time_bounds(&mut db, "x").await?;
        let y = time_bounds(&mut db, "y").await?;
        assert!(x.contains(120000, "stop") && x.contains(59000, "late"));
        assert!(!x.contains(120001, "more") && !x.contains(120000, "z"));
        assert!(!y.contains(119999, "early") && y.contains(120000, "start"));
        assert!(has_successor(&mut db, "x").await?);
        assert!(check_link(&mut db, &root, &[]).await.is_err());
        let mut z = child.clone();
        z["experiment_id"] = json!("z");
        z["continuation"]["from"] = json!("y");
        check_link(&mut db, &z, &[]).await?;
        sqlx::query("UPDATE definitions SET payload=json_set(payload,'$.session.id','other') WHERE experiment_id='x'").execute(&mut db).await?;
        assert!(check_link(&mut db, &z, &[]).await.is_err());
        Ok(())
    }
}
