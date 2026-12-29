//! Organization resources are independent of shared, imported and CalDAV events.
mod schedule;

use axum::{
    Json,
    body::Bytes,
    extract::{Query, State, rejection::QueryRejection},
    http::{HeaderMap, StatusCode},
};
use chrono::{DateTime, TimeDelta, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use sqlx::{PgConnection, types::Json as DbJson};
use std::sync::Arc;
use uuid::Uuid;

use crate::{
    App, Claims, Fault, INVALID, actor, route_actor,
    routes::{REPLAY, RESULT_LIMIT, request_id},
};
use schedule::{Schedule, Slot};

const STALE: Fault = Fault(
    StatusCode::PRECONDITION_FAILED,
    "STALE_RESERVATION",
    "The resource or reservation changed. Refresh and try again.",
);
const POLICY: Fault = Fault(
    StatusCode::UNPROCESSABLE_ENTITY,
    "BOOKING_POLICY",
    "Choose a future slot within the resource’s duration, booking window and repeat limits.",
);
const BUSY: Fault = Fault(
    StatusCode::CONFLICT,
    "RESOURCE_BUSY",
    "This resource is already booked for at least one of those times.",
);
const BOOKING_LIMIT: Fault = Fault(
    StatusCode::CONFLICT,
    "BOOKING_LIMIT",
    "You have 500 upcoming reservations. Cancel one that you no longer need.",
);
const HIDDEN: Fault = Fault(
    StatusCode::NOT_FOUND,
    "RESOURCE_UNAVAILABLE",
    "This resource is unavailable.",
);

async fn manager(app: &App, headers: &HeaderMap) -> Result<Claims, Fault> {
    // A parent route proof must never stand in for an unapproved optional route.
    route_actor(
        app,
        headers,
        false,
        "org.fuzzypeanut.calendar.administer",
        "administration",
    )
    .await
}

#[derive(sqlx::FromRow, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Resource {
    id: Uuid,
    revision: i64,
    name: String,
    kind: String,
    open: bool,
    max_minutes: i16,
    advance_days: i16,
    max_occurrences: i16,
}

async fn resources(
    app: &App,
    who: Claims,
    include_closed: bool,
) -> Result<Json<Vec<Resource>>, Fault> {
    let rows = sqlx::query_as(
        "SELECT id, revision, name, kind, open, max_minutes, advance_days, max_occurrences
         FROM calendar_resources WHERE organization_id=$1 AND (open OR $2)
         ORDER BY lower(name), id LIMIT 501",
    )
    .bind(who.organization_id)
    .bind(include_closed)
    .fetch_all(&app.db)
    .await?;
    if rows.len() > 500 {
        return Err(RESULT_LIMIT);
    }
    Ok(Json(rows))
}

pub(crate) async fn discover(
    State(app): State<Arc<App>>,
    headers: HeaderMap,
) -> Result<Json<Vec<Resource>>, Fault> {
    resources(&app, actor(&app, &headers).await?, false).await
}

pub(crate) async fn catalog(
    State(app): State<Arc<App>>,
    headers: HeaderMap,
) -> Result<Json<Vec<Resource>>, Fault> {
    resources(&app, manager(&app, &headers).await?, true).await
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct ResourceInput {
    name: String,
    kind: String,
    open: bool,
    max_minutes: i16,
    advance_days: i16,
    max_occurrences: i16,
}

#[derive(Deserialize)]
#[serde(tag = "operation", rename_all = "camelCase", deny_unknown_fields)]
enum Management {
    Create {
        resource: ResourceInput,
    },
    Update {
        id: Uuid,
        revision: i64,
        resource: ResourceInput,
    },
}

fn next_revision(headers: &HeaderMap, revision: i64) -> Result<i64, Fault> {
    let mut matches = headers.get_all("if-match").iter();
    if revision < 0 {
        return Err(INVALID);
    }
    if revision == 0 {
        return if matches.next().is_none() {
            Ok(1)
        } else {
            Err(INVALID)
        };
    }
    let value = matches.next().ok_or(Fault(
        StatusCode::PRECONDITION_REQUIRED,
        "REVISION_REQUIRED",
        "Send the current revision with this change.",
    ))?;
    if value.as_bytes() != format!("\"{revision}\"").as_bytes() || matches.next().is_some() {
        return Err(INVALID);
    }
    revision.checked_add(1).ok_or(INVALID)
}

// The audit outbox also serializes retries. Domain separation prevents an identical
// request body on another route from replaying a booking or resource result.
struct Change<'a> {
    kind: &'a str,
    operation: &'a str,
    id: Uuid,
    revision: i64,
}

