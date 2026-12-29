use std::sync::Arc;

use axum::{Json, extract::{Query, State}, http::HeaderMap, response::Response};
use chrono::{DateTime, NaiveDate, NaiveDateTime, Utc};
use futures_util::TryStreamExt;
use serde::Deserialize;
use serde_json::{Value, json};
use sha2::{Digest,Sha256};
use sqlx::types::Json as DbJson;
use uuid::Uuid;

use crate::{App, Claims, DENIED, Fault, INVALID, actor, capacity::{self, Room}, event::{AttendeeRole, Bounds, Details}, routes};

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct EventQuery { event_id: Uuid }

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct Preparation {
    event_id: Uuid,
    revision: i64,
    account_id: Uuid,
    address: String,
    method: Method,
}

#[derive(Deserialize)]
enum Method { REQUEST, CANCEL }

fn address(value: &str) -> bool {
    value.len() <= 254 && value.split_once('@').is_some_and(|(a,b)| {
        !a.is_empty() && !b.is_empty() && !b.contains('@')
            && value.bytes().all(|c| c.is_ascii_alphanumeric() || b".!#$%&'*+-/=?^_`{|}~@".contains(&c))
    })
}

fn component(details: &Details, id: Uuid, revision: i32, organizer: &str, attendee: &crate::event::Attendee,
             method: &str, now: DateTime<Utc>, recurrence: Option<String>) -> Result<Vec<String>, Fault> {
    let mut lines = vec!["BEGIN:VEVENT".into(),
        format!("UID:{id}@calendar.fuzzypeanut"),format!("DTSTAMP:{}",now.format("%Y%m%dT%H%M%SZ")),
        format!("SEQUENCE:{revision}"),format!("ORGANIZER:mailto:{organizer}"),
        format!("ATTENDEE;ROLE={};RSVP=TRUE:mailto:{}", match attendee.role {
            AttendeeRole::Required => "REQ-PARTICIPANT", AttendeeRole::Optional => "OPT-PARTICIPANT"
        }, attendee.email)];
    let master = recurrence.is_none();
    if let Some(id) = recurrence { lines.push(id); }
    if method == "REQUEST" {
        match details.time_bounds().map_err(|_| INVALID)? {
            Bounds::AllDay(start,end) => {
                lines.push(format!("DTSTART;VALUE=DATE:{}",start.format("%Y%m%d")));
                lines.push(format!("DTEND;VALUE=DATE:{}",end.format("%Y%m%d")));
            }
            Bounds::Timed(start,end) => {
                let (start_line, end_line) = details.ical_times(start, end)?;
                lines.extend([start_line,end_line]);
            }
        }
        if master && let Some(rule) = details.mail_rule()? { lines.push(format!("RRULE:{rule}")); }
    }
    let title = if method == "CANCEL" {
        "Cancelled event"
    } else if matches!(details.visibility, crate::event::Visibility::Default) {
        details.title()
    } else {
        "Private event"
    };
    lines.push(format!("SUMMARY:{}",crate::interchange::text(title)));
    if method == "CANCEL" { lines.push("STATUS:CANCELLED".into()); }
    lines.push("END:VEVENT".into());
    Ok(lines)
}

fn calendar(details: &Details, overrides: &[(NaiveDate,Option<DbJson<Details>>)], id: Uuid, revision: i32,
            organizer: &str, attendee: &crate::event::Attendee, method: &str, now: DateTime<Utc>) -> Result<String, Fault> {
    let mut lines = vec!["BEGIN:VCALENDAR".to_owned(),"VERSION:2.0".into(),
        "PRODID:-//FuzzyPeanut//Calendar//EN".into(),format!("METHOD:{method}")];
    let mut master = component(details,id,revision,organizer,attendee,method,now,None)?;
    let mut variations = Vec::new();
    if method == "REQUEST" {
        for (day, modification) in overrides {
            if let Some(modified) = modification {
                variations.extend(component(modified,id,revision,organizer,attendee,method,now,
                    Some(details.ical_recurrence(*day,"RECURRENCE-ID")?))?);
            } else {
                master.insert(master.len()-1,details.ical_recurrence(*day,"EXDATE")?);
            }
        }
    }
    lines.extend(master);
    lines.extend(variations);
    lines.push("END:VCALENDAR".into());
    let mut output = String::new();
    crate::interchange::write_lines(&mut output, lines);
    Ok(output)
}

