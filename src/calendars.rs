use std::sync::Arc;

use axum::{
    Json,
    extract::State,
    http::{HeaderMap, StatusCode},
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use uuid::Uuid;

use crate::{App, Fault, INVALID, actor};

#[derive(Deserialize, Serialize, sqlx::FromRow)]
#[serde(deny_unknown_fields)]
pub(crate) struct Calendar {
    id: Uuid,
    name: String,
    color: String,
}

#[derive(Serialize)]
pub(crate) struct VisibleCalendar {
    #[serde(flatten)]
    calendar: Calendar,
    access: crate::sharing::Access,
    #[serde(rename = "readOnly")]
    read_only: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    hidden: bool,
}

pub(crate) async fn list(
    State(app): State<Arc<App>>,
    headers: HeaderMap,
) -> Result<Json<Vec<VisibleCalendar>>, Fault> {
    let who = actor(&app, &headers).await?;
    let groups = crate::sharing::groups(&app, &who).await?;
    let mut tx = app.db.begin().await?;
    sqlx::query("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ READ ONLY").execute(&mut *tx).await?;
    let received = crate::sharing::received(&mut tx, &who, groups).await?;
    let hidden: std::collections::HashSet<Uuid> = received.hidden.iter().map(|grant| grant.calendar_id).collect();
    let access = received.shown.into_iter().chain(received.surplus).chain(received.hidden)
        .map(|grant| (grant.calendar_id, grant.access)).collect::<std::collections::HashMap<_,_>>();
    let calendars: Vec<Calendar> = sqlx::query_as(
        "SELECT id,name,color FROM calendars WHERE organization_id=$1 AND (owner_id=$2 OR id=ANY($3))
         ORDER BY name,id",
    ).bind(&who.organization_id).bind(who.sub).bind(access.keys().copied().collect::<Vec<_>>())
     .fetch_all(&mut *tx).await?;
    let readonly: std::collections::HashSet<Uuid> = sqlx::query_scalar(
        "SELECT calendar_id FROM calendar_subscriptions WHERE organization_id=$1 AND owner_id=$2",
    ).bind(&who.organization_id).bind(who.sub).fetch_all(&mut *tx).await?.into_iter().collect();
    tx.commit().await?;
    Ok(Json(calendars.into_iter().map(|calendar| {
        let level = access.get(&calendar.id).copied().unwrap_or(6);
        Ok(VisibleCalendar { read_only: readonly.contains(&calendar.id), hidden: hidden.contains(&calendar.id), calendar, access: crate::sharing::Access::from_value(level)? })
    }).collect::<Result<Vec<_>, Fault>>()?))
}

pub(crate) async fn create(
    State(app): State<Arc<App>>,
    headers: HeaderMap,
    body: axum::body::Bytes,
) -> Result<Json<Calendar>, Fault> {
    let who = actor(&app, &headers).await?;
    let Calendar { id, name, color } = serde_json::from_slice(&body).map_err(|_| INVALID)?;
    if headers.get_all("idempotency-key").iter().count() != 1
        || headers
            .get("idempotency-key")
            .and_then(|value| value.to_str().ok())
            .and_then(|value| Uuid::parse_str(value).ok())
            != Some(id)
    {
        return Err(INVALID);
    }
    let name = name.trim();
    if id.is_nil()
        || name.is_empty()
        || name.chars().count() > 80
        || name.contains('\0')
        || color.len() != 7
        || !color.starts_with('#')
        || !color.as_bytes()[1..]
            .iter()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(byte))
    {
        return Err(INVALID);
    }
    let mut tx = app.db.begin().await?;
    sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended($1,0))")
        .bind(format!("{}/{}", who.organization_id, who.sub))
        .execute(&mut *tx)
        .await?;
    let current = sqlx::query_as::<_, Calendar>(
        "SELECT id,name,color FROM calendars WHERE organization_id=$1 AND owner_id=$2 AND id=$3",
    )
    .bind(&who.organization_id)
    .bind(who.sub)
    .bind(id)
    .fetch_optional(&mut *tx)
    .await?;
    if let Some(current) = current {
        if current.name == name && current.color == color {
            return Ok(Json(current));
        }
        return Err(Fault(
            StatusCode::CONFLICT,
            "REQUEST_CONFLICT",
            "This calendar identifier was already used.",
        ));
    }
    let count: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM calendars WHERE organization_id=$1 AND owner_id=$2",
    )
    .bind(&who.organization_id)
    .bind(who.sub)
    .fetch_one(&mut *tx)
    .await?;
    if count >= 100 {
        return Err(Fault(
            StatusCode::CONFLICT,
            "CALENDAR_LIMIT",
            "An account can have up to 100 additional calendars.",
        ));
    }
    let created = sqlx::query_as(
        "INSERT INTO calendars (organization_id,owner_id,id,name,color)
         VALUES ($1,$2,$3,$4,$5) ON CONFLICT DO NOTHING RETURNING id,name,color",
    )
    .bind(&who.organization_id)
    .bind(who.sub)
    .bind(id)
    .bind(name)
    .bind(color)
    .fetch_optional(&mut *tx)
    .await?
    .ok_or(Fault(
        StatusCode::CONFLICT,
        "REQUEST_CONFLICT",
        "This calendar identifier was already used.",
    ))?;
    let claimed = sqlx::query(
        "INSERT INTO calendar_event_changes
             (organization_id,owner_id,request_id,request_digest,event_id,revision,operation,resource_kind)
         VALUES ($1,$2,$3,$4,$3,1,'create','calendar') ON CONFLICT DO NOTHING",
    ).bind(&who.organization_id).bind(who.sub).bind(id).bind(&Sha256::digest(&body)[..])
     .execute(&mut *tx).await?.rows_affected();
    if claimed == 0 {
        return Err(crate::routes::REPLAY);
    }
    tx.commit().await?;
    Ok(Json(created))
}
