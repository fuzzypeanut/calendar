use std::sync::Arc;

use axum::{Json, body::Bytes, extract::{Query, State}, http::HeaderMap};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use sqlx::types::Json as DbJson;
use uuid::Uuid;

use crate::{App, DENIED, Fault, INVALID, actor, capacity, event::Details, routes};

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct InboxQuery {
    event_id: Option<Uuid>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Invitation {
    event_id: Uuid,
    event_revision: i64,
    title: String,
    date: chrono::NaiveDate,
    role: crate::event::AttendeeRole,
    response: String,
}

pub(crate) async fn list(
    State(app): State<Arc<App>>,
    headers: HeaderMap,
    Query(query): Query<InboxQuery>,
) -> Result<Json<Value>, Fault> {
    let who = actor(&app, &headers).await?;
    if let Some(id) = query.event_id {
        let responses: Vec<(Uuid, String)> = sqlx::query_as(
            "SELECT attendee_id,response FROM calendar_invitation_responses r
             JOIN calendar_events e USING (organization_id,owner_id)
             WHERE e.organization_id=$1 AND e.owner_id=$2 AND e.id=$3 AND r.event_id=e.id
             AND r.event_revision=e.revision AND e.details->'attendees' @>
                 jsonb_build_array(jsonb_build_object('accountId',r.attendee_id))",
        ).bind(&who.organization_id).bind(who.sub).bind(id).fetch_all(&app.db).await?;
        return Ok(Json(json!({
            "responses": responses.into_iter().collect::<std::collections::BTreeMap<_,_>>(),
            "emailDelivery": "unavailable"
        })));
    }
    let _slot = app.capacity.enter(who.sub, capacity::Lane::Small).await?;
    let rows: Vec<(Uuid, i64, DbJson<Details>, String)> = sqlx::query_as(
        "SELECT e.id,e.revision,e.details || '{\"description\":\"\",\"location\":\"\"}',coalesce(r.response,'awaitingResponse') FROM calendar_events e
         LEFT JOIN calendar_invitation_responses r ON r.organization_id=e.organization_id AND r.owner_id=e.owner_id
             AND r.event_id=e.id AND r.attendee_id=$2 AND r.event_revision=e.revision
         WHERE e.organization_id=$1 AND e.owner_id<>$2 AND e.details ? 'attendees'
             AND e.details->'attendees' @> $3
         ORDER BY e.id LIMIT 101",
    ).bind(&who.organization_id).bind(who.sub)
    .bind(json!([{"accountId":who.sub}])).fetch_all(&app.db).await?;
    if rows.len() > 100 { return Err(routes::RESULT_LIMIT); }
    let invitations: Vec<_> = rows.into_iter().filter_map(|(event_id,event_revision,details,response)| {
        let attendee = details.attendees.iter().find(|entry| entry.account_id == Some(who.sub))?;
        Some(Invitation {event_id,event_revision,title:details.invitation_title(who.sub).into(),
            date:details.date(),role:attendee.role.clone(),response})
    }).collect();
    Ok(Json(json!(invitations)))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct Reply {
    event_id: Uuid,
    event_revision: i64,
    response: ReplyState,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
enum ReplyState { Accepted, Declined, Tentative }

pub(crate) async fn reply(
    State(app): State<Arc<App>>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Json<Value>, Fault> {
    let who = actor(&app, &headers).await?;
    let request = routes::request_id(&headers)?;
    let input: Reply = serde_json::from_slice(&body).map_err(|_| INVALID)?;
    let digest = Sha256::digest(&body);
    let response = match input.response {
        ReplyState::Accepted => "accepted",
        ReplyState::Declined => "declined",
        ReplyState::Tentative => "tentative",
    };
    let mut tx = app.db.begin().await?;
    let (owner, revision): (Uuid,i64) = sqlx::query_as(
        "SELECT owner_id,revision FROM calendar_events
         WHERE organization_id=$1 AND id=$2 AND owner_id<>$3 AND details->'attendees' @> $4 FOR UPDATE",
    ).bind(&who.organization_id).bind(input.event_id).bind(who.sub)
     .bind(json!([{"accountId":who.sub}])).fetch_optional(&mut *tx).await?.ok_or(DENIED)?;
    if revision != input.event_revision { return Err(routes::STALE); }
    let inserted = sqlx::query(
        "INSERT INTO calendar_event_changes
        (organization_id,owner_id,request_id,request_digest,event_id,revision,operation,resource_kind)
         VALUES ($1,$2,$3,$4,$5,$6,'update','event.invitation') ON CONFLICT DO NOTHING",
    ).bind(&who.organization_id).bind(who.sub).bind(request).bind(&digest[..])
     .bind(input.event_id).bind(revision).execute(&mut *tx).await?.rows_affected();
    if inserted == 0 {
        let previous: Vec<u8> = sqlx::query_scalar(
            "SELECT request_digest FROM calendar_event_changes WHERE organization_id=$1 AND owner_id=$2 AND request_id=$3",
        ).bind(&who.organization_id).bind(who.sub).bind(request).fetch_one(&mut *tx).await?;
        if previous != digest[..] { return Err(routes::REPLAY); }
        return Ok(Json(json!({"response":response})));
    }
    sqlx::query(
        "INSERT INTO calendar_invitation_responses
          (organization_id,owner_id,event_id,attendee_id,event_revision,response)
         VALUES ($1,$2,$3,$4,$5,$6) ON CONFLICT (organization_id,owner_id,event_id,attendee_id)
         DO UPDATE SET event_revision=EXCLUDED.event_revision,response=EXCLUDED.response",
    ).bind(&who.organization_id).bind(owner).bind(input.event_id).bind(who.sub)
     .bind(revision).bind(response).execute(&mut *tx).await?;
    tx.commit().await?;
    Ok(Json(json!({"response":response})))
}
