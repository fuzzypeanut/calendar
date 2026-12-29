use std::sync::Arc;

use axum::{
    Json,
    body::Bytes,
    extract::{Query, State},
    http::{HeaderMap, StatusCode},
    response::Response,
};
use chrono::{DateTime, NaiveDate, Utc};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use sqlx::{PgConnection, types::Json as DbJson};
use uuid::Uuid;

use crate::{
    App, Fault, INVALID, UNAVAILABLE, actor,
    capacity::{self, Room, TOO_LARGE},
    event::{Bounds, Details, InvalidEvent, Visibility},
    sharing::{self, Access},
    storage::Holdings,
};

pub(crate) const STALE: Fault = Fault(
    StatusCode::PRECONDITION_FAILED,
    "STALE_EVENT",
    "Reload the calendar before changing this event.",
);
pub(crate) const REVISION_REQUIRED: Fault = Fault(
    StatusCode::PRECONDITION_REQUIRED,
    "REVISION_REQUIRED",
    "The event revision is required.",
);
pub(crate) const REPLAY: Fault = Fault(
    StatusCode::CONFLICT,
    "REQUEST_CONFLICT",
    "This request identifier was already used.",
);
pub(crate) const RESULT_LIMIT: Fault = Fault(
    StatusCode::UNPROCESSABLE_ENTITY,
    "RANGE_TOO_DENSE",
    "Select a shorter date range.",
);
pub(crate) const GAP: Fault = Fault(
    StatusCode::UNPROCESSABLE_ENTITY,
    "NONEXISTENT_LOCAL_TIME",
    "This local time does not exist in the selected timezone.",
);

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub(crate) struct Range {
    pub(crate) start: DateTime<Utc>,
    pub(crate) end: DateTime<Utc>,
    pub(crate) start_date: NaiveDate,
    pub(crate) end_date: NaiveDate,
    q: Option<String>,
    calendar_id: Option<Uuid>,
    /// Answer with an object that also names the shared calendars left out.
    #[serde(default)]
    omitted: bool,
}

/// A shared calendar that the answer does not contain.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Omitted {
    calendar_id: Uuid,
    name: String,
    /// `events`: more events in this range than one shared calendar may add. `shares`: more shared calendars than fit.
    reason: &'static str,
}

struct View {
    events: Vec<Event>,
    omitted: Vec<Omitted>,
    more_omitted: bool,
}

#[derive(Serialize)]
#[serde(untagged, rename_all_fields = "camelCase")]
pub(crate) enum Answer<T> {
    List(Vec<T>),
    Named { items: Vec<T>, omitted: Vec<Omitted>, more_omitted: bool },
}

impl<T> Answer<T> {
    fn new(named: bool, items: Vec<T>, omitted: Vec<Omitted>, more_omitted: bool) -> Self {
        if named { Self::Named { items, omitted, more_omitted } } else { Self::List(items) }
    }
}

/// What one read of a calendar may cost.
pub(crate) struct Limits {
    pub(crate) events: usize,
    pub(crate) exceptions: usize,
}
const OWN: Limits = Limits { events: 2000, exceptions: 4000 };
const SHARED: Limits = Limits { events: 1000, exceptions: 1000 };
/// Work on recurring events: the member's own, all calendars of one other member, all shared calendars.
const OWN_WORK: usize = 100_000;
const SHARER_WORK: usize = 50_000;
const SHARED_WORK: usize = 200_000;
/// What one shared calendar may use of an answer, and the room for the names of those left out.
const SHARED_BYTES: usize = 1024 * 1024;
const NAMES_BYTES: usize = 256 * 1024;

impl sharing::Grant {
    fn left_out(self) -> Omitted {
        Omitted { calendar_id: self.calendar_id, name: self.name, reason: "events" }
    }
}

#[derive(sqlx::FromRow, Serialize)]
pub(crate) struct Event {
    pub(crate) id: Uuid,
    pub(crate) revision: i64,
    pub(crate) details: DbJson<Details>,
    pub(crate) start: Option<DateTime<Utc>>,
    pub(crate) end: Option<DateTime<Utc>>,
    pub(crate) editable: bool,
    #[sqlx(default)]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) occurrence: Option<NaiveDate>,
    #[sqlx(default)]
    #[serde(skip_serializing_if = "Option::is_none", rename = "seriesDetails")]
    pub(crate) series_details: Option<DbJson<Details>>,
}

