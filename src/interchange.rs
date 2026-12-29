use std::{
    collections::{BTreeMap, HashSet},
    sync::Arc,
};

use axum::{
    extract::{Query, State},
    http::{HeaderMap, header},
    response::{IntoResponse, Response},
};
use chrono::{DateTime, NaiveDate, Utc};
use futures_util::TryStreamExt;
use serde::Deserialize;
use sqlx::{PgConnection, types::Json};
use uuid::Uuid;

use crate::{
    App, Claims, DENIED, Fault, INVALID, UNAVAILABLE, actor,
    capacity::{self, TOO_LARGE},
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
    /// Accept a part of the calendar, and where to continue.
    #[serde(default)]
    parts: bool,
    after: Option<Uuid>,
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

/// Changed occurrences in the order of their keys, read in small batches.
struct Exceptions<'a> {
    owner: Uuid,
    keys: std::slice::Chunks<'a, (Uuid, NaiveDate)>,
    read: std::vec::IntoIter<Exception>,
}

impl Exceptions<'_> {
    async fn next(&mut self, db: &mut PgConnection, who: &Claims) -> Result<Option<Exception>, sqlx::Error> {
        loop {
            if let Some(row) = self.read.next() {
                return Ok(Some(row));
            }
            let Some(batch) = self.keys.next() else { return Ok(None) };
            let ids: std::collections::BTreeSet<Uuid> = batch.iter().map(|key| key.0).collect();
            let ids: Vec<Uuid> = ids.into_iter().collect();
            self.read = sqlx::query_as::<_, Exception>(
                "SELECT event_id, occurrence_date, details FROM calendar_event_overrides
                 WHERE organization_id=$1 AND owner_id=$2 AND event_id=ANY($3)
                 AND (event_id,occurrence_date) BETWEEN ($4,$5) AND ($6,$7) ORDER BY event_id, occurrence_date",
            ).bind(&who.organization_id).bind(self.owner).bind(ids).bind(batch[0].0).bind(batch[0].1)
             .bind(batch[batch.len() - 1].0).bind(batch[batch.len() - 1].1).fetch_all(&mut *db).await?.into_iter();
        }
    }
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
        let valid = details.bounds_on(candidate).is_ok();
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

/// One file, or with `parts` as much of the calendar as one file may hold. A part that is not the last one names the
/// event after which the next one starts.
pub(crate) async fn export(
    State(app): State<Arc<App>>,
    headers: HeaderMap,
    query: Result<Query<ExportQuery>, axum::extract::rejection::QueryRejection>,
) -> Result<Response, Fault> {
    let who = actor(&app, &headers).await?;
    let Query(scope) = query.map_err(|_| INVALID)?;
    let (data, slot) = app.capacity.measured(who.sub, |limit| Box::pin(file(&app, &who, &scope, limit.min(EXPORT))))
        .await?;
    Ok((
        [
            (header::CONTENT_TYPE, "text/calendar; charset=utf-8"),
            (
                header::CONTENT_DISPOSITION,
                "attachment; filename=\"calendar.ics\"",
            ),
            (header::CACHE_CONTROL, "private, no-store"),
        ],
        capacity::send(data.into_bytes(), slot),
    )
        .into_response())
}

const EXPORT: usize = 2 * 1024 * 1024;
const EXPORT_LIMIT: Fault = Fault(
    axum::http::StatusCode::UNPROCESSABLE_ENTITY,
    "EXPORT_TOO_LARGE",
    "This calendar does not fit into one file. Export it in parts.",
);

