use crate::{App, Fault, INVALID, actor};
use axum::{Json, extract::State, http::HeaderMap};
use serde::{Deserialize, Serialize};
use std::sync::Arc;

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Preferences {
    start: i16,
    end: i16,
    show_time: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct Change {
    start: i16,
    end: i16,
    show_time: bool,
    #[serde(default)]
    initialize: bool,
}

pub(crate) async fn get(
    State(app): State<Arc<App>>,
    headers: HeaderMap,
) -> Result<Json<Option<Preferences>>, Fault> {
    let who = actor(&app, &headers).await?;
    load(&app, &who).await.map(Json)
}

async fn load(app: &App, who: &crate::Claims) -> Result<Option<Preferences>, Fault> {
    let row = sqlx::query_as::<_, (i16, i16, bool)>(
        "SELECT work_start, work_end, show_time FROM calendar_scheduling_preferences
         WHERE organization_id = $1 AND actor_id = $2",
    )
    .bind(&who.organization_id)
    .bind(who.sub)
    .fetch_optional(&app.db)
    .await?;
    Ok(row.map(|(start, end, show_time)| Preferences {
        start,
        end,
        show_time,
    }))
}

pub(crate) async fn save(
    State(app): State<Arc<App>>,
    headers: HeaderMap,
    body: Result<Json<Change>, axum::extract::rejection::JsonRejection>,
) -> Result<Json<Option<Preferences>>, Fault> {
    let who = actor(&app, &headers).await?;
    let Json(change) = body.map_err(|_| INVALID)?;
    if !(0..change.end).contains(&change.start) || change.end > 1439 {
        return Err(INVALID);
    }
    sqlx::query(
        "INSERT INTO calendar_scheduling_preferences
         (organization_id, actor_id, work_start, work_end, show_time)
         VALUES ($1, $2, $3, $4, $5)
         ON CONFLICT (organization_id, actor_id) DO UPDATE
         SET work_start = excluded.work_start, work_end = excluded.work_end, show_time = excluded.show_time
         WHERE NOT $6",
    )
    .bind(&who.organization_id)
    .bind(who.sub)
    .bind(change.start)
    .bind(change.end)
    .bind(change.show_time)
    .bind(change.initialize)
    .execute(&app.db)
    .await?;
    load(&app, &who).await.map(Json)
}