pub(crate) async fn list(
    State(app): State<Arc<App>>,
    headers: HeaderMap,
    query: Result<Query<Range>, axum::extract::rejection::QueryRejection>,
) -> Result<Response, Fault> {
    let who = actor(&app, &headers).await?;
    let Query(range) = query.map_err(|_| INVALID)?;
    let (answer, slot) = app.capacity.measured(who.sub, |limit| {
        let (app, who, range) = (&app, &who, &range);
        Box::pin(async move {
            let view = visible_range(app, who, range, limit).await?;
            let answer = Answer::new(range.omitted, view.events, view.omitted, view.more_omitted);
            capacity::json(&answer, limit + NAMES_BYTES)
        })
    }).await?;
    Ok(capacity::json_response(answer, slot))
}

#[derive(Serialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub(crate) enum BusySlot {
    Timed {
        start: DateTime<Utc>,
        end: DateTime<Utc>,
    },
    AllDay {
        start: NaiveDate,
        end: NaiveDate,
    },
}

pub(crate) async fn availability(
    State(app): State<Arc<App>>,
    headers: HeaderMap,
    query: Result<Query<Range>, axum::extract::rejection::QueryRejection>,
) -> Result<Response, Fault> {
    let who = actor(&app, &headers).await?;
    let Query(range) = query.map_err(|_| INVALID)?;
    if range.q.is_some() {
        return Err(INVALID);
    }
    let (answer, slot) = app.capacity.measured(who.sub, |limit| {
        let (app, who, range) = (&app, &who, &range);
        Box::pin(async move { capacity::json(&busy(app, who, range, limit).await?, limit + NAMES_BYTES) })
    }).await?;
    Ok(capacity::json_response(answer, slot))
}

async fn busy(app: &App, who: &crate::Claims, range: &Range, limit: usize) -> Result<Answer<BusySlot>, Fault> {
    let personal = range.calendar_id.is_none().then_some((range.start, range.end));
    let view = visible_range(app, who, range, limit).await?;
    let mut intervals = Vec::new();
    for event in view.events {
        if matches!(event.details.availability, crate::event::Availability::Free) {
            continue;
        }
        intervals.push(
            match event.details.time_bounds().map_err(|_| UNAVAILABLE)? {
                Bounds::Timed(start, end) => BusySlot::Timed { start, end },
                Bounds::AllDay(start, end) => BusySlot::AllDay { start, end },
            },
        );
    }
    // Reservations belong only to this member, never to a shared calendar.
    if let Some((start, end)) = personal {
        let booked: Vec<(DateTime<Utc>, DateTime<Utc>)> = sqlx::query_as(
            "SELECT s.starts_at,s.ends_at FROM calendar_bookings b JOIN calendar_booking_slots s
             ON (b.organization_id,b.resource_id,b.id)=(s.organization_id,s.resource_id,s.booking_id)
             WHERE b.organization_id=$1 AND b.actor_id=$2 AND s.ends_at > $3 AND s.starts_at < $4
             ORDER BY s.starts_at LIMIT 2001"
        ).bind(&who.organization_id).bind(who.sub).bind(start).bind(end).fetch_all(&app.db).await?;
        // Counted alone, so that the events of others cannot make the member's reservations exceed the limit.
        if booked.len() > 2000 { return Err(RESULT_LIMIT); }
        intervals.extend(booked.into_iter().map(|(start, end)| BusySlot::Timed {start, end}));
    }
    Ok(Answer::new(range.omitted, intervals, view.omitted, view.more_omitted))
}