async fn file(app: &App, who: &Claims, scope: &ExportQuery, limit: usize) -> Result<String, Fault> {
    let mut tx = app.db.begin().await?;
    sqlx::query("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ READ ONLY")
        .execute(&mut *tx)
        .await?;
    let (owner, access) = match scope.calendar_id {
        Some(calendar) => sharing::calendar_access(app, &mut tx, who, calendar, false).await?,
        None => (who.sub, Access::Owner),
    };
    if access < Access::Full {
        return Err(DENIED);
    }
    let mut zones = BTreeMap::<String, String>::new();
    let mut components = String::new();
    let (mut zone_bytes, mut events, mut exceptions) = (0, 0, 0);
    let mut last = None;
    let mut next = None;
    let selection = Selection { after: scope.after, partial: scope.parts, ..Selection::default() };
    visit_resources(&mut tx, who, owner, scope.calendar_id, access, &selection, limit, |resource| {
        let new_zones: usize = resource.timezones.iter().filter(|(key, _)| !zones.contains_key(*key))
            .map(|(_, definition)| definition.len()).sum();
        events += 1;
        exceptions += resource.exceptions;
        if resource.oversize || components.len() + resource.components.len() + zone_bytes + new_zones > limit
            || (scope.parts && (events > 2000 || exceptions > 4000))
        {
            // The small attempt is followed by one with the whole limit. A part ends before the first event that
            // does not fit; one event that alone is too large cannot be exported.
            return match last {
                Some(last) if limit == EXPORT && scope.parts => {
                    next = Some(last);
                    Ok(false)
                }
                _ if limit < EXPORT => Err(TOO_LARGE),
                _ => Err(EXPORT_LIMIT),
            };
        }
        for (key, definition) in resource.timezones {
            match zones.get(&key) {
                Some(existing) if *existing != definition => {
                    return Err(Fault(
                        axum::http::StatusCode::CONFLICT,
                        "CALENDAR_TZ_CONFLICT",
                        "The calendar contains conflicting timezone definitions.",
                    ));
                }
                Some(_) => {}
                None => {
                    zone_bytes += definition.len();
                    zones.insert(key, definition);
                }
            }
        }
        components.push_str(&resource.components);
        last = Some(resource.id);
        Ok(true)
    }).await.map_err(|fault| if fault.1 == RESULT_LIMIT.1 { EXPORT_LIMIT } else { fault })?;
    tx.commit().await?;
    let mut data = String::with_capacity(HEADER.len() + zone_bytes + components.len() + 100);
    data.push_str(HEADER);
    if let Some(next) = next {
        data.push_str(&format!("X-FUZZYPEANUT-NEXT:{next}\r\n"));
    }
    for definition in zones.into_values() {
        data.push_str(&definition);
    }
    data.push_str(&components);
    data.push_str(FOOTER);
    Ok(data)
}

pub(crate) const HEADER: &str =
    "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//FuzzyPeanut//Calendar//EN\r\n";
pub(crate) const FOOTER: &str = "END:VCALENDAR\r\n";

pub(crate) struct Resource {
    pub id: Uuid,
    pub name: String,
    pub components: String,
    pub timezones: BTreeMap<String, String>,
    pub exceptions: usize,
    /// The event alone is larger than the limit, so `components` and `timezones` are empty.
    pub oversize: bool,
}

/// The events of a calendar to read. Without a selection, all of them.
#[derive(Default)]
pub(crate) struct Selection<'a> {
    pub range: Option<(DateTime<Utc>, DateTime<Utc>)>,
    pub id: Option<Uuid>,
    pub names: Option<&'a [String]>,
    pub after: Option<Uuid>,
    /// The visitor ends the reading itself, so the number of events and exceptions is not limited here.
    pub partial: bool,
}

/// The rows that are held at one time while a calendar is read.
const BATCH_BYTES: usize = 256 * 1024;
const BATCH: i64 = 16;