pub(crate) async fn list(State(app): State<Arc<App>>, headers: HeaderMap, Query(q): Query<EventQuery>) -> Result<Response, Fault> {
    let who = actor(&app,&headers).await?;
    let (answer, slot) = app.capacity.measured(who.sub, |limit| {
        let (app, who, q) = (&app, &who, &q);
        Box::pin(async move { capacity::json(&stored(app, who, q, limit).await?, limit) })
    }).await?;
    Ok(capacity::json_response(answer, slot))
}

async fn stored(app: &App, who: &Claims, q: &EventQuery, limit: usize) -> Result<Value, Fault> {
    let mut room = Room::new(limit);
    let mut operations: Vec<Value> = Vec::new();
    // Each can hold a long calendar text, so they are read one at a time, and none once the room is used up.
    let keys: Vec<Uuid> = sqlx::query_scalar(
        "SELECT operation_id FROM calendar_mail_operations WHERE organization_id=$1 AND owner_id=$2 AND event_id=$3
         ORDER BY sequence DESC,recipient,method LIMIT 300",
    ).bind(&who.organization_id).bind(who.sub).bind(q.event_id).fetch_all(&app.db).await?;
    for key in keys {
        let operation: Option<Value> = sqlx::query_scalar(
            "SELECT request FROM calendar_mail_operations WHERE organization_id=$1 AND owner_id=$2 AND operation_id=$3",
        ).bind(&who.organization_id).bind(who.sub).bind(key).fetch_optional(&app.db).await?;
        // Its event was removed meanwhile.
        let Some(operation) = operation else { continue };
        room.take(text_length(&operation))?;
        operations.push(operation);
    }
    let organizer: Option<(Uuid,String,bool)> = sqlx::query_as(
        "SELECT account_id,address,cancelled FROM calendar_mail_organizers WHERE organization_id=$1 AND owner_id=$2 AND event_id=$3",
    ).bind(&who.organization_id).bind(who.sub).bind(q.event_id).fetch_optional(&app.db).await?;
    let mut db = app.db.acquire().await?;
    let mut rows = sqlx::query_as::<_, (String,String,String)>(
        "SELECT r.attendee,r.response,r.occurrence FROM calendar_email_responses r JOIN calendar_events e
          ON e.organization_id=r.organization_id AND e.owner_id=r.owner_id AND e.id=r.event_id
          AND e.revision=r.sequence
         WHERE r.organization_id=$1 AND r.owner_id=$2 AND r.event_id=$3 LIMIT $4",
    ).bind(&who.organization_id).bind(who.sub).bind(q.event_id).bind(limit as i64 / 512 + 1).fetch(&mut *db);
    let mut responses = Vec::new();
    while let Some((attendee,response,occurrence)) = rows.try_next().await? {
        // 512 for the names of the fields and the object around them.
        room.take(attendee.len() + response.len() + occurrence.len() + 512)?;
        responses.push(json!({"attendee":attendee,"response":response,"occurrence":occurrence,"provenance":"unverified-email"}));
    }
    Ok(json!({"operations":operations,"organizer":organizer.map(|(account_id,address,cancelled)|
        json!({"accountId":account_id,"address":address,"cancelled":cancelled})),
        "responses":responses}))
}

/// An operation is a small object around one long calendar text.
fn text_length(operation: &Value) -> usize {
    operation["calendar"].as_str().map_or(0, str::len) + 1024
}

pub(crate) async fn prepare(State(app): State<Arc<App>>, headers: HeaderMap, Json(input): Json<Preparation>) -> Result<Response, Fault> {
    let who = actor(&app,&headers).await?;
    let (answer, slot) = app.capacity.measured(who.sub, |limit| Box::pin(submit(&app, &who, &input, limit))).await?;
    Ok(capacity::json_response(answer, slot))
}