impl Change<'_> {
    async fn claim(
        &self,
        db: &mut PgConnection,
        who: &Claims,
        headers: &HeaderMap,
        body: &[u8],
    ) -> Result<Option<Json<Value>>, Fault> {
        let key = request_id(headers)?;
        let digest = Sha256::new()
            .chain_update(self.kind)
            .chain_update([0])
            .chain_update(body)
            .finalize();
        sqlx::query("SET LOCAL lock_timeout = '2s'")
            .execute(&mut *db)
            .await?;
        let count = sqlx::query(
            "INSERT INTO calendar_event_changes
                (organization_id, owner_id, request_id, request_digest, event_id, revision, operation, resource_kind)
             VALUES ($1,$2,$3,$4,$5,$6,$7,$8) ON CONFLICT DO NOTHING"
        ).bind(&who.organization_id).bind(who.sub).bind(key).bind(&digest[..])
            .bind(self.id).bind(self.revision).bind(self.operation).bind(self.kind)
            .execute(&mut *db).await?.rows_affected();
        if count == 1 {
            return Ok(None);
        }
        let (original, id, revision): (Vec<u8>, Uuid, i64) = sqlx::query_as(
            "SELECT request_digest, event_id, revision FROM calendar_event_changes
             WHERE organization_id=$1 AND owner_id=$2 AND request_id=$3",
        )
        .bind(&who.organization_id)
        .bind(who.sub)
        .bind(key)
        .fetch_one(db)
        .await?;
        if original != digest[..] {
            return Err(REPLAY);
        }
        Ok(Some(Json(json!({"id":id, "revision":revision}))))
    }

    fn result(&self) -> Json<Value> {
        Json(json!({"id":self.id, "revision":self.revision}))
    }
}

pub(crate) async fn manage(
    State(app): State<Arc<App>>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Json<Value>, Fault> {
    let who = manager(&app, &headers).await?;
    let input: Management = serde_json::from_slice(&body).map_err(|_| INVALID)?;
    let (id, previous, item) = match input {
        Management::Create { resource } => (Uuid::new_v4(), 0, resource),
        Management::Update {
            id,
            revision,
            resource,
        } if revision > 0 => (id, revision, resource),
        _ => return Err(INVALID),
    };
    let name = item.name.trim();
    if !(1..=100).contains(&name.chars().count())
        || name.chars().any(char::is_control)
        || !matches!(item.kind.as_str(), "room" | "equipment")
        || !(1..=1440).contains(&item.max_minutes)
        || !(1..=366).contains(&item.advance_days)
        || !(1..=52).contains(&item.max_occurrences)
    {
        return Err(INVALID);
    }
    let change = Change {
        kind: "resource",
        operation: if previous == 0 { "create" } else { "update" },
        id,
        revision: next_revision(&headers, previous)?,
    };
    let mut tx = app.db.begin().await?;
    if let Some(replay) = change.claim(&mut tx, &who, &headers, &body).await? {
        return Ok(replay);
    }
    let statement = if previous == 0 {
        // Keep the directory bounded even when two managers add the last resource.
        sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended($1, 57))")
            .bind(&who.organization_id)
            .execute(&mut *tx)
            .await?;
        let full: bool = sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM calendar_resources
            WHERE organization_id=$1 OFFSET 499)",
        )
        .bind(&who.organization_id)
        .fetch_one(&mut *tx)
        .await?;
        if full {
            return Err(Fault(
                StatusCode::CONFLICT,
                "RESOURCE_LIMIT",
                "The resource directory is full.",
            ));
        }
        "INSERT INTO calendar_resources
            (organization_id,id,name,kind,open,max_minutes,advance_days,max_occurrences,revision)
         VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9)"
    } else {
        "UPDATE calendar_resources SET name=$3, kind=$4, open=$5, max_minutes=$6,
            advance_days=$7, max_occurrences=$8, revision=$9
         WHERE organization_id=$1 AND id=$2 AND revision=$9::bigint - 1"
    };
    let result = sqlx::query(statement)
        .bind(&who.organization_id)
        .bind(id)
        .bind(name)
        .bind(item.kind)
        .bind(item.open)
        .bind(item.max_minutes)
        .bind(item.advance_days)
        .bind(item.max_occurrences)
        .bind(change.revision)
        .execute(&mut *tx)
        .await;
    match result {
        Err(sqlx::Error::Database(e)) if e.constraint() == Some("calendar_resource_names") => {
            return Err(Fault(
                StatusCode::CONFLICT,
                "RESOURCE_NAME_TAKEN",
                "Choose a different resource name.",
            ));
        }
        Err(error) => return Err(error.into()),
        Ok(row) if row.rows_affected() != 1 => return Err(STALE),
        _ => (),
    }
    manager(&app, &headers).await?;
    tx.commit().await?;
    Ok(change.result())
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub(crate) struct Availability {
    resource_id: Uuid,
    start: DateTime<Utc>,
    end: DateTime<Utc>,
}