/// Hand over each selected event as iCalendar text, in the order of the event IDs, until `visit` returns false. Only
/// a small batch of rows and one event's text are held at a time.
pub(crate) async fn visit_resources(
    db: &mut PgConnection,
    who: &Claims,
    owner: Uuid,
    calendar: Option<Uuid>,
    access: Access,
    selection: &Selection<'_>,
    limit: usize,
    mut visit: impl FnMut(Resource) -> Result<bool, Fault> + Send,
) -> Result<(), Fault> {
    let native: Option<Vec<Uuid>> = selection.names.map(|names| {
        names.iter().filter_map(|name| {
            let id = name.strip_suffix(".ics")?.parse::<Uuid>().ok()?;
            (format!("{id}.ics") == *name).then_some(id)
        }).collect()
    });
    let mut after = selection.after.unwrap_or_default();
    let (mut events, mut exceptions) = (0, 0);
    let mut work = 100_000;
    loop {
        let mut batch = Vec::new();
        let mut bytes = 0;
        {
            let mut rows = sqlx::query_as::<_, Series>(
                "SELECT e.id, e.revision, e.ical_uid, e.dav_name, e.ical_timezones, e.details,e.recurrence_cutoff,
                        coalesce((SELECT max(changed_at) FROM calendar_event_changes l
                                  WHERE l.organization_id=e.organization_id AND l.event_id=e.id),
                                 '1970-01-01 00:00:00+00'::timestamptz) AS stamp
                 FROM calendar_events e
                 WHERE organization_id=$1 AND owner_id=$2 AND calendar_id IS NOT DISTINCT FROM $3::uuid
                 AND ($4::uuid IS NULL OR id=$4) AND id > $5
                 AND ($6::text[] IS NULL OR dav_name=ANY($6) OR (dav_name IS NULL AND id=ANY($7)))
                 ORDER BY id LIMIT $8",
            )
            .bind(&who.organization_id)
            .bind(owner)
            .bind(calendar)
            .bind(selection.id)
            .bind(after)
            .bind(selection.names)
            .bind(&native)
            .bind(BATCH)
            .fetch(&mut *db);
            while bytes < BATCH_BYTES && let Some(series) = rows.try_next().await? {
                bytes += series.details.weight() + series.ical_timezones.values().map(String::len).sum::<usize>();
                batch.push(series);
            }
        }
        let Some(last) = batch.last() else { return Ok(()) };
        after = last.id;
        events += batch.len();
        if events > 2000 && !selection.partial {
            return Err(RESULT_LIMIT);
        }
        let ids: Vec<Uuid> = batch.iter().map(|series| series.id).collect();
        // Only the keys, so that a limit leaves no texts unread.
        let keys: Vec<_> = sqlx::query_as::<_, (Uuid, NaiveDate)>(
            "SELECT event_id, occurrence_date FROM calendar_event_overrides
             WHERE organization_id=$1 AND owner_id=$2 AND event_id=ANY($3) ORDER BY event_id, occurrence_date",
        ).bind(&who.organization_id).bind(owner).bind(ids).fetch(&mut *db).try_collect().await?;
        let mut rows = Exceptions { owner, keys: keys.chunks(crate::series::TEXTS), read: Vec::new().into_iter() };
        let mut exception = rows.next(db, who).await?;
        for series in batch {
            let mut builder = Builder::new(series, who.sub, access, selection.range, limit, &mut work)?;
            while let Some(row) = exception.take_if(|row| row.event_id == builder.series.id) {
                exceptions += 1;
                if exceptions > 4000 && !selection.partial {
                    return Err(RESULT_LIMIT);
                }
                builder.exception(row)?;
                exception = rows.next(db, who).await?;
            }
            if let Some(resource) = builder.finish(&mut work)?
                && !visit(resource)?
            {
                return Ok(());
            }
        }
    }
}

/// The text of one event, built from its exceptions one after the other.
struct Builder {
    series: Series,
    actor: Uuid,
    access: Access,
    range: Option<(DateTime<Utc>, DateTime<Utc>)>,
    limit: usize,
    /// None if the reader may not see the event or no occurrence is left.
    details: Option<Details>,
    replaced: HashSet<NaiveDate>,
    in_range: bool,
    excluded: String,
    variants: String,
    timezones: BTreeMap<String, String>,
    exceptions: usize,
    oversize: bool,
}

impl Builder {
    fn new(
        series: Series, actor: Uuid, access: Access, range: Option<(DateTime<Utc>, DateTime<Utc>)>, limit: usize,
        work: &mut usize,
    ) -> Result<Self, Fault> {
        if range.is_some_and(|(start, end)| end <= start || end - start > chrono::TimeDelta::days(94)) {
            return Err(INVALID);
        }
        let mut details = series.details.0.clone();
        let allowed = details.permitted(actor, access);
        let mut visible = allowed >= Access::Full;
        if visible {
            if access != Access::Owner {
                details.project(allowed, None);
            }
            if let Some(cutoff) = series.recurrence_cutoff {
                visible = truncate_series(&mut details, cutoff, work)?;
            }
        }
        let mut timezones = BTreeMap::new();
        if visible {
            keep_zone(&mut timezones, &series, &details);
        }
        Ok(Self {
            series, actor, access, range, limit, details: visible.then_some(details), replaced: HashSet::new(),
            in_range: false, excluded: String::new(), variants: String::new(), timezones, exceptions: 0, oversize: false,
        })
    }

