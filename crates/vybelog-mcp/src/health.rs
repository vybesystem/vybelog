//! `GET /health` — plain HTTP, deliberately not an MCP tool.
//!
//! A fourth tool would cost its name, description and schema in every session's
//! context on every request, permanently. A health check is read by
//! supervisors and shell scripts, not by models, so it is an HTTP route and
//! costs a model nothing.
//!
//! ## Readiness is in the body, not the status code
//!
//! A process that is *busy* and one that is *wedged* look identical from
//! outside: an agent can show "busy" for twelve hours while its transcript has
//! not moved.
//!
//! The lesson is that collapsing two different questions into one signal is how
//! a wedged process passes for a working one. So this endpoint keeps them
//! apart:
//!
//! * **Liveness** — that a `200` came back at all. The process is scheduled,
//!   the listener is accepting, the runtime is not deadlocked.
//! * **Readiness** — the JSON body. Whether Dolt answers and whether the schema
//!   is actually installed.
//!
//! A server that is up but pointed at an unmigrated database is exactly the
//! "busy for twelve hours" case: alive, answering, and useless. It reports
//! `"ready": false` with the reason, rather than hiding behind a status code
//! that a liveness probe would read as healthy.

use axum::Json;
use axum::extract::State;
use axum::http::StatusCode;
use serde_json::{Value, json};
use vybelog_graph::GraphStore;

/// Answer `GET /health`.
///
/// Always `200`; see the module docs for why the readiness verdict is in the
/// body instead.
pub async fn health(State(store): State<GraphStore>) -> (StatusCode, Json<Value>) {
    let body = match missing_views(&store).await {
        Ok(missing) if missing.is_empty() => json!({
            "live": true,
            "ready": true,
            "dolt": "connected",
            "schema": "present",
        }),
        Ok(missing) => json!({
            "live": true,
            "ready": false,
            "dolt": "connected",
            "schema": "missing",
            "missing": missing,
            "detail": format!(
                "the database is reachable but these views are absent: {}. The schema has not \
                 been applied, or was applied by an older build. Restart with --migrate.",
                missing.join(", ")
            ),
        }),
        Err(e) => {
            // Logged as well as returned: whoever is polling /health may be a
            // script that discards the body.
            tracing::warn!(error = %e, "readiness probe failed");
            json!({
                "live": true,
                "ready": false,
                "dolt": "unreachable",
                "detail": e.to_string(),
            })
        }
    };
    (StatusCode::OK, Json(body))
}

/// The views this build reads from that the database does not have, or an
/// error if Dolt cannot be reached.
///
/// Checks every view rather than one sentinel. Views are the read surface and
/// the part of the schema that grows between releases, so a database migrated
/// by an older build has the early views and lacks the new ones; a single
/// sentinel passes and the first read of a new view fails with "table not
/// found". Views are also only created after every table, so their presence
/// implies the tables'.
///
/// One indexed catalogue lookup, so a supervisor may poll it as often as it
/// likes without competing with real queries for the pool.
async fn missing_views(store: &GraphStore) -> Result<Vec<String>, sqlx::Error> {
    let expected = vybelog_graph::schema::view_names();
    let placeholders = vec!["?"; expected.len()].join(", ");
    let sql = format!(
        "SELECT CAST(table_name AS CHAR) FROM information_schema.tables \
          WHERE table_schema = DATABASE() AND table_name IN ({placeholders})"
    );
    let mut query = sqlx::query_scalar::<_, String>(&sql);
    for name in &expected {
        query = query.bind(name);
    }
    let present = query.fetch_all(store.pool()).await?;
    Ok(expected
        .into_iter()
        .filter(|name| !present.contains(name))
        .collect())
}
