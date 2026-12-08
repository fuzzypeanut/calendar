use std::{collections::BTreeMap, sync::Arc};

use axum::{
    extract::{Query, State},
    http::{HeaderMap, header},
    response::{IntoResponse, Response},
};
use chrono::{DateTime, NaiveDate, Utc};
use serde::Deserialize;
use sqlx::{PgConnection, types::Json};
use uuid::Uuid;

use crate::{
    App, Claims, DENIED, Fault, INVALID, UNAVAILABLE, actor,
    event::{AttendeeRole, Availability, Bounds, Details, EventStatus, Visibility},
    recurrence::RepeatEnd,
    routes::RESULT_LIMIT,
    sharing::{self, Access},
};

pub(crate) fn text(value: &str) -> String {
    value
        .replace('\\', "\\\\")
        .replace(';', "\\;")
        .replace(',', "\\,")
        .replace("\r\n", "\n")
        .replace(['\r', '\n'], "\\n")
        .chars()
        .filter(|c| !c.is_control())
        .collect()
}

pub(crate) fn write_lines(output: &mut String, lines: impl IntoIterator<Item = String>) {
    for line in lines {
        let mut width = 0;
        for c in line.chars() {
            if width + c.len_utf8() > 75 {
                output.push_str("\r\n ");
                width = 1;
            }
            output.push(c);
            width += c.len_utf8();
        }
        output.push_str("\r\n");
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct ExportQuery {
    calendar_id: Option<Uuid>,
}

#[derive(sqlx::FromRow)]
struct Series {
    id: Uuid,
    revision: i64,
    ical_uid: Option<String>,
    dav_name: Option<String>,
    ical_timezones: Json<BTreeMap<String, String>>,
    details: Json<Details>,
    recurrence_cutoff: Option<NaiveDate>,
    stamp: DateTime<Utc>,
}

#[derive(sqlx::FromRow)]
struct Exception {
    event_id: Uuid,
    occurrence_date: NaiveDate,
    details: Option<Json<Details>>,
}

fn component(
    series: &Series,
    details: &Details,
    recurrence: Option<String>,
    stamp: DateTime<Utc>,
) -> Result<Vec<String>, Fault> {
    let master = recurrence.is_none();
    let mut lines = vec![
        "BEGIN:VEVENT".into(),
        format!(
            "UID:{}",
            text(
                &series
                    .ical_uid
                    .clone()
                    .unwrap_or_else(|| format!("{}@calendar.fuzzypeanut", series.id))
            )
        ),
        format!("DTSTAMP:{}", stamp.format("%Y%m%dT%H%M%SZ")),
        format!("SEQUENCE:{}", series.revision),
        format!("SUMMARY:{}", text(details.title())),
    ];
    if let Some(recurrence) = recurrence {
        lines.push(recurrence);
    }
    if !details.description().is_empty() {
        lines.push(format!("DESCRIPTION:{}", text(details.description())));
    }
    if !details.location().is_empty() {
        lines.push(format!("LOCATION:{}", text(details.location())));
    }
    if !matches!(details.visibility, Visibility::Default) {
        lines.push("CLASS:PRIVATE".into());
    }
    lines.push(
        match details.availability {
            Availability::Free => "TRANSP:TRANSPARENT",
            Availability::Busy => "TRANSP:OPAQUE",
        }
        .into(),
    );
    lines.push(
        match details.status {
            EventStatus::Confirmed => "STATUS:CONFIRMED",
            EventStatus::Tentative => "STATUS:TENTATIVE",
        }
        .into(),
    );
    match details.time_bounds().map_err(|_| UNAVAILABLE)? {
        Bounds::AllDay(start, end) => {
            lines.push(format!("DTSTART;VALUE=DATE:{}", start.format("%Y%m%d")));
            lines.push(format!("DTEND;VALUE=DATE:{}", end.format("%Y%m%d")));
        }
        Bounds::Timed(start, end) => {
            let (start_line, end_line) = details.ical_times(start, end)?;
            lines.extend([start_line, end_line]);
        }
    }
    if master && let Some(rule) = details.mail_rule()? {
        lines.push(format!("RRULE:{rule}"));
    }
    for attendee in &details.attendees {
        let role = match attendee.role {
            AttendeeRole::Required => "REQ-PARTICIPANT",
            AttendeeRole::Optional => "OPT-PARTICIPANT",
        };
        let address = attendee
            .email
            .bytes()
            .map(|b| {
                if b.is_ascii_alphanumeric() || b"@._+-".contains(&b) {
                    (b as char).to_string()
                } else {
                    format!("%{b:02X}")
                }
            })
            .collect::<String>();
        lines.push(format!("ATTENDEE;ROLE={role}:mailto:{address}"));
    }
    Ok(lines)
}

fn truncate_series(
    details: &mut Details,
    cutoff: NaiveDate,
    work: &mut usize,
) -> Result<bool, Fault> {
    let start = details.date();
    let Some(rule) = details.repeat.as_ref() else {
        return Err(UNAVAILABLE);
    };
    let Some(last) = cutoff.pred_opt().filter(|last| *last >= start) else {
        return Ok(false);
    };
    let mut occurrence = None;
    rule.visit(start, last, work, |candidate, ordinal| {
        let valid = details
            .on_date(candidate)
            .and_then(|instance| instance.time_bounds())
            .is_ok();
        if valid {
            occurrence = Some((candidate, ordinal));
        }
        valid
    })
    .map_err(|_| RESULT_LIMIT)?;
    let Some((date, ordinal)) = occurrence else {
        return Ok(false);
    };
    let rule = details.repeat.as_mut().ok_or(UNAVAILABLE)?;
    rule.end = if matches!(rule.end, RepeatEnd::Count { .. }) {
        RepeatEnd::Count {
            count: u16::try_from(ordinal).map_err(|_| RESULT_LIMIT)?,
        }
    } else {
        RepeatEnd::Date { date }
    };
    Ok(true)
}

pub(crate) async fn export(
    State(app): State<Arc<App>>,
    headers: HeaderMap,
    query: Result<Query<ExportQuery>, axum::extract::rejection::QueryRejection>,
) -> Result<Response, Fault> {
    let who = actor(&app, &headers).await?;
    let Query(scope) = query.map_err(|_| INVALID)?;
    let mut tx = app.db.begin().await?;
    sqlx::query("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ READ ONLY")
        .execute(&mut *tx)
        .await?;
    let (owner, access) = match scope.calendar_id {
        Some(calendar) => sharing::calendar_access(&app, &mut tx, &who, calendar, false).await?,
        None => (who.sub, Access::Owner),
    };
    if access < Access::Full {
        return Err(DENIED);
    }
    let resources = resources(&mut tx, &who, owner, scope.calendar_id, access, None, None).await?;
    tx.commit().await?;
    let mut data = HEADER.to_owned();
    let mut zones = BTreeMap::<&str, &str>::new();
    for resource in &resources {
        for (key, definition) in &resource.timezones {
            if zones
                .insert(key, definition)
                .is_some_and(|existing| existing != definition)
            {
                return Err(Fault(
                    axum::http::StatusCode::CONFLICT,
                    "CALENDAR_TZ_CONFLICT",
                    "The calendar contains conflicting timezone definitions.",
                ));
            }
        }
    }
    for definition in zones.into_values() {
        data.push_str(definition);
    }
    for item in resources {
        data.push_str(&item.components);
    }
    data.push_str(FOOTER);
    Ok((
        [
            (header::CONTENT_TYPE, "text/calendar; charset=utf-8"),
            (
                header::CONTENT_DISPOSITION,
                "attachment; filename=\"calendar.ics\"",
            ),
            (header::CACHE_CONTROL, "private, no-store"),
        ],
        data,
    )
        .into_response())
}

pub(crate) const HEADER: &str =
    "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//FuzzyPeanut//Calendar//EN\r\n";
pub(crate) const FOOTER: &str = "END:VCALENDAR\r\n";

pub(crate) struct Resource {
    pub name: String,
    pub components: String,
    pub timezones: BTreeMap<String, String>,
}

pub(crate) async fn resources(
    db: &mut PgConnection,
    who: &Claims,
    owner: Uuid,
    calendar: Option<Uuid>,
    access: Access,
    range: Option<(DateTime<Utc>, DateTime<Utc>)>,
    item: Option<Uuid>,
) -> Result<Vec<Resource>, Fault> {
    let events: Vec<Series> = sqlx::query_as(
        "SELECT e.id, e.revision, e.ical_uid, e.dav_name, e.ical_timezones, e.details,e.recurrence_cutoff,
                coalesce((SELECT max(changed_at) FROM calendar_event_changes l
                          WHERE l.organization_id=e.organization_id AND l.event_id=e.id),
                         '1970-01-01 00:00:00+00'::timestamptz) AS stamp
         FROM calendar_events e
         WHERE organization_id=$1 AND owner_id=$2 AND calendar_id IS NOT DISTINCT FROM $3::uuid
         AND ($4::uuid IS NULL OR id=$4) ORDER BY id LIMIT 2001",
    )
    .bind(&who.organization_id)
    .bind(owner)
    .bind(calendar)
    .bind(item)
    .fetch_all(&mut *db)
    .await?;
    if events.len() > 2000 {
        return Err(RESULT_LIMIT);
    }
    let ids = events.iter().map(|e| e.id).collect::<Vec<_>>();
    let exceptions: Vec<Exception> = sqlx::query_as(
        "SELECT event_id, occurrence_date, details FROM calendar_event_overrides
         WHERE organization_id=$1 AND owner_id=$2 AND event_id=ANY($3) ORDER BY event_id, occurrence_date LIMIT 4001",
    ).bind(&who.organization_id).bind(owner).bind(ids)
        .fetch_all(&mut *db).await?;
    if exceptions.len() > 4000 {
        return Err(RESULT_LIMIT);
    }
    let mut by_event = BTreeMap::<Uuid, Vec<Exception>>::new();
    for exception in exceptions {
        by_event
            .entry(exception.event_id)
            .or_default()
            .push(exception);
    }
    let mut resources = Vec::with_capacity(events.len());
    let mut bytes = 0;
    let mut work = 100_000;
    for series in events {
        let mut details = series.details.0.clone();
        let allowed = details.permitted(who.sub, access);
        if allowed < Access::Full {
            continue;
        }
        if access != Access::Owner {
            details.project(allowed, None);
        }
        if let Some(cutoff) = series.recurrence_cutoff
            && !truncate_series(&mut details, cutoff, &mut work)?
        {
            continue;
        }
        let mut exceptions = by_event.remove(&series.id).unwrap_or_default();
        if let Some(cutoff) = series.recurrence_cutoff {
            exceptions.retain(|exception| exception.occurrence_date < cutoff);
        }
        if let Some((start, end)) = range
            && !overlaps(
                &details,
                &exceptions,
                who.sub,
                access,
                start,
                end,
                &mut work,
            )?
        {
            continue;
        }
        let mut zones = BTreeMap::new();
        keep_zone(&mut zones, &series, &details);
        let mut master = component(&series, &details, None, series.stamp)?;
        let mut variants = Vec::new();
        for exception in exceptions {
            if series
                .recurrence_cutoff
                .is_some_and(|cutoff| exception.occurrence_date >= cutoff)
            {
                continue;
            }
            match exception.details {
                Some(Json(mut replacement))
                    if replacement.permitted(who.sub, access) >= Access::Full =>
                {
                    if access != Access::Owner {
                        replacement.project(access, None);
                    }
                    keep_zone(&mut zones, &series, &replacement);
                    variants.extend(component(
                        &series,
                        &replacement,
                        Some(details.ical_recurrence(exception.occurrence_date, "RECURRENCE-ID")?),
                        series.stamp,
                    )?);
                    variants.push("END:VEVENT".into());
                }
                _ => master.push(details.ical_recurrence(exception.occurrence_date, "EXDATE")?),
            }
        }
        master.push("END:VEVENT".into());
        let mut components = String::new();
        write_lines(&mut components, master);
        write_lines(&mut components, variants);
        bytes += components.len() + zones.values().map(String::len).sum::<usize>();
        if bytes > 2 * 1024 * 1024 {
            return Err(RESULT_LIMIT);
        }
        resources.push(Resource {
            name: series.dav_name.unwrap_or_else(|| format!("{}.ics",series.id)),
            components,
            timezones: zones,
        });
    }
    Ok(resources)
}

fn keep_zone(zones: &mut BTreeMap<String, String>, series: &Series, details: &Details) {
    if let Some(zone) = details.timezone()
        && let Some(definition) = series.ical_timezones.get(zone.name())
    {
        zones.insert(zone.name().to_owned(), definition.clone());
    }
}

fn overlaps(
    details: &Details,
    exceptions: &[Exception],
    actor: Uuid,
    access: Access,
    start: DateTime<Utc>,
    end: DateTime<Utc>,
    work: &mut usize,
) -> Result<bool, Fault> {
    if end <= start || end - start > chrono::TimeDelta::days(94) {
        return Err(INVALID);
    }
    let fits = |event: &Details| {
        event.time_bounds().is_ok_and(|bounds| match bounds {
            Bounds::Timed(left, right) => left < end && right > start,
            Bounds::AllDay(left, right) => {
                (left < end.date_naive()
                    || (left == end.date_naive() && end.time() != chrono::NaiveTime::MIN))
                    && right > start.date_naive()
            }
        })
    };
    if exceptions
        .iter()
        .filter_map(|exception| exception.details.as_ref())
        .any(|details| details.permitted(actor, access) >= Access::Full && fits(details))
    {
        return Ok(true);
    }
    let Some(rule) = &details.repeat else {
        return Ok(fits(details));
    };
    let replaced: std::collections::HashSet<_> = exceptions
        .iter()
        .map(|exception| exception.occurrence_date)
        .collect();
    let through = end.date_naive().succ_opt().ok_or(INVALID)?;
    let mut found = false;
    rule.visit(details.date(), through, work, |date, _| {
        if let Ok(event) = details.on_date(date)
            && event.time_bounds().is_ok()
        {
            found |= !replaced.contains(&date) && fits(&event);
            true
        } else {
            false
        }
    })
    .map_err(|_| RESULT_LIMIT)?;
    Ok(found)
}