    fn exception(&mut self, row: Exception) -> Result<(), Fault> {
        self.exceptions += 1;
        let Some(details) = &self.details else { return Ok(()) };
        if self.series.recurrence_cutoff.is_some_and(|cutoff| row.occurrence_date >= cutoff) {
            return Ok(());
        }
        self.replaced.insert(row.occurrence_date);
        match row.details {
            Some(Json(mut replacement)) if replacement.permitted(self.actor, self.access) >= Access::Full => {
                self.in_range |= self.range.is_some_and(|(start, end)| fits(&replacement, start, end));
                if self.access != Access::Owner {
                    replacement.project(self.access, None);
                }
                if !self.oversize {
                    keep_zone(&mut self.timezones, &self.series, &replacement);
                    let mut lines = component(
                        &self.series,
                        &replacement,
                        Some(details.ical_recurrence(row.occurrence_date, "RECURRENCE-ID")?),
                        self.series.stamp,
                    )?;
                    lines.push("END:VEVENT".into());
                    write_lines(&mut self.variants, lines);
                }
            }
            _ => write_lines(&mut self.excluded, [details.ical_recurrence(row.occurrence_date, "EXDATE")?]),
        }
        if self.size() > self.limit {
            self.oversize = true;
            self.variants = String::new();
            self.timezones = BTreeMap::new();
        }
        Ok(())
    }

    fn size(&self) -> usize {
        self.excluded.len() + self.variants.len() + self.timezones.values().map(String::len).sum::<usize>()
    }

    fn finish(mut self, work: &mut usize) -> Result<Option<Resource>, Fault> {
        let Some(details) = &self.details else { return Ok(None) };
        if let Some((start, end)) = self.range
            && !self.in_range
            && !overlaps(details, &self.replaced, start, end, work)?
        {
            return Ok(None);
        }
        let mut components = String::new();
        if !self.oversize {
            write_lines(&mut components, component(&self.series, details, None, self.series.stamp)?);
            components.push_str(&self.excluded);
            components.push_str("END:VEVENT\r\n");
            components.push_str(&self.variants);
            let zones: usize = self.timezones.values().map(String::len).sum();
            if components.len() + zones > self.limit {
                self.oversize = true;
                components = String::new();
                self.timezones = BTreeMap::new();
            }
        }
        Ok(Some(Resource {
            id: self.series.id,
            name: self.series.dav_name.unwrap_or_else(|| format!("{}.ics", self.series.id)),
            components,
            timezones: self.timezones,
            exceptions: self.exceptions,
            oversize: self.oversize,
        }))
    }
}

fn keep_zone(zones: &mut BTreeMap<String, String>, series: &Series, details: &Details) {
    if let Some(zone) = details.timezone()
        && let Some(definition) = series.ical_timezones.get(zone.name())
    {
        zones.insert(zone.name().to_owned(), definition.clone());
    }
}

fn fits(event: &Details, start: DateTime<Utc>, end: DateTime<Utc>) -> bool {
    event.time_bounds().is_ok_and(|bounds| within(&bounds, start, end))
}

fn within(bounds: &Bounds, start: DateTime<Utc>, end: DateTime<Utc>) -> bool {
    match *bounds {
        Bounds::Timed(left, right) => left < end && right > start,
        Bounds::AllDay(left, right) => {
            (left < end.date_naive()
                || (left == end.date_naive() && end.time() != chrono::NaiveTime::MIN))
                && right > start.date_naive()
        }
    }
}

fn overlaps(
    details: &Details,
    replaced: &HashSet<NaiveDate>,
    start: DateTime<Utc>,
    end: DateTime<Utc>,
    work: &mut usize,
) -> Result<bool, Fault> {
    let Some(rule) = &details.repeat else {
        return Ok(fits(details, start, end));
    };
    let through = end.date_naive().succ_opt().ok_or(INVALID)?;
    let mut found = false;
    rule.visit(details.date(), through, work, |date, _| {
        if let Ok(bounds) = details.bounds_on(date) {
            found |= !replaced.contains(&date) && within(&bounds, start, end);
            true
        } else {
            false
        }
    })
    .map_err(|_| RESULT_LIMIT)?;
    Ok(found)
}