async fn visible_range(
    app: &App,
    who: &crate::Claims,
    range: &Range,
    limit: usize,
) -> Result<View, Fault> {
    if range
        .q
        .as_ref()
        .is_some_and(|query| query.chars().count() > 160 || query.contains('\0'))
        || range.end <= range.start
        || (range.end - range.start) > chrono::TimeDelta::days(94)
        || !(1..=93).contains(&(range.end_date - range.start_date).num_days())
    {
        return Err(INVALID);
    }
    let groups = match range.calendar_id {
        Some(_) => sharing::Groups::default(),
        None => sharing::groups(app, who).await?,
    };
    let mut tx = app.db.begin().await?;
    sqlx::query("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ READ ONLY")
        .execute(&mut *tx).await?;
    let mut events = Vec::new();
    let mut omitted = Vec::new();
    let mut more_omitted = false;
    let mut room = Room::new(limit);
    if let Some(calendar) = range.calendar_id {
        // One calendar is all that was asked for, so a limit is an error and nothing is left out.
        let (owner, access) = sharing::calendar_access(app, &mut tx, who, calendar, false).await?;
        events = read_range(&mut tx, who, owner, Some(calendar), range, &OWN, &mut { OWN_WORK }, &mut room).await?;
        if owner != who.sub {
            project_shared(&mut events, who.sub, access);
        }
    } else {
        // The member's own calendars come first, with limits that nobody else's events count towards. Only they can
        // lead to the large attempt: otherwise one large calendar would send everybody it is shared with there.
        let own = read_range(&mut tx, who, who.sub, None, range, &OWN, &mut { OWN_WORK }, &mut room).await?;
        let received = sharing::received(&mut tx, who, groups).await?;
        more_omitted = received.more;
        omitted.extend(received.surplus.into_iter().map(|grant| {
            Omitted { calendar_id: grant.calendar_id, name: grant.name, reason: "shares" }
        }));
        let (places, bytes) = (OWN.events - own.len(), room.left());
        let mut work = SHARED_WORK;
        let mut spent = std::collections::HashMap::<Uuid, usize>::new();
        let mut kept: Vec<Shared> = Vec::new();
        for grant in received.shown {
            let access = Access::from_value(grant.access)?;
            let used = spent.entry(grant.owner_id).or_default();
            let budget = work.min(SHARER_WORK - *used);
            let mut left = budget;
            let share = bytes.min(SHARED_BYTES);
            let mut room = Room::new(share);
            let read = read_range(
                &mut tx, who, grant.owner_id, Some(grant.calendar_id), range, &SHARED, &mut left, &mut room,
            ).await;
            *used += budget - left;
            work -= budget - left;
            match read {
                Ok(mut events) => {
                    project_shared(&mut events, who.sub, access);
                    kept.push(Shared { grant, events, bytes: share - room.left() });
                }
                Err(fault) if [RESULT_LIMIT.1, TOO_LARGE.1].contains(&fault.1) => omitted.push(grant.left_out()),
                Err(fault) => return Err(fault),
            }
            while kept.iter().map(|shared| shared.events.len()).sum::<usize>() > places {
                omitted.push(kept.remove(largest(&kept, |shared| shared.events.len())).grant.left_out());
            }
            while kept.iter().map(|shared| shared.bytes).sum::<usize>() > bytes {
                omitted.push(kept.remove(largest(&kept, |shared| shared.bytes)).grant.left_out());
            }
        }
        events.extend(own);
        events.extend(kept.into_iter().flat_map(|shared| shared.events));
    }
    let readonly: std::collections::HashSet<Uuid> = sqlx::query_scalar(
        "SELECT calendar_id FROM calendar_subscriptions WHERE organization_id=$1 AND owner_id=$2",
    ).bind(&who.organization_id).bind(who.sub).fetch_all(&mut *tx).await?.into_iter().collect();
    for event in &mut events {
        if event.details.calendar_id.is_some_and(|id| readonly.contains(&id)) {
            event.editable = false;
        }
    }
    tx.commit().await?;
    if let Some(query) = range.q.as_ref().map(|value| value.trim().to_lowercase()) {
        events.retain(|event| event.details.matches(&query));
    }
    events.sort_by_key(|event| {
        (
            event.details.0.date(),
            event.start,
            event.id,
            event.occurrence,
        )
    });
    Ok(View { events, omitted, more_omitted })
}