pub(crate) async fn availability(
    State(app): State<Arc<App>>,
    headers: HeaderMap,
    query: Result<Query<Availability>, QueryRejection>,
) -> Result<Json<Vec<Slot>>, Fault> {
    let who = actor(&app, &headers).await?;
    let Query(range) = query.map_err(|_| INVALID)?;
    let now = Utc::now();
    if range.end <= range.start
        || range.end - range.start > TimeDelta::days(31)
        || range.start < now - TimeDelta::days(1)
        || range.end > now + TimeDelta::days(367)
    {
        return Err(INVALID);
    }
    // Read the publication policy and slots from the same committed snapshot.
    // A writer can be waiting for Authorization while it holds the resource lock.
    let mut tx = app.db.begin().await?;
    sqlx::query("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ READ ONLY")
        .execute(&mut *tx)
        .await?;
    sqlx::query("SELECT 1 FROM calendar_resources WHERE organization_id=$1 AND id=$2 AND open")
        .bind(&who.organization_id)
        .bind(range.resource_id)
        .fetch_optional(&mut *tx)
        .await?
        .ok_or(HIDDEN)?;
    let rows: Vec<Slot> = sqlx::query_as(
        "SELECT greatest(starts_at,$3) AS start, least(ends_at,$4) AS \"end\"
         FROM calendar_booking_slots WHERE organization_id=$1 AND resource_id=$2
            AND starts_at > $3::timestamptz - interval '24 hours' AND ends_at > $3 AND starts_at < $4
         ORDER BY starts_at LIMIT 2001"
    ).bind(&who.organization_id).bind(range.resource_id).bind(range.start).bind(range.end)
        .fetch_all(&mut *tx).await?;
    tx.commit().await?;
    if rows.len() > 2000 {
        return Err(RESULT_LIMIT);
    }
    // Do not disclose boundaries between adjacent reservations.
    let mut busy: Vec<Slot> = Vec::new();
    for row in rows {
        if let Some(last) = busy.last_mut()
            && last.end >= row.start
        {
            last.end = last.end.max(row.end);
        } else {
            busy.push(row);
        }
    }
    Ok(Json(busy))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Window {
    start: DateTime<Utc>,
    end: DateTime<Utc>,
}

#[derive(Serialize, sqlx::FromRow)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Reservation {
    id: Uuid,
    revision: i64,
    resource_id: Uuid,
    name: String,
    schedule: DbJson<Schedule>,
    can_reschedule: bool,
    can_cancel: bool,
    start: DateTime<Utc>,
    end: DateTime<Utc>,
}

pub(crate) async fn mine(
    State(app): State<Arc<App>>,
    headers: HeaderMap,
    query: Result<Query<Window>, QueryRejection>,
) -> Result<Json<Vec<Reservation>>, Fault> {
    let who = actor(&app, &headers).await?;
    let Query(range) = query.map_err(|_| INVALID)?;
    if range.end <= range.start || range.end - range.start > TimeDelta::days(94) {
        return Err(INVALID);
    }
    // At most 2,000 small rows, but not for many requests at once.
    let _slot = app.capacity.enter(who.sub, crate::capacity::Lane::Small).await?;
    let rows = sqlx::query_as(
        "SELECT b.id, b.revision, b.resource_id, r.name, b.schedule,
                (r.open AND b.cancelled_at IS NULL AND NOT EXISTS (
                    SELECT 1 FROM calendar_booking_slots used
                    WHERE (used.organization_id,used.resource_id,used.booking_id)=(b.organization_id,b.resource_id,b.id)
                    AND used.starts_at <= now())) AS can_reschedule,
                (b.cancelled_at IS NULL AND EXISTS (
                    SELECT 1 FROM calendar_booking_slots remaining
                    WHERE (remaining.organization_id,remaining.resource_id,remaining.booking_id)=(b.organization_id,b.resource_id,b.id)
                    AND remaining.ends_at > now())) AS can_cancel,
                s.starts_at AS start, s.ends_at AS \"end\"
         FROM calendar_bookings b JOIN calendar_resources r
             ON (r.organization_id,r.id)=(b.organization_id,b.resource_id)
         JOIN calendar_booking_slots s
             ON (s.organization_id,s.resource_id,s.booking_id)=(b.organization_id,b.resource_id,b.id)
         WHERE b.organization_id=$1 AND b.actor_id=$2 AND s.ends_at > $3 AND s.starts_at < $4
         ORDER BY s.starts_at, b.id LIMIT 2001"
    ).bind(who.organization_id).bind(who.sub).bind(range.start).bind(range.end)
        .fetch_all(&app.db).await?;
    if rows.len() > 2000 {
        return Err(RESULT_LIMIT);
    }
    Ok(Json(rows))
}