/// Nothing is stored unless the whole answer fits.
async fn submit(app: &App, who: &Claims, input: &Preparation, limit: usize) -> Result<Vec<u8>, Fault> {
    let mut room = Room::new(limit);
    let organizer = input.address.to_ascii_lowercase();
    if !address(&organizer) || input.account_id.is_nil() { return Err(INVALID); }
    let mut tx = app.db.begin().await?;
    let (revision, DbJson(details)): (i64,DbJson<Details>) = sqlx::query_as(
        "SELECT revision,details FROM calendar_events WHERE organization_id=$1 AND owner_id=$2 AND id=$3 FOR UPDATE",
    ).bind(&who.organization_id).bind(who.sub).bind(input.event_id).fetch_optional(&mut *tx).await?.ok_or(DENIED)?;
    crate::subscriptions::check_writable(&mut tx,&who.organization_id,who.sub,details.calendar_id).await?;
    if revision != input.revision { return Err(routes::STALE); }
    let sequence = i32::try_from(revision).map_err(|_| INVALID)?;
    sqlx::query("INSERT INTO calendar_mail_organizers (organization_id,owner_id,event_id,account_id,address)
                 VALUES ($1,$2,$3,$4,$5) ON CONFLICT DO NOTHING")
        .bind(&who.organization_id).bind(who.sub).bind(input.event_id).bind(input.account_id)
        .bind(&organizer).execute(&mut *tx).await?;
    let stored: (Uuid,String,bool) = sqlx::query_as(
        "SELECT account_id,address,cancelled FROM calendar_mail_organizers WHERE organization_id=$1 AND owner_id=$2 AND event_id=$3",
    ).bind(&who.organization_id).bind(who.sub).bind(input.event_id).fetch_one(&mut *tx).await?;
    if stored.0 != input.account_id || stored.1 != organizer { return Err(DENIED); }
    let method = match input.method { Method::REQUEST if !stored.2 => "REQUEST", Method::CANCEL => "CANCEL", _ => return Err(INVALID) };
    let prior: Vec<String> = sqlx::query_scalar(
        "SELECT DISTINCT recipient FROM calendar_mail_operations
         WHERE organization_id=$1 AND owner_id=$2 AND event_id=$3 AND method='REQUEST'
         LIMIT 301",
    ).bind(&who.organization_id).bind(who.sub).bind(input.event_id).fetch_all(&mut *tx).await?;
    if prior.len() > 300 { return Err(routes::RESULT_LIMIT); }
    let mut rows = sqlx::query_as::<_, (NaiveDate,Option<DbJson<Details>>)>(
        "SELECT occurrence_date,details FROM calendar_event_overrides
         WHERE organization_id=$1 AND owner_id=$2 AND event_id=$3 ORDER BY occurrence_date LIMIT 100",
    ).bind(&who.organization_id).bind(who.sub).bind(input.event_id).fetch(&mut *tx);
    let mut overrides = Vec::new();
    while let Some(row) = rows.try_next().await? {
        room.take(row.1.as_ref().map_or(0, |details| details.weight()))?;
        overrides.push(row);
    }
    drop(rows);
    if overrides.len() >= 100 { return Err(routes::RESULT_LIMIT); }
    let now = Utc::now();
    let mut recipients = std::collections::BTreeMap::new();
    for attendee in &details.attendees {
        let email = attendee.email.to_ascii_lowercase();
        if email == organizer { continue; }
        if !address(&email) { return Err(INVALID); }
        if method == "REQUEST" { recipients.insert(email, ("REQUEST", attendee.role.clone())); }
    }
    for email in prior {
        if method == "CANCEL" || !recipients.contains_key(&email) {
            recipients.insert(email, ("CANCEL", AttendeeRole::Required));
        }
    }
    if recipients.is_empty() { return Err(INVALID); }
    let mut operations = Vec::with_capacity(recipients.len());
    for (email,(method,role)) in recipients {
        let operation_id = Uuid::new_v4();
        let attendee = crate::event::Attendee { email:email.clone(), role, account_id:None };
        let payload = json!({"operationId":operation_id,"accountId":input.account_id,"method":method,
            "recipients":[email],"subject":if method=="CANCEL" {"Calendar cancellation"} else {"Calendar invitation"},
            "calendar":calendar(&details,&overrides,input.event_id,if method=="CANCEL" { sequence.checked_add(1).ok_or(INVALID)? } else { sequence },&organizer,&attendee,method,now)?});
        let stored: Value = sqlx::query_scalar(
            "INSERT INTO calendar_mail_operations (operation_id,organization_id,owner_id,event_id,sequence,recipient,method,request,stamped_at)
             VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9)
             ON CONFLICT (organization_id,owner_id,event_id,sequence,recipient,method) DO UPDATE SET request=calendar_mail_operations.request
             RETURNING request",
        ).bind(operation_id).bind(&who.organization_id).bind(who.sub).bind(input.event_id).bind(sequence)
         .bind(email).bind(method).bind(payload).bind(now).fetch_one(&mut *tx).await?;
        if stored["operationId"] == json!(operation_id) {
            let digest=Sha256::digest(serde_json::to_vec(&stored).map_err(|_| INVALID)?);
            sqlx::query(
                "INSERT INTO calendar_event_changes
                 (organization_id,owner_id,request_id,request_digest,event_id,revision,operation,resource_kind)
                 VALUES ($1,$2,$3,$4,$5,$6,'create','event.mail')",
            ).bind(&who.organization_id).bind(who.sub).bind(operation_id).bind(&digest[..])
             .bind(input.event_id).bind(revision).execute(&mut *tx).await?;
        }
        room.take(text_length(&stored))?;
        operations.push(stored);
    }
    if method == "CANCEL" {
        sqlx::query("UPDATE calendar_mail_organizers SET cancelled=true WHERE organization_id=$1 AND owner_id=$2 AND event_id=$3")
            .bind(&who.organization_id).bind(who.sub).bind(input.event_id).execute(&mut *tx).await?;
    }
    let answer = capacity::json(&json!({"operations":operations}), limit)?;
    tx.commit().await?;
    Ok(answer)
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct Page { after: String, next: String, items: Vec<MailReply> }

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct MailReply {
    cursor: String,
    account_id: Uuid,
    organizer: String,
    uid: String,
    recurrence_id: Option<Recurrence>,
    sequence: i32,
    dtstamp: String,
    attendee: String,
    partstat: String,
    received_at: DateTime<Utc>,
    assurance: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Recurrence { value: String, tzid: Option<String> }

fn position(value: &str) -> Result<i64, Fault> {
    value.parse::<i64>().ok().filter(|pos| *pos >= 0 && pos.to_string() == value).ok_or(INVALID)
}

pub(crate) async fn cursor(State(app): State<Arc<App>>,headers: HeaderMap) -> Result<Json<Value>,Fault> {
    let who=actor(&app,&headers).await?;
    let current: Option<i64>=sqlx::query_scalar("SELECT position FROM calendar_mail_cursors WHERE organization_id=$1 AND owner_id=$2")
        .bind(&who.organization_id).bind(who.sub).fetch_optional(&app.db).await?;
    Ok(Json(json!({"after":current.unwrap_or_default().to_string()})))
}

pub(crate) async fn replies(State(app): State<Arc<App>>,headers: HeaderMap,Json(page): Json<Page>) -> Result<Json<Value>,Fault> {
    let who=actor(&app,&headers).await?;
    if page.items.len()>100 { return Err(INVALID); }
    let after=position(&page.after)?;
    let next=position(&page.next)?;
    let mut last=after;
    for entry in &page.items {
        let current=position(&entry.cursor)?;
        if current<=last { return Err(INVALID); }
        last=current;
    }
    if last!=next { return Err(INVALID); }
    let mut tx=app.db.begin().await?;
    sqlx::query("INSERT INTO calendar_mail_cursors (organization_id,owner_id) VALUES ($1,$2) ON CONFLICT DO NOTHING")
        .bind(&who.organization_id).bind(who.sub).execute(&mut *tx).await?;
    let current: i64=sqlx::query_scalar("SELECT position FROM calendar_mail_cursors WHERE organization_id=$1 AND owner_id=$2 FOR UPDATE")
        .bind(&who.organization_id).bind(who.sub).fetch_one(&mut *tx).await?;
    if next<=current { return Ok(Json(json!({"after":current.to_string(),"applied":0}))); }
    if current!=after { return Err(routes::STALE); }
    let mut applied=0;
    for entry in page.items {
        let Some(id)=entry.uid.strip_suffix("@calendar.fuzzypeanut").and_then(|uid|Uuid::parse_str(uid).ok()) else { continue };
        let Ok(stamped)=NaiveDateTime::parse_from_str(&entry.dtstamp,"%Y%m%dT%H%M%SZ") else { continue };
        let stamped=stamped.and_utc();
        let response=match entry.partstat.as_str() { "ACCEPTED"=>"accepted", "DECLINED"=>"declined", "TENTATIVE"=>"tentative", _=>continue };
        if entry.assurance!="unverified-email" || stamped > entry.received_at + chrono::TimeDelta::minutes(5)
            || entry.received_at > Utc::now() + chrono::TimeDelta::minutes(5) { continue; }
        let email=entry.attendee.to_ascii_lowercase();
        let matching: Option<(DbJson<Details>, DateTime<Utc>)>=sqlx::query_as(
            "SELECT e.details,o.stamped_at FROM calendar_mail_organizers g
             JOIN calendar_events e ON e.organization_id=g.organization_id AND e.owner_id=g.owner_id AND e.id=g.event_id
             JOIN calendar_mail_operations o ON o.organization_id=g.organization_id AND o.owner_id=g.owner_id AND o.event_id=g.event_id
             WHERE g.organization_id=$1 AND g.owner_id=$2 AND g.event_id=$3 AND g.account_id=$4
             AND g.address=$5 AND NOT g.cancelled AND o.recipient=$6 AND o.method='REQUEST'
             AND o.sequence=$7 AND e.revision=$7 FOR UPDATE OF e",
        ).bind(&who.organization_id).bind(who.sub).bind(id).bind(entry.account_id)
         .bind(entry.organizer.to_ascii_lowercase()).bind(&email).bind(entry.sequence)
         .fetch_optional(&mut *tx).await?;
        let Some((DbJson(details),sent))=matching else { continue };
        if stamped.timestamp()<sent.timestamp() || !details.attendees.iter().any(|a|a.email.eq_ignore_ascii_case(&email)) { continue; }
        let occurrence=if let Some(recur)=entry.recurrence_id {
            let Some(day)=details.ical_occurrence_day(&recur.value) else { continue };
            if !details.recurrence_matches(day,&recur.value,recur.tzid.as_deref()) { continue; }
            let cancelled: bool=sqlx::query_scalar(
                "SELECT EXISTS(SELECT 1 FROM calendar_event_overrides WHERE organization_id=$1 AND owner_id=$2 AND event_id=$3
                AND occurrence_date=$4 AND details IS NULL)",
            ).bind(&who.organization_id).bind(who.sub).bind(id).bind(day).fetch_one(&mut *tx).await?;
            if cancelled { continue; }
            day.to_string()
        } else { String::new() };
        applied+=sqlx::query(
            "INSERT INTO calendar_email_responses (organization_id,owner_id,event_id,attendee,occurrence,sequence,stamped_at,response)
             VALUES ($1,$2,$3,$4,$5,$6,$7,$8)
             ON CONFLICT (organization_id,owner_id,event_id,attendee,occurrence) DO UPDATE
             SET sequence=EXCLUDED.sequence,stamped_at=EXCLUDED.stamped_at,response=EXCLUDED.response
             WHERE (calendar_email_responses.sequence,calendar_email_responses.stamped_at)<(EXCLUDED.sequence,EXCLUDED.stamped_at)",
        ).bind(&who.organization_id).bind(who.sub).bind(id).bind(email).bind(occurrence).bind(entry.sequence)
         .bind(stamped).bind(response).execute(&mut *tx).await?.rows_affected();
    }
    sqlx::query("UPDATE calendar_mail_cursors SET position=$3 WHERE organization_id=$1 AND owner_id=$2")
        .bind(&who.organization_id).bind(who.sub).bind(next).execute(&mut *tx).await?;
    tx.commit().await?;
    Ok(Json(json!({"after":next.to_string(),"applied":applied})))
}