/// A shared calendar that has been read.
struct Shared {
    grant: sharing::Grant,
    events: Vec<Event>,
    bytes: usize,
}

/// The calendar to leave out when the shared ones together exceed a limit: the largest one of the member whose
/// calendars use the most of it. One member's dense calendars therefore do not displace those of others.
fn largest(kept: &[Shared], size: impl Fn(&Shared) -> usize) -> usize {
    let mut totals = std::collections::HashMap::<Uuid, usize>::new();
    for shared in kept {
        *totals.entry(shared.grant.owner_id).or_default() += size(shared);
    }
    (0..kept.len())
        .max_by_key(|&index| {
            let owner = kept[index].grant.owner_id;
            (totals[&owner], owner, size(&kept[index]))
        })
        .unwrap_or_default()
}

/// Reduce another member's events to what the grant shows.
fn project_shared(events: &mut Vec<Event>, actor: Uuid, access: Access) {
    events.retain_mut(|event| {
        let allowed = event.details.permitted(actor, access);
        let organizer_only = !event.details.attendees.is_empty() || !event.details.reminders.is_empty()
            || event.series_details.as_ref().is_some_and(|series| !series.attendees.is_empty() || !series.reminders.is_empty());
        if let Some(series) = event.series_details.as_ref() {
            if series.permitted(actor, access) < Access::Full || allowed < Access::Full {
                event.series_details = None;
            }
        }
        if let Some(series) = event.series_details.as_mut() {
            series.project(Access::Full, None);
        }
        event.editable = allowed >= Access::Editor && !organizer_only
            && (event.occurrence.is_none() || event.series_details.is_some());
        if allowed < Access::Full {
            event.occurrence = None;
        }
        event.details.project(allowed, event.start.zip(event.end))
    });
}

async fn read_range(
    tx: &mut PgConnection,
    who: &crate::Claims,
    owner: Uuid,
    calendar: Option<Uuid>,
    range: &Range,
    limits: &Limits,
    work: &mut usize,
    room: &mut Room,
) -> Result<Vec<Event>, Fault> {
    // First which events, then their texts in small batches, so that a limit ends the reading soon.
    let ids: Vec<Uuid> = sqlx::query_scalar(
        "SELECT id FROM calendar_events WHERE organization_id = $1 AND owner_id = $2 AND NOT (details ? 'repeat')
         AND (timed && tstzrange($3, $4, '[)') OR all_day && daterange($5, $6, '[)'))
         AND ($7::uuid IS NULL OR calendar_id=$7) LIMIT $8",
    ).bind(&who.organization_id).bind(owner).bind(range.start).bind(range.end)
     .bind(range.start_date).bind(range.end_date).bind(calendar)
     .bind(limits.events as i64 + 1).fetch_all(&mut *tx).await?;
    if ids.len() > limits.events {
        return Err(RESULT_LIMIT);
    }
    let mut events = Vec::new();
    for batch in ids.chunks(crate::series::TEXTS) {
        let rows: Vec<Event> = sqlx::query_as(
            "SELECT id, revision, details, lower(timed) AS start, upper(timed) AS end, true AS editable
             FROM calendar_events WHERE organization_id = $1 AND owner_id = $2 AND id = ANY($3)",
        ).bind(&who.organization_id).bind(owner).bind(batch).fetch_all(&mut *tx).await?;
        for event in rows {
            room.take(event.details.weight())?;
            events.push(event);
        }
    }
    crate::series::append_occurrences(tx, who, owner, calendar, range, limits, work, room, &mut events).await?;
    Ok(events)
}

#[derive(Deserialize)]
#[serde(tag = "operation", deny_unknown_fields, rename_all = "camelCase")]
enum Change {
    Create {
        details: Details,
    },
    Update {
        id: Uuid,
        revision: i64,
        details: Details,
        #[serde(default)]
        scope: crate::series::Scope,
        #[serde(default)]
        occurrence: Option<NaiveDate>,
    },
    Delete {
        id: Uuid,
        revision: i64,
        #[serde(default)]
        scope: crate::series::Scope,
        #[serde(default)]
        occurrence: Option<NaiveDate>,
    },
}