#[derive(Deserialize)]
#[serde(
    tag = "operation",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
enum Booking {
    Create {
        resource_id: Uuid,
        resource_revision: i64,
        schedule: Schedule,
    },
    Update {
        id: Uuid,
        revision: i64,
        resource_id: Uuid,
        resource_revision: i64,
        schedule: Schedule,
    },
    Cancel {
        id: Uuid,
        revision: i64,
        resource_id: Uuid,
    },
}

pub(crate) async fn reserve(
    State(app): State<Arc<App>>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Json<Value>, Fault> {
    let who = actor(&app, &headers).await?;
    let input: Booking = serde_json::from_slice(&body).map_err(|_| INVALID)?;
    let (operation, id, previous, resource_id, proposal) = match input {
        Booking::Create {
            resource_id,
            resource_revision,
            schedule,
        } => (
            "create",
            Uuid::new_v4(),
            0,
            resource_id,
            Some((resource_revision, schedule)),
        ),
        Booking::Update {
            id,
            revision,
            resource_id,
            resource_revision,
            schedule,
        } if revision > 0 => (
            "update",
            id,
            revision,
            resource_id,
            Some((resource_revision, schedule)),
        ),
        Booking::Cancel {
            id,
            revision,
            resource_id,
        } if revision > 0 => ("delete", id, revision, resource_id, None),
        _ => return Err(INVALID),
    };
    let change = Change {
        kind: "booking",
        operation,
        id,
        revision: next_revision(&headers, previous)?,
    };
    let org = &who.organization_id;
    let mut tx = app.db.begin().await?;
    if let Some(replay) = change.claim(&mut tx, &who, &headers, &body).await? {
        return Ok(replay);
    }
    // Take the lock before the overlap query. The next READ COMMITTED statement
    // sees slots committed by a competing transaction that held this row.
    let resource: Resource = sqlx::query_as(
        "SELECT id, revision, name, kind, open, max_minutes, advance_days, max_occurrences
         FROM calendar_resources WHERE organization_id=$1 AND id=$2 FOR UPDATE",
    )
    .bind(org)
    .bind(resource_id)
    .fetch_optional(&mut *tx)
    .await?
    .ok_or(if previous > 0 { STALE } else { HIDDEN })?;
    let now = Utc::now();
    if previous > 0 {
        let bounds: (Option<DateTime<Utc>>, Option<DateTime<Utc>>) = sqlx::query_as(
            "SELECT min(s.starts_at), max(s.ends_at)
             FROM calendar_bookings b JOIN calendar_booking_slots s
                ON (s.organization_id,s.resource_id,s.booking_id)=(b.organization_id,b.resource_id,b.id)
             WHERE b.organization_id=$1 AND b.resource_id=$2 AND b.id=$3
                AND b.actor_id=$4 AND b.revision=$5 AND b.cancelled_at IS NULL"
        ).bind(org).bind(resource_id).bind(id).bind(who.sub).bind(previous)
            .fetch_one(&mut *tx).await?;
        let (Some(first), Some(last)) = bounds else {
            return Err(STALE);
        };
        // Do not rewrite past use. A series already in progress may still be ended.
        if last <= now || (proposal.is_some() && first <= now) {
            return Err(POLICY);
        }
    }
    if let Some((policy_revision, schedule)) = proposal {
        if !resource.open {
            return Err(HIDDEN);
        }
        if resource.revision != policy_revision {
            return Err(STALE);
        }
        let slots = schedule.slots(
            now,
            resource.max_minutes,
            resource.advance_days,
            resource.max_occurrences,
        )?;
        let (starts, ends): (Vec<_>, Vec<_>) =
            slots.iter().map(|slot| (slot.start, slot.end)).unzip();
        let conflict: bool = sqlx::query_scalar(
            "SELECT EXISTS (
                 SELECT 1 FROM unnest($4::timestamptz[], $5::timestamptz[]) AS wanted(lo,hi)
                 JOIN calendar_booking_slots s ON s.organization_id=$1 AND s.resource_id=$2
                    AND s.booking_id <> $3 AND s.starts_at > wanted.lo - interval '24 hours'
                    AND s.starts_at < wanted.hi AND s.ends_at > wanted.lo)",
        )
        .bind(org)
        .bind(resource_id)
        .bind(id)
        .bind(&starts)
        .bind(&ends)
        .fetch_one(&mut *tx)
        .await?;
        if conflict {
            return Err(BUSY);
        }

        let statement = if previous == 0 {
            "INSERT INTO calendar_bookings (organization_id,resource_id,id,actor_id,revision,schedule)
             VALUES ($1,$2,$3,$4,$5,$6)"
        } else {
            "UPDATE calendar_bookings SET revision=$5,schedule=$6
             WHERE organization_id=$1 AND resource_id=$2 AND id=$3 AND actor_id=$4 AND revision=$5::bigint-1"
        };
        if sqlx::query(statement)
            .bind(org)
            .bind(resource_id)
            .bind(id)
            .bind(who.sub)
            .bind(change.revision)
            .bind(DbJson(&schedule))
            .execute(&mut *tx)
            .await?
            .rows_affected()
            != 1
        {
            return Err(STALE);
        }
        if previous > 0 {
            sqlx::query(
                "DELETE FROM calendar_booking_slots
                         WHERE organization_id=$1 AND resource_id=$2 AND booking_id=$3",
            )
            .bind(org)
            .bind(resource_id)
            .bind(id)
            .execute(&mut *tx)
            .await?;
        }
        sqlx::query(
            "INSERT INTO calendar_booking_slots (organization_id,resource_id,booking_id,starts_at,ends_at)
             SELECT $1,$2,$3,lo,hi FROM unnest($4::timestamptz[], $5::timestamptz[]) AS wanted(lo,hi)"
        ).bind(org).bind(resource_id).bind(id).bind(&starts).bind(&ends).execute(&mut *tx).await?;
    } else {
        // Free only the unused part, including the remainder of a live slot.
        sqlx::query(
            "DELETE FROM calendar_booking_slots WHERE organization_id=$1 AND resource_id=$2
             AND booking_id=$3 AND starts_at >= $4",
        )
        .bind(org)
        .bind(resource_id)
        .bind(id)
        .bind(now)
        .execute(&mut *tx)
        .await?;
        sqlx::query(
            "UPDATE calendar_booking_slots SET ends_at=$4 WHERE organization_id=$1 AND resource_id=$2
             AND booking_id=$3 AND starts_at < $4 AND ends_at > $4"
        ).bind(org).bind(resource_id).bind(id).bind(now).execute(&mut *tx).await?;
        if sqlx::query(
            "UPDATE calendar_bookings SET cancelled_at=$6,revision=revision+1
             WHERE organization_id=$1 AND resource_id=$2 AND id=$3 AND actor_id=$4 AND revision=$5",
        )
        .bind(org)
        .bind(resource_id)
        .bind(id)
        .bind(who.sub)
        .bind(previous)
        .bind(now)
        .execute(&mut *tx)
        .await?
        .rows_affected()
            != 1
        {
            return Err(STALE);
        }
    }
    actor(&app, &headers).await?;
    if operation == "create" {
        sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended($1,0))")
            .bind(format!("calendar-bookings:{org}:{}", who.sub)).execute(&mut *tx).await?;
        let full: bool = sqlx::query_scalar(
            "SELECT count(*) > 500 FROM calendar_bookings b
             WHERE b.organization_id=$1 AND b.actor_id=$2 AND b.cancelled_at IS NULL AND EXISTS (
                 SELECT 1 FROM calendar_booking_slots s
                 WHERE (s.organization_id,s.resource_id,s.booking_id)=(b.organization_id,b.resource_id,b.id)
                 AND s.ends_at > now())",
        ).bind(org).bind(who.sub).fetch_one(&mut *tx).await?;
        if full {
            return Err(BOOKING_LIMIT);
        }
    }
    tx.commit().await?;
    Ok(change.result())
}
