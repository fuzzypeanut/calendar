use std::collections::{HashMap, HashSet};

use chrono::{DateTime, Days, NaiveDate, Utc};
use serde::Deserialize;
use sqlx::{PgConnection, postgres::types::PgRange, types::Json};
use uuid::Uuid;

use crate::{
    Claims, Fault, INVALID, UNAVAILABLE,
    capacity::{Room, TOO_LARGE},
    event::{Bounds, Details},
    recurrence::{RepeatEnd, RepeatError},
    routes::{Event, Limits, RESULT_LIMIT, Range, STALE, checked_bounds},
};

/// Rows with texts that one statement reads. A reader that stops at a limit has read at most these too many. A longer
/// result would still be sent to the end, because the database does not know that nobody wants the rest.
pub(crate) const TEXTS: usize = 32;

#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub(crate) enum Scope {
    #[default]
    Series,
    Occurrence,
    Following,
}

#[derive(sqlx::FromRow)]
struct Series {
    id: Uuid,
    revision: i64,
    details: Json<Details>,
    recurrence_cutoff: Option<NaiveDate>,
}

#[derive(sqlx::FromRow)]
struct Override {
    id: Uuid,
    occurrence: NaiveDate,
    details: Json<Details>,
    start: Option<DateTime<Utc>>,
    end: Option<DateTime<Utc>>,
}