#[derive(Serialize)]
pub(crate) struct Changed {
    id: Uuid,
    revision: i64,
}

pub(crate) async fn change(
    State(app): State<Arc<App>>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Json<Changed>, Fault> {
    let who = actor(&app, &headers).await?;
    let request_id = request_id(&headers)?;
    let digest = Sha256::digest(&body);
    let change: Change = serde_json::from_slice(&body).map_err(|_| INVALID)?;
    use crate::series::Scope;
    let (operation, id, previous_revision, mut details, scope, occurrence) = match change {
        Change::Create { details } => (
            "create",
            Uuid::new_v4(),
            0,
            Some(details),
            Scope::Series,
            None,
        ),
        Change::Update {
            id,
            revision,
            details,
            scope,
            occurrence,
        } if revision > 0 => ("update", id, revision, Some(details), scope, occurrence),
        Change::Delete {
            id,
            revision,
            scope,
            occurrence,
        } if revision > 0 => ("delete", id, revision, None, scope, occurrence),
        _ => return Err(INVALID),
    };
    if (scope == Scope::Series) != occurrence.is_none() {
        return Err(INVALID);
    }
    if details.as_ref().is_some_and(|event| !event.valid_collaboration()) {
        return Err(INVALID);
    }
    if previous_revision > 0 {
        let mut versions = headers.get_all("if-match").iter();
        let expected = versions.next().ok_or(REVISION_REQUIRED)?;
        if versions.next().is_some()
            || expected.as_bytes() != format!("\"{previous_revision}\"").as_bytes()
        {
            return Err(INVALID);
        }
    }
    let revision = previous_revision.checked_add(1).ok_or(INVALID)?;
    let mut tx = app.db.begin().await?;
    let claimed = sqlx::query(
        "INSERT INTO calendar_event_changes
         (organization_id, owner_id, request_id, request_digest, event_id, revision, operation)
         VALUES ($1, $2, $3, $4, $5, $6, $7) ON CONFLICT DO NOTHING",
    )
    .bind(&who.organization_id)
    .bind(who.sub)
    .bind(request_id)
    .bind(&digest[..])
    .bind(id)
    .bind(revision)
    .bind(operation)
    .execute(&mut *tx)
    .await?
    .rows_affected();
    if claimed == 0 {
        let (original, id, revision): (Vec<u8>, Uuid, i64) = sqlx::query_as(
            "SELECT request_digest, event_id, revision FROM calendar_event_changes
             WHERE organization_id = $1 AND owner_id = $2 AND request_id = $3",
        )
        .bind(&who.organization_id)
        .bind(who.sub)
        .bind(request_id)
        .fetch_one(&mut *tx)
        .await?;
        return if original == digest[..] {
            Ok(Json(Changed { id, revision }))
        } else {
            Err(REPLAY)
        };
    }
    // Only a write that can add something is counted. Deleting an event is always possible.
    let mut adds = details.is_some() && (previous_revision == 0 || occurrence.is_some());
    // Cancelling one occurrence stores a row as well.
    let cancels = details.is_none() && scope == Scope::Occurrence && occurrence.is_some();
    let mut destination = details.as_ref().and_then(|details| details.calendar_id);
    let owner = if previous_revision == 0 {
        if let Some(calendar) = details.as_ref().and_then(|event| event.calendar_id) {
            let (owner, access) = sharing::calendar_access(&app, &mut tx, &who, calendar, true).await?;
            if access < Access::Editor
                || (owner != who.sub
                    && details
                        .as_ref()
                        .is_some_and(|event| event.visibility != Visibility::Default
                            || !event.attendees.is_empty() || !event.reminders.is_empty()))
            {
                return Err(crate::DENIED);
            }
            owner
        } else {
            who.sub
        }
    } else {
        let (owner, calendar, source): (Uuid, Option<Uuid>, DbJson<Details>) = sqlx::query_as(
            "SELECT owner_id,calendar_id,details FROM calendar_events WHERE organization_id=$1 AND id=$2 AND revision=$3"
        ).bind(&who.organization_id).bind(id).bind(previous_revision).fetch_optional(&mut *tx).await?.ok_or(STALE)?;
        adds |= details.as_ref().is_some_and(|value| value.calendar_id != calendar);
        if cancels {
            destination = calendar;
        }
        crate::subscriptions::check_writable(&mut tx,&who.organization_id,owner,calendar).await?;
        if source.repeat.is_some()
            && details
                .as_ref()
                .is_some_and(|value| value.calendar_id != calendar)
        {
            return Err(Fault(
                StatusCode::BAD_REQUEST,
                "SERIES_CALENDAR",
                "A recurring series stays in its original calendar.",
            ));
        }
        if scope == Scope::Occurrence
            && details.as_ref().is_some_and(|value| value.attendees != source.attendees)
        {
            return Err(Fault(
                StatusCode::BAD_REQUEST,
                "SERIES_ATTENDEES",
                "Change attendees on the series or on this and following occurrences.",
            ));
        }
        if owner != who.sub {
            if !source.attendees.is_empty() || !source.reminders.is_empty()
                || details.as_ref().is_some_and(|event| !event.attendees.is_empty() || !event.reminders.is_empty())
            {
                return Err(STALE);
            }
            if scope != Scope::Occurrence && sqlx::query_scalar::<_, bool>(
                "SELECT EXISTS(SELECT 1 FROM calendar_event_overrides
                WHERE organization_id=$1 AND owner_id=$2 AND event_id=$3
                AND (details ? 'attendees' OR details ? 'reminders'))",
            ).bind(&who.organization_id).bind(owner).bind(id).fetch_one(&mut *tx).await? {
                return Err(STALE);
            }
            let mut visibility = source.visibility.clone();
            let calendar = calendar.ok_or(STALE)?;
            let (_, access) = sharing::calendar_access(&app, &mut tx, &who, calendar, true)
                .await
                .map_err(|_| STALE)?;
            if source.permitted(who.sub, access) < Access::Editor {
                return Err(STALE);
            }
            if let Some(date) = occurrence {
                let override_details: Option<Option<DbJson<Details>>> = sqlx::query_scalar(
                    "SELECT details FROM calendar_event_overrides WHERE organization_id=$1 AND owner_id=$2 AND event_id=$3 AND occurrence_date=$4"
                ).bind(&who.organization_id).bind(owner).bind(id).bind(date).fetch_optional(&mut *tx).await?;
                match override_details {
                    Some(Some(variation))
                        if variation.permitted(who.sub, access) >= Access::Editor
                            && variation.attendees.is_empty() && variation.reminders.is_empty() =>
                    {
                        visibility = variation.0.visibility;
                    }
                    None => {}
                    _ => return Err(STALE),
                }
            }
            if let Some(details) = details.as_mut() {
                if details.calendar_id != Some(calendar) {
                    return Err(crate::DENIED);
                }
                details.visibility = visibility;
            }
        } else if let Some(calendar) = details.as_ref().and_then(|value| value.calendar_id) {
            let (destination_owner, _) =
                sharing::calendar_access(&app, &mut tx, &who, calendar, true).await?;
            if destination_owner != owner {
                return Err(crate::DENIED);
            }
        }
        owner
    };
    crate::subscriptions::check_writable(&mut tx,&who.organization_id,owner,details.as_ref().and_then(|details|details.calendar_id)).await?;
    if owner == who.sub
        && let Some(details) = details.as_ref()
        && let Visibility::Custom { actors } = &details.visibility
    {
        let calendar = details.calendar_id.ok_or(INVALID)?;
        let authorized: Vec<Uuid> = sqlx::query_scalar(
            "SELECT grantee_id FROM calendar_grants
            WHERE organization_id=$1 AND owner_id=$2 AND calendar_id=$3 AND grantee_id=ANY($4)",
        )
        .bind(&who.organization_id)
        .bind(owner)
        .bind(calendar)
        .bind(actors)
        .fetch_all(&mut *tx)
        .await?;
        if !actors.iter().all(|actor| authorized.contains(actor)) {
            return Err(INVALID);
        }
    }
    let held = if adds || cancels {
        Some(Holdings::read(&mut tx, &who.organization_id, owner, destination).await?)
    } else {
        None
    };
    if let Some(date) = occurrence {
        crate::series::change_occurrence(
            &mut tx,
            &who,
            owner,
            id,
            previous_revision,
            date,
            scope,
            details,
        )
        .await?;
        if let Some(held) = held {
            if cancels {
                held.check_cancelled(&mut tx, &who.organization_id, owner, destination).await?;
            } else {
                held.check(&mut tx, &who.organization_id, owner, destination).await?;
            }
        }
        tx.commit().await?;
        return Ok(Json(Changed { id, revision }));
    }
    let affected = if let Some(details) = details {
        crate::series::validate_repeat(&details)?;
        let bounds = checked_bounds(&details)?;
        let (timed, all_day) = match bounds {
            Bounds::Timed(start, end) => (Some((start..end).into()), None),
            Bounds::AllDay(start, end) => (None, Some((start..end).into())),
        };
        let timed: Option<sqlx::postgres::types::PgRange<DateTime<Utc>>> = timed;
        let all_day: Option<sqlx::postgres::types::PgRange<NaiveDate>> = all_day;
        let statement = if previous_revision == 0 {
            "INSERT INTO calendar_events (organization_id, owner_id, id, details, timed, all_day, revision, calendar_id)
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8)"
        } else {
            "UPDATE calendar_events SET details = $4, timed = $5, all_day = $6, revision = $7, calendar_id = $8
             WHERE organization_id = $1 AND owner_id = $2 AND id = $3 AND revision = $7 - 1"
        };
        let calendar_id = details.calendar_id;
        let keep_recurrence = details.repeat.is_some();
        let affected = sqlx::query(statement)
            .bind(&who.organization_id)
            .bind(owner)
            .bind(id)
            .bind(DbJson(details))
            .bind(timed)
            .bind(all_day)
            .bind(revision)
            .bind(calendar_id)
            .execute(&mut *tx)
            .await?
            .rows_affected();
        if affected == 1 && !keep_recurrence && previous_revision > 0 {
            sqlx::query("DELETE FROM calendar_event_overrides WHERE organization_id=$1 AND owner_id=$2 AND event_id=$3")
                .bind(&who.organization_id).bind(owner).bind(id).execute(&mut *tx).await?;
            sqlx::query("UPDATE calendar_events SET recurrence_cutoff=NULL WHERE organization_id=$1 AND owner_id=$2 AND id=$3")
                .bind(&who.organization_id).bind(owner).bind(id).execute(&mut *tx).await?;
        }
        affected
    } else {
        sqlx::query("DELETE FROM calendar_events WHERE organization_id = $1 AND owner_id = $2 AND id = $3 AND revision = $4")
            .bind(&who.organization_id).bind(owner).bind(id).bind(previous_revision)
            .execute(&mut *tx).await?.rows_affected()
    };
    if affected != 1 {
        return Err(if previous_revision == 0 {
            UNAVAILABLE
        } else {
            STALE
        });
    }
    if let Some(held) = held {
        held.check(&mut tx, &who.organization_id, owner, destination).await?;
    }
    tx.commit().await?;
    Ok(Json(Changed { id, revision }))
}

pub(crate) fn checked_bounds(details: &Details) -> Result<Bounds, Fault> {
    details.bounds().map_err(|error| match error {
        InvalidEvent::NonexistentLocalTime => GAP,
        _ => INVALID,
    })
}

pub(crate) fn single_header<'a>(
    headers: &'a HeaderMap,
    name: &str,
) -> Option<&'a axum::http::HeaderValue> {
    (headers.get_all(name).iter().count() == 1)
        .then(|| headers.get(name))
        .flatten()
}

pub(crate) fn request_id(headers: &HeaderMap) -> Result<Uuid, Fault> {
    single_header(headers, "idempotency-key")
        .and_then(|value| value.to_str().ok())
        .and_then(|value| Uuid::parse_str(value).ok())
        .filter(|id| !id.is_nil())
        .ok_or(INVALID)
}
