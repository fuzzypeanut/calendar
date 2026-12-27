use crate::{
    App, DENIED, Fault, INVALID, actor,
    settings::{self, Stored},
};
use axum::{Json, extract::State, http::HeaderMap};
use serde::{Deserialize, Serialize};
use std::sync::Arc;

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Preferences {
    start: i16,
    end: i16,
    show_time: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    inherited: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    locked: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    source: Option<fuzzypeanut_sdk::settings::Level>,
    /// No personal row exists, so the browser may still import a choice saved before the server stored them.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    unsaved: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct Change {
    start: i16,
    end: i16,
    show_time: bool,
    #[serde(default)]
    initialize: bool,
    #[serde(default)]
    inherit: bool,
    #[serde(default)]
    indicator_only: bool,
}

pub(crate) async fn get(
    State(app): State<Arc<App>>,
    headers: HeaderMap,
) -> Result<Json<Option<Preferences>>, Fault> {
    let who = actor(&app, &headers).await?;
    load(&app, &who).await.map(Json)
}

fn effective(top: &Stored, local: &Stored, own: &Stored) -> Result<Preferences, Fault> {
    let hours = settings::resolve(top, local, own);
    let (start, end) = match &hours {
        Some(layer) => settings::parse_hours(layer.value.as_str().ok_or(INVALID)?)?,
        None => (540, 1020),
    };
    let locked = top.locked || local.locked;
    let source = hours
        .filter(|v| v.source != fuzzypeanut_sdk::settings::Level::Personal)
        .map(|v| v.source);
    Ok(Preferences {
        start,
        end,
        locked,
        source,
        inherited: locked || own.work_start.is_none(),
        show_time: own.show_time.unwrap_or(true),
        unsaved: false,
    })
}

async fn load(app: &App, who: &crate::Claims) -> Result<Option<Preferences>, Fault> {
    let mut tx = app.db.begin().await?;
    let (top, local) = settings::policies(&mut tx, &who.organization_id, false).await?;
    let own = settings::member(&mut tx, &who.organization_id, who.sub, false).await?;
    if own.is_none() && top.work_start.is_none() && local.work_start.is_none() {
        return Ok(None);
    }
    let unsaved = own.is_none();
    let result = effective(&top, &local, &own.unwrap_or_default())?;
    Ok(Some(Preferences { unsaved, ..result }))
}

pub(crate) async fn save(
    State(app): State<Arc<App>>,
    headers: HeaderMap,
    body: Result<Json<Change>, axum::extract::rejection::JsonRejection>,
) -> Result<Json<Option<Preferences>>, Fault> {
    let who = actor(&app, &headers).await?;
    let Json(change) = body.map_err(|_| INVALID)?;
    if (change.initialize && change.inherit)
        || (change.indicator_only && (change.initialize || change.inherit))
        || !(0..change.end).contains(&change.start)
        || change.end > 1439
    {
        return Err(INVALID);
    }
    let mut tx = app.db.begin().await?;
    let (top, local) = settings::policies(&mut tx, &who.organization_id, false).await?;
    // Initialize imports old local storage only if no personal row existed, including a migrated revision zero.
    if change.initialize {
        let inserted = sqlx::query(
            "INSERT INTO calendar_scheduling_preferences (organization_id,actor_id)
            VALUES ($1,$2) ON CONFLICT DO NOTHING",
        )
        .bind(&who.organization_id)
        .bind(who.sub)
        .execute(&mut *tx)
        .await?;
        if inserted.rows_affected() == 0 {
            let own = settings::member(&mut tx, &who.organization_id, who.sub, false)
                .await?
                .ok_or(INVALID)?;
            return Ok(Json(Some(effective(&top, &local, &own)?)));
        }
    }
    let mut own = settings::member(&mut tx, &who.organization_id, who.sub, true)
        .await?
        .ok_or(INVALID)?;
    if !change.indicator_only {
        if top.locked || local.locked {
            return Err(DENIED);
        }
        own.work_start = (!change.inherit).then_some(change.start);
        own.work_end = (!change.inherit).then_some(change.end);
    }
    own.show_time = Some(change.show_time);
    settings::persist(&mut tx, &who, &mut own).await?;
    let result = effective(&top, &local, &own)?;
    tx.commit().await?;
    Ok(Json(Some(result)))
}