// The civil interval has a two-day margin for timezone offsets. Test the
// resolved timed or date bounds against the exact half-open request.
pub(crate) async fn append_occurrences(
    db: &mut PgConnection,
    who: &Claims,
    owner: Uuid,
    calendar: Option<Uuid>,
    range: &Range,
    limits: &Limits,
    work: &mut usize,
    room: &mut Room,
    output: &mut Vec<Event>,
) -> Result<(), Fault> {
    let through = range
        .end_date
        .checked_add_days(Days::new(2))
        .ok_or(INVALID)?;
    let earliest = range
        .start_date
        .checked_sub_days(Days::new(368))
        .ok_or(INVALID)?;
    // First the keys, which are small and enough for the limit. Changed occurrences outside the range only take the
    // place of a computed one, so their texts are never read. The events of the calendar are found first and not joined:
    // with old statistics, PostgreSQL compared each changed occurrence of the owner with each event.
    let of_calendar = if calendar.is_some() {
        "o.event_id=ANY(ARRAY(SELECT id FROM calendar_events WHERE organization_id=$1 AND owner_id=$2 AND calendar_id=$9::uuid))"
    } else {
        "$9::uuid IS NULL"
    };
    let keys: Vec<(Uuid, NaiveDate, bool)> = sqlx::query_as(&format!(
        "SELECT o.event_id,o.occurrence_date,
                coalesce(o.timed && tstzrange($3,$4,'[)') OR o.all_day && daterange($5,$6,'[)'),false)
         FROM calendar_event_overrides o WHERE o.organization_id=$1 AND o.owner_id=$2 AND {of_calendar}
         AND ((o.occurrence_date BETWEEN $7 AND $8) OR
              o.timed && tstzrange($3,$4,'[)') OR o.all_day && daterange($5,$6,'[)'))
         LIMIT $10",
    )).bind(&who.organization_id).bind(owner).bind(range.start).bind(range.end)
     .bind(range.start_date).bind(range.end_date).bind(earliest).bind(through).bind(calendar)
     .bind(limits.exceptions as i64 + 1).fetch_all(&mut *db).await?;
    if keys.len() > limits.exceptions {
        return Err(RESULT_LIMIT);
    }
    let replaced: HashSet<_> = keys.iter().map(|&(id, date, _)| (id, date)).collect();
    let mut shown: Vec<_> = keys.into_iter().filter(|key| key.2).map(|(id, date, _)| (id, date)).collect();
    shown.sort_unstable();
    for batch in shown.chunks(TEXTS) {
        let ids: HashSet<Uuid> = batch.iter().map(|key| key.0).collect();
        let ids: Vec<Uuid> = ids.into_iter().collect();
        let masters: Vec<(Uuid, i64, Json<Details>)> = sqlx::query_as(
            "SELECT id,revision,details FROM calendar_events WHERE organization_id=$1 AND owner_id=$2 AND id=ANY($3)",
        ).bind(&who.organization_id).bind(owner).bind(&ids).fetch_all(&mut *db).await?;
        let masters: HashMap<_, _> = masters.into_iter().map(|(id, revision, details)| (id, (revision, details))).collect();
        let rows: Vec<Override> = sqlx::query_as(
            "SELECT event_id AS id,occurrence_date AS occurrence,details,lower(timed) AS start,upper(timed) AS end
             FROM calendar_event_overrides WHERE organization_id=$1 AND owner_id=$2 AND event_id=ANY($3)
             AND (event_id,occurrence_date) BETWEEN ($4,$5) AND ($6,$7) AND details IS NOT NULL
             AND (timed && tstzrange($8,$9,'[)') OR all_day && daterange($10,$11,'[)'))",
        ).bind(&who.organization_id).bind(owner).bind(&ids).bind(batch[0].0).bind(batch[0].1)
         .bind(batch[batch.len() - 1].0).bind(batch[batch.len() - 1].1).bind(range.start).bind(range.end)
         .bind(range.start_date).bind(range.end_date).fetch_all(&mut *db).await?;
        for row in rows {
            let (revision, master) = masters.get(&row.id).ok_or(UNAVAILABLE)?;
            room.take(row.details.weight() + master.weight())?;
            output.push(Event {
                id: row.id,
                revision: *revision,
                details: row.details,
                start: row.start,
                end: row.end,
                editable: true,
                occurrence: Some(row.occurrence),
                series_details: Some(master.clone()),
            });
        }
    }
    let ids: Vec<Uuid> = sqlx::query_scalar(
        "SELECT id FROM calendar_events
         WHERE organization_id=$1 AND owner_id=$2 AND details ? 'repeat' AND ($5::uuid IS NULL OR calendar_id=$5)
         AND coalesce(lower(all_day), (lower(timed) AT TIME ZONE 'UTC')::date) <= $3
         AND (recurrence_cutoff IS NULL OR recurrence_cutoff >= $4)
         AND (details#>>'{repeat,end,date}' IS NULL OR (details#>>'{repeat,end,date}')::date >= $4)
         LIMIT 201",
    ).bind(&who.organization_id).bind(owner).bind(through).bind(earliest).bind(calendar).fetch_all(&mut *db).await?;
    if ids.len() > 200 {
        return Err(RESULT_LIMIT);
    }
    let mut series: Vec<Series> = Vec::new();
    for batch in ids.chunks(TEXTS) {
        let rows: Vec<Series> = sqlx::query_as(
            "SELECT id,revision,details,recurrence_cutoff FROM calendar_events
             WHERE organization_id=$1 AND owner_id=$2 AND id=ANY($3)",
        ).bind(&who.organization_id).bind(owner).bind(batch).fetch_all(&mut *db).await?;
        for row in rows {
            room.take(row.details.weight())?;
            series.push(row);
        }
    }
    if output.len() > limits.events {
        return Err(RESULT_LIMIT);
    }
    for series in series {
        let repeat = series.details.repeat.as_ref().ok_or(UNAVAILABLE)?;
        let through = series
            .recurrence_cutoff
            .and_then(|date| date.pred_opt())
            .map_or(through, |end| through.min(end));
        // Every occurrence carries its own details and those of the series.
        let weight = 2 * series.details.weight();
        let mut full = false;
        repeat
            .visit(series.details.date(), through, work, |date, _| {
                let Ok(bounds) = series.details.bounds_on(date) else {
                    return false;
                };
                if full || date < earliest || replaced.contains(&(series.id, date)) || output.len() > limits.events {
                    return true;
                }
                let (start, end) = match bounds {
                    Bounds::Timed(start, end) if start < range.end && end > range.start => {
                        (Some(start), Some(end))
                    }
                    Bounds::AllDay(start, end)
                        if start < range.end_date && end > range.start_date =>
                    {
                        (None, None)
                    }
                    _ => return true,
                };
                if room.take(weight).is_err() {
                    full = true;
                    return true;
                }
                let Ok(occurrence) = series.details.on_date(date) else {
                    return false;
                };
                output.push(Event {
                    id: series.id,
                    revision: series.revision,
                    details: Json(occurrence),
                    start,
                    end,
                    editable: true,
                    occurrence: Some(date),
                    series_details: Some(series.details.clone()),
                });
                true
            })
            .map_err(repeat_fault)?;
        if full {
            return Err(TOO_LARGE);
        }
        if output.len() > limits.events {
            return Err(RESULT_LIMIT);
        }
    }
    Ok(())
}

fn repeat_fault(error: RepeatError) -> Fault {
    match error {
        RepeatError::Invalid => INVALID,
        RepeatError::WorkLimit => RESULT_LIMIT,
    }
}

type StoredBounds = (Option<PgRange<DateTime<Utc>>>, Option<PgRange<NaiveDate>>);

fn stored_bounds(details: &Details) -> Result<StoredBounds, Fault> {
    Ok(match checked_bounds(details)? {
        Bounds::Timed(start, end) => (Some((start..end).into()), None),
        Bounds::AllDay(start, end) => (None, Some((start..end).into())),
    })
}

pub(crate) fn validate_repeat(details: &Details) -> Result<(), Fault> {
    if let Some(repeat) = &details.repeat {
        repeat.validate(details.date()).map_err(repeat_fault)?;
        let days = match checked_bounds(details)? {
            Bounds::Timed(start, end) => (end - start).num_days(),
            Bounds::AllDay(start, end) => (end - start).num_days(),
        };
        if days >= 366 {
            return Err(INVALID);
        }
    }
    Ok(())
}

pub(crate) async fn change_occurrence(
    tx: &mut PgConnection,
    who: &Claims,
    owner: Uuid,
    id: Uuid,
    revision: i64,
    date: NaiveDate,
    scope: Scope,
    mut details: Option<Details>,
) -> Result<(), Fault> {
    let series: Series = sqlx::query_as(
        "SELECT id,revision,details,recurrence_cutoff FROM calendar_events
         WHERE organization_id=$1 AND owner_id=$2 AND id=$3 AND revision=$4 AND details ? 'repeat'
         FOR UPDATE",
    )
    .bind(&who.organization_id)
    .bind(owner)
    .bind(id)
    .bind(revision)
    .fetch_optional(&mut *tx)
    .await?
    .ok_or(STALE)?;
    if series
        .recurrence_cutoff
        .is_some_and(|cutoff| date >= cutoff)
    {
        return Err(STALE);
    }
    if scope == Scope::Occurrence
        && details
            .as_ref()
            .is_some_and(|value| value.calendar_id != series.details.calendar_id)
    {
        return Err(INVALID);
    }
    let repeat = series.details.repeat.as_ref().ok_or(STALE)?;
    let mut ordinal = None;
    repeat
        .visit(
            series.details.date(),
            date,
            &mut 100_000,
            |candidate, count| {
                let valid = series.details.bounds_on(candidate).is_ok();
                if candidate == date && valid {
                    ordinal = Some(count);
                }
                valid
            },
        )
        .map_err(repeat_fault)?;
    let ordinal = ordinal.ok_or(STALE)?;
    match scope {
        Scope::Occurrence => {
            if let Some(value) = details.as_mut() {
                value.repeat = None;
            }
            let (timed, all_day) = details
                .as_ref()
                .map(stored_bounds)
                .transpose()?
                .unwrap_or((None, None));
            sqlx::query(
                "INSERT INTO calendar_event_overrides
                    (organization_id,owner_id,event_id,occurrence_date,details,timed,all_day)
                 VALUES ($1,$2,$3,$4,$5,$6,$7)
                 ON CONFLICT (organization_id,owner_id,event_id,occurrence_date)
                 DO UPDATE SET details=EXCLUDED.details,timed=EXCLUDED.timed,all_day=EXCLUDED.all_day",
            ).bind(&who.organization_id).bind(owner).bind(id).bind(date)
             .bind(details.map(Json)).bind(timed).bind(all_day).execute(&mut *tx).await?;
        }
        Scope::Following => {
            sqlx::query("UPDATE calendar_events SET recurrence_cutoff=$4 WHERE organization_id=$1 AND owner_id=$2 AND id=$3")
                .bind(&who.organization_id).bind(owner).bind(id).bind(date).execute(&mut *tx).await?;
            if let Some(mut value) = details {
                if let Some(pattern) = &mut value.repeat {
                    if pattern == repeat
                        && let RepeatEnd::Count { count } = &mut pattern.end
                    {
                        *count -= u16::try_from(ordinal - 1).map_err(|_| INVALID)?;
                    }
                }
                validate_repeat(&value)?;
                let (timed, all_day) = stored_bounds(&value)?;
                let new_id = Uuid::new_v4();
                // The original cutoff also applies to the new portion when
                // splitting a portion which already had a later split.
                let cutoff = if value.repeat.is_some() {
                    series.recurrence_cutoff
                } else {
                    None
                };
                let repeats = value.repeat.is_some();
                let calendar_id = value.calendar_id;
                sqlx::query(
                    "INSERT INTO calendar_events (organization_id,owner_id,id,details,timed,all_day,recurrence_cutoff,calendar_id)
                     VALUES ($1,$2,$3,$4,$5,$6,$7,$8)",
                ).bind(&who.organization_id).bind(owner).bind(new_id).bind(Json(value))
                 .bind(timed).bind(all_day).bind(cutoff).bind(calendar_id).execute(&mut *tx).await?;
                if repeats {
                    // The selected occurrence becomes the new master.
                    sqlx::query("UPDATE calendar_event_overrides SET event_id=$5
                                 WHERE organization_id=$1 AND owner_id=$2 AND event_id=$3 AND occurrence_date > $4")
                        .bind(&who.organization_id).bind(owner).bind(id).bind(date).bind(new_id)
                        .execute(&mut *tx).await?;
                }
            }
            sqlx::query("DELETE FROM calendar_event_overrides
                         WHERE organization_id=$1 AND owner_id=$2 AND event_id=$3 AND occurrence_date >= $4")
                .bind(&who.organization_id).bind(owner).bind(id).bind(date).execute(&mut *tx).await?;
        }
        Scope::Series => return Err(INVALID),
    }
    sqlx::query("UPDATE calendar_events SET revision=revision+1 WHERE organization_id=$1 AND owner_id=$2 AND id=$3")
        .bind(&who.organization_id).bind(owner).bind(id).execute(tx).await?;
    Ok(())
}
