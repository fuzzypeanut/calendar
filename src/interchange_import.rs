mod windows;

use std::collections::{BTreeMap, BTreeSet, HashMap};

use chrono::{Datelike, NaiveDate, NaiveDateTime, NaiveTime, TimeZone, Utc};
use chrono_tz::Tz;
use ical::{
    parser::ical::component::{IcalEvent, IcalTimeZone, IcalTimeZoneTransitionType},
    property::Property,
};
use serde_json::{Value, json};

use crate::{Fault, INVALID, event::Details, series};

const UNSUPPORTED: Fault = Fault(
    axum::http::StatusCode::UNPROCESSABLE_ENTITY,
    "UNSUPPORTED_ICALENDAR",
    "This calendar contains an event, recurrence or timezone format that Calendar cannot import.",
);

pub(crate) struct Imported {
    pub uid: String,
    pub details: Details,
    pub exceptions: BTreeMap<NaiveDate, Option<Details>>,
    pub timezones: BTreeMap<String, String>,
}

fn parameter<'a>(property: &'a Property, name: &str) -> Option<&'a str> {
    property
        .params
        .as_ref()?
        .iter()
        .find(|(key, _)| key == name)?
        .1
        .first()
        .map(String::as_str)
}

fn property<'a>(event: &'a IcalEvent, name: &str) -> Option<&'a Property> {
    event
        .properties
        .iter()
        .find(|property| property.name == name)
}

fn value<'a>(event: &'a IcalEvent, name: &str) -> Option<&'a str> {
    property(event, name)?.value.as_deref()
}

fn unescape(value: &str) -> Result<String, Fault> {
    let mut decoded = String::with_capacity(value.len());
    let mut chars = value.chars();
    while let Some(c) = chars.next() {
        decoded.push(if c == '\\' {
            match chars.next() {
                Some('n' | 'N') => '\n',
                Some(c @ ('\\' | ';' | ',')) => c,
                _ => return Err(INVALID),
            }
        } else {
            c
        });
    }
    Ok(decoded)
}

fn unescape_address(value: &str) -> Result<String, Fault> {
    let (scheme, address) = value.split_once(':').ok_or(UNSUPPORTED)?;
    if !scheme.eq_ignore_ascii_case("mailto") {
        return Err(UNSUPPORTED);
    }
    let mut bytes = Vec::with_capacity(address.len());
    let mut stream = address.bytes();
    while let Some(byte) = stream.next() {
        if byte == b'%' {
            let hex = |b| u8::from_str_radix(str::from_utf8(&[b]).ok()?, 16).ok();
            let high = stream.next().and_then(hex).ok_or(INVALID)?;
            let low = stream.next().and_then(hex).ok_or(INVALID)?;
            bytes.push(high * 16 + low);
        } else {
            bytes.push(byte);
        }
    }
    String::from_utf8(bytes).map_err(|_| INVALID)
}

fn date(value: &str) -> Result<NaiveDate, Fault> {
    NaiveDate::parse_from_str(value, "%Y%m%d").map_err(|_| INVALID)
}

fn time(property: &Property, zone: Tz) -> Result<(NaiveDateTime, &'static str), Fault> {
    let value = property.value.as_deref().ok_or(INVALID)?;
    if let Some(utc) = value.strip_suffix('Z') {
        let utc = NaiveDateTime::parse_from_str(utc, "%Y%m%dT%H%M%S")
            .map_err(|_| INVALID)?
            .and_utc();
        let local = utc.with_timezone(&zone).naive_local();
        let later = matches!(zone.from_local_datetime(&local), chrono::LocalResult::Ambiguous(_, b) if b == utc);
        return Ok((local, if later { "later" } else { "earlier" }));
    }
    let local = NaiveDateTime::parse_from_str(value, "%Y%m%dT%H%M%S").map_err(|_| INVALID)?;
    if parameter(property, "TZID").is_some_and(|name| name != zone.name()) {
        return Err(UNSUPPORTED);
    }
    Ok((local, "earlier"))
}

type TimedStart = (Tz, NaiveTime);

fn schedule(event: &IcalEvent) -> Result<(Value, NaiveDate, Option<TimedStart>), Fault> {
    let start = property(event, "DTSTART").ok_or(INVALID)?;
    let end = property(event, "DTEND");
    if parameter(start, "VALUE") == Some("DATE") {
        let start = date(start.value.as_deref().ok_or(INVALID)?)?;
        let end = match end {
            Some(end) if parameter(end, "VALUE") == Some("DATE") => {
                date(end.value.as_deref().ok_or(INVALID)?)?
            }
            Some(_) => return Err(UNSUPPORTED),
            None if property(event, "DURATION").is_none() => start.succ_opt().ok_or(INVALID)?,
            None => return Err(UNSUPPORTED),
        };
        return Ok((
            json!({"kind":"allDay","start":start,"end":end}),
            start,
            None,
        ));
    }
    let zone = match parameter(start, "TZID") {
        Some(name) => name.parse::<Tz>().map_err(|_| UNSUPPORTED)?,
        None if start
            .value
            .as_deref()
            .is_some_and(|text| text.ends_with('Z')) =>
        {
            chrono_tz::UTC
        }
        None => return Err(UNSUPPORTED),
    };
    let (start, start_fold) = time(start, zone)?;
    let (end, end_fold) = time(end.ok_or(UNSUPPORTED)?, zone)?;
    Ok((
        json!({"kind":"timed","start":start,"end":end,"timezone":zone.name(),"startFold":start_fold,"endFold":end_fold}),
        start.date(),
        Some((zone, start.time())),
    ))
}

fn repeat(rule: &str, start: NaiveDate, timed: Option<TimedStart>) -> Result<Value, Fault> {
    let mut fields = HashMap::new();
    for item in rule.split(';') {
        let (name, value) = item.split_once('=').ok_or(INVALID)?;
        if fields.insert(name, value).is_some() {
            return Err(INVALID);
        }
    }
    let frequency = match fields.remove("FREQ") {
        Some("DAILY") => "daily",
        Some("WEEKLY") => "weekly",
        Some("MONTHLY") => "monthly",
        Some("YEARLY") => "yearly",
        _ => return Err(UNSUPPORTED),
    };
    let interval = fields
        .remove("INTERVAL")
        .unwrap_or("1")
        .parse::<u16>()
        .map_err(|_| INVALID)?;
    // Exporters often include WKST even when it cannot change the sequence.
    // Native weeks start on Monday. Other starts can shift multi-week groups
    // with explicit weekdays, so never silently reinterpret those rules.
    if let Some(first) = fields.remove("WKST") {
        match first {
            "MO" => {}
            "TU" | "WE" | "TH" | "FR" | "SA" | "SU"
                if frequency != "weekly" || interval == 1 || !fields.contains_key("BYDAY") => {}
            _ => return Err(UNSUPPORTED),
        }
    }
    let days = fields
        .remove("BYDAY")
        .map(|days| days.split(',').collect::<Vec<_>>())
        .unwrap_or_default();
    let month_mode = if frequency == "monthly" && !days.is_empty() {
        "weekday"
    } else {
        "date"
    };
    // Outlook writes a single monthly weekday and its position separately.
    // All other BYSETPOS forms must stay unsupported, including weekday sets.
    let position = if month_mode == "weekday" {
        fields.remove("BYSETPOS")
    } else {
        None
    };
    let end = match (fields.remove("COUNT"), fields.remove("UNTIL")) {
        (Some(count), None) => {
            json!({"kind":"count","count":count.parse::<u16>().map_err(|_| INVALID)?})
        }
        (None, Some(until)) => {
            let day = if let Some((zone, start_time)) = timed {
                let utc = NaiveDateTime::parse_from_str(until, "%Y%m%dT%H%M%SZ")
                    .map_err(|_| UNSUPPORTED)?
                    .and_utc();
                // A native end date includes the whole day. UNTIL includes
                // starts only through the specified instant. Compare in UTC
                // so the first occurrence of a repeated hour stays included.
                let local = utc.with_timezone(&zone).date_naive();
                let candidate = zone
                    .from_local_datetime(&local.and_time(start_time))
                    .earliest();
                if candidate.is_some_and(|instant| instant > utc) {
                    local.pred_opt().ok_or(INVALID)?
                } else {
                    local
                }
            } else {
                date(until)?
            };
            json!({"kind":"date","date":day})
        }
        (None, None) => json!({"kind":"never"}),
        _ => return Err(UNSUPPORTED),
    };
    if !fields.is_empty() {
        return Err(UNSUPPORTED);
    }
    let weekdays = if month_mode == "weekday" {
        Vec::new()
    } else {
        days.clone()
    };
    let result = json!({"frequency":frequency,"interval":interval,"monthMode":month_mode,"weekdays":weekdays,"end":end});
    if month_mode == "weekday" {
        let native: crate::recurrence::Repeat =
            serde_json::from_value(result.clone()).map_err(|_| UNSUPPORTED)?;
        let native_rule = native.date_rule(start).map_err(|_| UNSUPPORTED)?;
        let [day] = days.as_slice() else {
            return Err(UNSUPPORTED);
        };
        let ordinal = native_rule
            .split(';')
            .find_map(|field| field.strip_prefix("BYDAY="))
            .ok_or(UNSUPPORTED)?;
        let matches_start = match position {
            None => ordinal == *day,
            Some(n @ ("1" | "2" | "3" | "4" | "5")) => ordinal.strip_prefix(n) == Some(*day),
            _ => false,
        };
        if !matches_start {
            return Err(UNSUPPORTED);
        }
    }
    Ok(result)
}

fn details(event: &IcalEvent) -> Result<Details, Fault> {
    let (when, start, timed) = schedule(event)?;
    if ["RDATE", "EXRULE"]
        .iter()
        .any(|name| property(event, name).is_some())
    {
        return Err(UNSUPPORTED);
    }
    let mut fields = json!({
        "title":unescape(value(event,"SUMMARY").unwrap_or("Untitled event"))?,
        "description":unescape(value(event,"DESCRIPTION").unwrap_or(""))?,
        "location":unescape(value(event,"LOCATION").unwrap_or(""))?,
        "when":when,
        "visibility":{"kind":if matches!(value(event,"CLASS"),Some("PRIVATE" | "CONFIDENTIAL")) {"private"} else {"default"}},
        "availability":if value(event,"TRANSP")==Some("TRANSPARENT") {"free"} else {"busy"},
        "status":if value(event,"STATUS")==Some("TENTATIVE") {"tentative"} else {"confirmed"},
    });
    if let Some(rule) = value(event, "RRULE") {
        fields["repeat"] = repeat(rule, start, timed)?;
    }
    let mut attendees = Vec::new();
    for attendee in event
        .properties
        .iter()
        .filter(|property| property.name == "ATTENDEE")
    {
        attendees.push(json!({"email":unescape_address(attendee.value.as_deref().ok_or(INVALID)?)?,
            "role":if parameter(attendee,"ROLE")==Some("OPT-PARTICIPANT") {"optional"} else {"required"}}));
    }
    fields["attendees"] = json!(attendees);
    let result: Details = serde_json::from_value(fields).map_err(|_| UNSUPPORTED)?;
    if !result.valid_collaboration() {
        return Err(INVALID);
    }
    series::validate_repeat(&result)?;
    crate::routes::checked_bounds(&result)?;
    Ok(result)
}

fn recurrence_date(
    property: &Property,
    value: &str,
    master: &Details,
    work: &mut usize,
) -> Result<NaiveDate, Fault> {
    if parameter(property, "RANGE").is_some() {
        return Err(UNSUPPORTED);
    }
    let day = master.ical_occurrence_day(value).ok_or(INVALID)?;
    if !master.recurrence_matches_bounded(day, value, parameter(property, "TZID"), work) {
        return Err(UNSUPPORTED);
    }
    Ok(day)
}

fn timezone_definition(zone: &IcalTimeZone) -> Result<Option<(String, String)>, Fault> {
    let key = zone
        .properties
        .iter()
        .find(|property| property.name == "TZID")
        .and_then(|property| property.value.as_deref())
        .ok_or(INVALID)?;
    if key.parse::<Tz>().is_err() {
        // Keep only IANA definitions. File imports check Windows names against
        // the original set of declarations before translating any references.
        return Ok(None);
    }
    let mut lines = vec!["BEGIN:VTIMEZONE".into(), format!("TZID:{key}")];
    if zone.transitions.is_empty() || zone.transitions.len() > 128 {
        return Err(UNSUPPORTED);
    }
    for transition in &zone.transitions {
        let kind = match transition.transition {
            IcalTimeZoneTransitionType::STANDARD => "STANDARD",
            IcalTimeZoneTransitionType::DAYLIGHT => "DAYLIGHT",
        };
        lines.push(format!("BEGIN:{kind}"));
        for required in ["DTSTART", "TZOFFSETFROM", "TZOFFSETTO"] {
            if transition
                .properties
                .iter()
                .filter(|property| property.name == required)
                .count()
                != 1
            {
                return Err(UNSUPPORTED);
            }
        }
        for property in &transition.properties {
            if !matches!(
                property.name.as_str(),
                "DTSTART" | "TZOFFSETFROM" | "TZOFFSETTO" | "TZNAME" | "RRULE" | "RDATE"
            ) {
                continue;
            }
            let value = property.value.as_deref().ok_or(INVALID)?;
            if value.len() > 8192 || value.chars().any(char::is_control) {
                return Err(INVALID);
            }
            lines.push(format!("{}:{value}", property.name));
        }
        lines.push(format!("END:{kind}"));
    }
    lines.push("END:VTIMEZONE".into());
    let mut definition = String::new();
    crate::interchange::write_lines(&mut definition, lines);
    Ok(Some((key.into(), definition)))
}

#[derive(Clone, Copy, Eq, PartialEq)]
pub(crate) enum Source {
    File,
    CalDav,
    Subscription,
}

// Only the file import endpoint may translate Windows timezone names.
#[derive(Default)]
struct FileZones<'a> {
    declared: BTreeMap<&'a str, &'a IcalTimeZone>,
    checked: BTreeSet<(&'a str, i32)>,
}

impl<'a> FileZones<'a> {
    fn check(&mut self, id: &'a str, zone: Tz, year: i32, work: &mut usize) -> Result<(), Fault> {
        if self.checked.insert((id, year)) {
            windows::verify(zone, self.declared[id], year, work)?;
        }
        Ok(())
    }

    fn translate(
        &mut self,
        event: &mut IcalEvent,
        work: &mut usize,
    ) -> Result<Option<(&'a str, Tz)>, Fault> {
        let mut embedded = None;
        for field in &mut event.properties {
            if !matches!(
                field.name.as_str(),
                "DTSTART" | "DTEND" | "EXDATE" | "RECURRENCE-ID"
            ) {
                continue;
            }
            let date_only = parameter(field, "VALUE") == Some("DATE");
            let Some(params) = &mut field.params else {
                continue;
            };
            let mut zones = params.iter_mut().filter(|(key, _)| key == "TZID");
            let Some((_, names)) = zones.next() else {
                continue;
            };
            let [name] = names.as_mut_slice() else {
                return Err(UNSUPPORTED);
            };
            let values = field.value.as_deref().ok_or(INVALID)?;
            if zones.next().is_some()
                || date_only
                || values.split(',').any(|value| value.ends_with('Z'))
            {
                return Err(UNSUPPORTED);
            }
            if name.parse::<Tz>().is_ok() {
                continue;
            }
            let mapped = windows_zones::iana(name).ok_or(UNSUPPORTED)?;
            if self.declared.contains_key(mapped) {
                return Err(UNSUPPORTED);
            }
            if let Some((&id, _)) = self.declared.get_key_value(name.as_str()) {
                let zone = mapped.parse::<Tz>().map_err(|_| UNSUPPORTED)?;
                for value in values.split(',') {
                    let local = NaiveDateTime::parse_from_str(value, "%Y%m%dT%H%M%S")
                        .map_err(|_| INVALID)?;
                    self.check(id, zone, local.year(), work)?;
                }
                if matches!(field.name.as_str(), "DTSTART" | "DTEND") {
                    if embedded.is_some_and(|previous| previous != (id, zone)) {
                        return Err(UNSUPPORTED);
                    }
                    embedded = Some((id, zone));
                }
            }
            *name = mapped.to_owned();
        }
        Ok(embedded)
    }

    fn prepare(
        &mut self,
        event: &mut IcalEvent,
        source: Source,
        work: &mut usize,
    ) -> Result<Option<Details>, Fault> {
        let embedded = match source {
            Source::File => self.translate(event, work)?,
            Source::CalDav | Source::Subscription => None,
        };
        if value(event, "STATUS") == Some("CANCELLED") {
            return Ok(None);
        }
        let event = details(event)?;
        if let Some((id, zone)) = embedded {
            for year in event.date().year()..=windows::last_year(&event, work)? {
                self.check(id, zone, year, work)?;
            }
        }
        Ok(Some(event))
    }
}

/// How many lines and parameter values a file has, and how many of the values are on the line that has the most.
///
/// This follows the parser: it unfolds and trims lines in the same way, ends a name at the first `;` or `:`, a key only
/// at `=`, and a value at `,`, `;` or `:` unless it is quoted. It never counts less than the parser would store.
fn density(input: &str) -> (usize, usize) {
    enum At {
        Name,
        Key { empty: bool },
        Value { empty: bool },
        Quoted,
        Text,
    }
    // One more than there are lines, because the first line may look like the continuation of another.
    let (mut items, mut values, mut most, mut at) = (1, 0, 0, At::Name);
    for line in input.lines().filter(|line| !line.is_empty()) {
        let line = if let Some(folded) = line.strip_prefix([' ', '\t']) {
            folded.trim_end()
        } else {
            items += 1;
            (values, at) = (0, At::Name);
            line.trim()
        };
        for byte in line.bytes() {
            at = match (at, byte) {
                (At::Text, _) | (At::Name | At::Value { .. }, b':') => At::Text,
                (At::Name | At::Value { .. }, b';') | (At::Key { empty: true }, b';') => At::Key { empty: true },
                (At::Key { empty: false }, b'=') | (At::Value { .. }, b',') => {
                    items += 1;
                    values += 1;
                    At::Value { empty: true }
                }
                (At::Key { .. }, _) => At::Key { empty: false },
                (At::Value { empty: true }, b'"') => At::Quoted,
                (At::Quoted, b'"') | (At::Value { .. }, _) => At::Value { empty: false },
                (state, _) => state,
            };
        }
        most = most.max(values);
    }
    (items, most)
}

/// The parser needs up to 250 bytes for each line and parameter, even for a line of three bytes. So a file with too many
/// of them for its length is refused before the parser runs. The compact sample file in the tests has 16 bytes for
/// each; 12 are required, beyond a few hundred that are free. One line may have 100 parameters, because the parser looks
/// through the rest of the line for each of them.
fn crowded(input: &str) -> bool {
    let (items, most) = density(input);
    items > 500 + input.len() / 12 || most > 100
}

pub(crate) fn parse(input: &str, source: Source) -> Result<Vec<Imported>, Fault> {
    if input.len() > 240 * 1024 || input.contains('\0') || crowded(input) {
        return Err(INVALID);
    }
    let mut calendar = ical::IcalParser::new(std::io::Cursor::new(
        input.trim_start_matches('\u{feff}').as_bytes(),
    ));
    let document = calendar.next().ok_or(INVALID)?.map_err(|_| INVALID)?;
    if calendar.next().is_some()
        || document.events.len() > 500
        || (source != Source::Subscription && document.events.is_empty())
    {
        return Err(INVALID);
    }
    let mut zones = BTreeMap::new();
    let mut file_zones = FileZones::default();
    for zone in &document.timezones {
        if source == Source::File {
            let mut ids = zone.properties.iter().filter(|field| field.name == "TZID");
            let id = ids
                .next()
                .and_then(|field| field.value.as_deref())
                .ok_or(INVALID)?;
            if ids.next().is_some() || file_zones.declared.insert(id, zone).is_some() {
                return Err(INVALID);
            }
        }
        if let Some((key, value)) = timezone_definition(zone)?
            && zones.insert(key, value).is_some()
        {
            return Err(INVALID);
        }
    }
    let mut grouped = BTreeMap::<String, (Option<IcalEvent>, Vec<IcalEvent>)>::new();
    for event in document.events {
        for field in [
            "UID",
            "RECURRENCE-ID",
            "DTSTART",
            "DTEND",
            "RRULE",
            "SUMMARY",
            "STATUS",
            "CLASS",
        ] {
            if event
                .properties
                .iter()
                .filter(|property| property.name == field)
                .count()
                > 1
            {
                return Err(INVALID);
            }
        }
        let uid = unescape(value(&event, "UID").ok_or(INVALID)?)?;
        if uid.is_empty() || uid.len() > 255 || uid.chars().any(char::is_control) {
            return Err(INVALID);
        }
        let (master, instances) = grouped.entry(uid).or_default();
        if property(&event, "RECURRENCE-ID").is_some() {
            instances.push(event);
        } else if master.replace(event).is_some() {
            return Err(INVALID);
        }
    }
    let mut result = Vec::new();
    let mut work = 100_000;
    let mut timezone_bytes = 0;
    for (uid, (master, instances)) in grouped {
        let mut master = master.ok_or(UNSUPPORTED)?;
        let base = file_zones
            .prepare(&mut master, source, &mut work)?
            .ok_or(UNSUPPORTED)?;
        let mut exceptions = BTreeMap::new();
        for excluded in master
            .properties
            .iter()
            .filter(|property| property.name == "EXDATE")
        {
            for value in excluded.value.as_deref().ok_or(INVALID)?.split(',') {
                let day = recurrence_date(excluded, value, &base, &mut work)?;
                if exceptions.insert(day, None).is_some() {
                    return Err(INVALID);
                }
            }
        }
        for mut instance in instances {
            let event = file_zones.prepare(&mut instance, source, &mut work)?;
            let key = property(&instance, "RECURRENCE-ID").ok_or(INVALID)?;
            let day = recurrence_date(key, key.value.as_deref().ok_or(INVALID)?, &base, &mut work)?;
            if exceptions.insert(day, event).is_some() {
                return Err(INVALID);
            }
        }
        let referenced = base.timezone().into_iter().chain(
            exceptions
                .values()
                .filter_map(|detail| detail.as_ref().and_then(Details::timezone)),
        );
        let mut timezones = BTreeMap::new();
        for zone in referenced {
            if let Some(definition) = zones.get(zone.name())
                && !timezones.contains_key(zone.name())
            {
                timezone_bytes += definition.len();
                if timezone_bytes > 2 * 1024 * 1024 {
                    return Err(crate::routes::RESULT_LIMIT);
                }
                timezones.insert(zone.name().to_owned(), definition.clone());
            }
        }
        result.push(Imported {
            uid,
            details: base,
            exceptions,
            timezones,
        });
    }
    Ok(result)
}

use crate::{
    App, Claims, DENIED, actor,
    event::Bounds,
    routes::{REPLAY, STALE, checked_bounds, request_id},
    sharing::{self, Access},
    storage::Holdings,
};
use axum::{Json, body::Body, extract::State, http::{HeaderMap, header}};
use serde::Deserialize;
use sha2::{Digest, Sha256};
use sqlx::{PgConnection, postgres::types::PgRange, types::Json as DbJson};
use std::sync::Arc;
use uuid::Uuid;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct Preview {
    calendar_id: Option<Uuid>,
    ics: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Commit {
    calendar_id: Option<Uuid>,
    ics: String,
    decisions: BTreeMap<String, Decision>,
}

#[derive(Deserialize)]
#[serde(tag = "action", rename_all = "camelCase", deny_unknown_fields)]
enum Decision {
    Skip,
    Create,
    Replace { revision: i64 },
}

#[derive(sqlx::FromRow)]
pub(crate) struct Existing {
    pub id: Uuid,
    revision: i64,
    details: DbJson<Details>,
}

async fn scope(
    app: &App,
    db: &mut PgConnection,
    who: &Claims,
    calendar: Option<Uuid>,
    lock: bool,
) -> Result<(), Fault> {
    if let Some(id) = calendar
        && sharing::calendar_access(app, db, who, id, lock).await?.1 != Access::Owner
    {
        return Err(DENIED);
    }
    crate::subscriptions::check_writable(db, &who.organization_id, who.sub, calendar).await
}

pub(crate) async fn matching(
    db: &mut PgConnection,
    who: &Claims,
    owner: Uuid,
    calendar: Option<Uuid>,
    uid: &str,
) -> Result<Option<Existing>, Fault> {
    let native = uid
        .strip_suffix("@calendar.fuzzypeanut")
        .and_then(|value| value.parse::<Uuid>().ok());
    let matches: Vec<Existing> = sqlx::query_as(
        "SELECT id, revision, details FROM calendar_events
         WHERE organization_id=$1 AND owner_id=$2 AND calendar_id IS NOT DISTINCT FROM $3::uuid
         AND (ical_uid=$4 OR (ical_uid IS NULL AND id=$5)) LIMIT 2",
    )
    .bind(&who.organization_id)
    .bind(owner)
    .bind(calendar)
    .bind(uid)
    .bind(native)
    .fetch_all(db)
    .await?;
    if matches.len() > 1 {
        return Err(STALE);
    }
    Ok(matches.into_iter().next())
}

pub(crate) async fn preview(
    State(app): State<Arc<App>>,
    headers: HeaderMap,
    body: Body,
) -> Result<Json<Value>, Fault> {
    let who = actor(&app, &headers).await?;
    if !headers.get(header::CONTENT_TYPE).is_some_and(|value| value.as_bytes().starts_with(b"application/json")) {
        return Err(INVALID);
    }
    let (bytes, _slot) = app.capacity.receive(who.sub, &headers, body).await?;
    let payload: Preview = serde_json::from_slice(&bytes).map_err(|_| INVALID)?;
    let events = parse(&payload.ics, Source::File)?;
    let mut db = app.db.begin().await?;
    sqlx::query("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ READ ONLY")
        .execute(&mut *db)
        .await?;
    scope(&app, &mut db, &who, payload.calendar_id, false).await?;
    let mut items = Vec::with_capacity(events.len());
    for event in events {
        let existing = matching(&mut db, &who, who.sub, payload.calendar_id, &event.uid).await?;
        items.push(json!({
            "uid":event.uid, "title":event.details.title(), "date":event.details.date(),
            "exceptions":event.exceptions.len(),
            "existing":existing.map(|row|json!({"revision":row.revision,"title":row.details.title()})),
        }));
    }
    db.commit().await?;
    Ok(Json(json!({"items":items})))
}

pub(crate) type StoredBounds = (
    Option<PgRange<chrono::DateTime<Utc>>>,
    Option<PgRange<NaiveDate>>,
);

pub(crate) fn stored_bounds(details: &Details) -> Result<StoredBounds, Fault> {
    Ok(match checked_bounds(details)? {
        Bounds::Timed(start, end) => (Some((start..end).into()), None),
        Bounds::AllDay(start, end) => (None, Some((start..end).into())),
    })
}

pub(crate) async fn commit(
    State(app): State<Arc<App>>,
    headers: HeaderMap,
    body: Body,
) -> Result<Json<Value>, Fault> {
    let who = actor(&app, &headers).await?;
    let key = request_id(&headers)?;
    let (bytes, _slot) = app.capacity.receive(who.sub, &headers, body).await?;
    let digest = Sha256::digest(&bytes);
    let payload: Commit = serde_json::from_slice(&bytes).map_err(|_| INVALID)?;
    let events = parse(&payload.ics, Source::File)?;
    if events.len() != payload.decisions.len()
        || events
            .iter()
            .any(|event| !payload.decisions.contains_key(&event.uid))
    {
        return Err(INVALID);
    }
    let mut tx = app.db.begin().await?;
    scope(&app, &mut tx, &who, payload.calendar_id, true).await?;
    // Personal and named calendar imports use the same actor-local transaction lock.
    sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended($1, 0))")
        .bind(format!(
            "calendar-import:{}:{}",
            who.organization_id, who.sub
        ))
        .execute(&mut *tx)
        .await?;
    let existing: Option<(Vec<u8>, i32)> = sqlx::query_as(
        "SELECT digest, applied FROM calendar_ical_import_requests
         WHERE organization_id=$1 AND owner_id=$2 AND request_id=$3",
    )
    .bind(&who.organization_id)
    .bind(who.sub)
    .bind(key)
    .fetch_optional(&mut *tx)
    .await?;
    if let Some((old, applied)) = existing {
        return if old == digest[..] {
            Ok(Json(json!({"applied":applied})))
        } else {
            Err(REPLAY)
        };
    }
    let held = Holdings::read(&mut tx, &who.organization_id, who.sub, payload.calendar_id).await?;
    let mut applied = 0_i32;
    for mut event in events {
        let decision = payload.decisions.get(&event.uid).ok_or(INVALID)?;
        if matches!(decision, Decision::Skip) {
            continue;
        }
        let found = matching(&mut tx, &who, who.sub, payload.calendar_id, &event.uid).await?;
        event.details.calendar_id = payload.calendar_id;
        let (id, revision) = match (decision, found) {
            (Decision::Create, None) => (Uuid::new_v4(), 1),
            (Decision::Replace { revision }, Some(old)) if revision == &old.revision => {
                // Imported content must not widen the existing event's disclosure.
                event.details.visibility = old.details.visibility.clone();
                (
                    old.id,
                    old.revision.checked_add(1).ok_or(INVALID)?,
                )
            }
            _ => return Err(STALE),
        };
        store_event(&mut tx,&who,who.sub,payload.calendar_id,event,id,revision,None,&digest[..]).await?;
        applied += 1;
    }
    sqlx::query(
        "INSERT INTO calendar_ical_import_requests (organization_id,owner_id,request_id,digest,applied)
         VALUES ($1,$2,$3,$4,$5)",
    ).bind(&who.organization_id).bind(who.sub).bind(key).bind(&digest[..]).bind(applied).execute(&mut *tx).await?;
    // All or nothing, by what the import really stored.
    held.check(&mut tx, &who.organization_id, who.sub, payload.calendar_id).await?;
    tx.commit().await?;
    Ok(Json(json!({"applied":applied})))
}

// Event and exception rows belong to the calendar owner; the change record names the acting user.
pub(crate) async fn store_event(
    db: &mut PgConnection, who: &Claims, owner: Uuid, calendar: Option<Uuid>, mut event: Imported,
    id: Uuid, revision: i64, dav_name: Option<&str>, digest: &[u8],
) -> Result<(), Fault> {
    let operation = if revision == 1 { "create" } else { "update" };
    event.details.calendar_id = calendar;
    let (timed, all_day) = stored_bounds(&event.details)?;
    let affected = if operation == "create" {
        sqlx::query(
            "INSERT INTO calendar_events
             (organization_id,owner_id,id,calendar_id,ical_uid,details,timed,all_day,ical_timezones,dav_name)
             VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10) ON CONFLICT DO NOTHING",
        ).bind(&who.organization_id).bind(owner).bind(id).bind(calendar).bind(&event.uid)
            .bind(DbJson(event.details.clone())).bind(timed).bind(all_day).bind(DbJson(&event.timezones)).bind(dav_name).execute(&mut *db).await?
    } else {
        sqlx::query(
            "UPDATE calendar_events SET revision=$4,ical_uid=$5,details=$6,timed=$7,all_day=$8,ical_timezones=$9,recurrence_cutoff=NULL
             WHERE organization_id=$1 AND owner_id=$2 AND id=$3 AND revision=$4-1",
        ).bind(&who.organization_id).bind(owner).bind(id).bind(revision).bind(&event.uid)
            .bind(DbJson(event.details.clone())).bind(timed).bind(all_day).bind(DbJson(&event.timezones)).execute(&mut *db).await?
    };
    if affected.rows_affected() != 1 {
        return Err(STALE);
    }
    // The occurrences that the file still names keep their row until its privacy has been read.
    let dates: Vec<NaiveDate> = event.exceptions.keys().copied().collect();
    sqlx::query(
        "DELETE FROM calendar_event_overrides
         WHERE organization_id=$1 AND owner_id=$2 AND event_id=$3 AND occurrence_date <> ALL($4)",
    ).bind(&who.organization_id).bind(owner).bind(id).bind(&dates).execute(&mut *db).await?;
    for (date, mut details) in event.exceptions {
        if let Some(details) = &mut details {
            details.calendar_id = calendar;
            details.repeat = None;
            let privacy: Option<DbJson<crate::event::Visibility>> = if operation == "create" { None } else {
                sqlx::query_scalar(
                    "SELECT details->'visibility' FROM calendar_event_overrides
                     WHERE organization_id=$1 AND owner_id=$2 AND event_id=$3 AND occurrence_date=$4
                     AND details->'visibility'->>'kind' IN ('private','custom')",
                ).bind(&who.organization_id).bind(owner).bind(id).bind(date).fetch_optional(&mut *db).await?
            };
            if let Some(privacy) = privacy {
                details.visibility = privacy.0;
            } else if operation == "update"
                && !matches!(event.details.visibility, crate::event::Visibility::Default)
            {
                details.visibility = event.details.visibility.clone();
            }
        }
        let (timed, all_day) = details
            .as_ref()
            .map(stored_bounds)
            .transpose()?
            .unwrap_or_default();
        sqlx::query(
            "INSERT INTO calendar_event_overrides (organization_id,owner_id,event_id,occurrence_date,details,timed,all_day)
             VALUES ($1,$2,$3,$4,$5,$6,$7)
             ON CONFLICT (organization_id,owner_id,event_id,occurrence_date)
             DO UPDATE SET details=EXCLUDED.details,timed=EXCLUDED.timed,all_day=EXCLUDED.all_day",
        ).bind(&who.organization_id).bind(owner).bind(id).bind(date).bind(details.map(DbJson))
            .bind(timed).bind(all_day).execute(&mut *db).await?;
    }
    sqlx::query(
        "INSERT INTO calendar_event_changes
         (organization_id,owner_id,request_id,request_digest,event_id,revision,operation)
         VALUES ($1,$2,$3,$4,$5,$6,$7)",
    )
    .bind(&who.organization_id)
    .bind(who.sub)
    .bind(Uuid::new_v4())
    .bind(digest)
    .bind(id)
    .bind(revision)
    .bind(operation)
    .execute(&mut *db)
    .await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn calendar(fields: &str, zones: &str) -> String {
        format!(
            "BEGIN:VCALENDAR\r\nVERSION:2.0\r\n{zones}BEGIN:VEVENT\r\nUID:zone-test\r\nSUMMARY:Eastern Standard Time\r\n{fields}\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n"
        )
    }

    fn with_lines(lines: &str) -> String {
        calendar(&format!("DTSTART;VALUE=DATE:20260302\r\nDTEND;VALUE=DATE:20260303\r\n{lines}"), "")
    }

    #[test]
    fn a_file_with_hardly_any_text_is_refused_before_the_parser_runs() {
        for size in [64 * 1024, 240 * 1024] {
            let room = size - 400;
            for (name, lines) in [
                ("lines", "A:\n".repeat(room / 3)),
                ("one line of parameters", format!("A{}:", ";A=".repeat(room / 3))),
                ("lines with a parameter", "A;A=:\n".repeat(room / 6)),
                ("lines with parameters", format!("A{}:\n", ";A=".repeat(20)).repeat(room / 63)),
                ("lists in parameters", format!("A;A={}:\n", "x,".repeat(9)).repeat(room / 24)),
                ("folded parameters", format!("A{}:", ";A\n =".repeat(room / 5))),
            ] {
                let input = with_lines(&lines);
                assert!(input.len() <= size);
                for source in [Source::File, Source::CalDav, Source::Subscription] {
                    let (refused, peak) = crate::allocations::peak(|| parse(&input, source).is_err());
                    assert!(refused && peak < 1024, "{name}: {peak} bytes");
                }
            }
        }
    }

    #[test]
    fn the_most_crowded_file_that_is_accepted_needs_little_memory() {
        for (size, limit) in [(64 * 1024, 2 * 1024 * 1024), (240 * 1024, 6 * 1024 * 1024)] {
            let room = size - 400;
            for (name, lines) in [
                ("lines", "A:xxxxxxxxx\n".repeat(room / 12)),
                ("lines with a parameter", "A;A=:xxxxxxxxxxxxxxxxxx\n".repeat(room / 24)),
                ("lines with parameters", format!("A{}:xxxxxxxxx\n", ";A=xxxxxxxxx".repeat(100)).repeat(room / 1212)),
                ("lists in parameters", format!("A;A=x{}:xxxxxx\n", ",xxxxxxxxxxxxx".repeat(9)).repeat(room / 139)),
                ("alarms", "BEGIN:VALARM\nEND:VALARM\n".repeat(room / 24)),
            ] {
                let input = with_lines(&lines);
                let (accepted, peak) = crate::allocations::peak(|| parse(&input, Source::CalDav).is_ok());
                assert!(accepted && peak < limit, "{name}: {accepted}, {peak} bytes");
            }
        }
    }

    #[test]
    fn a_full_file_from_a_calendar_program_is_accepted() {
        let events: String = (0..380).map(|number| format!(
            "BEGIN:VEVENT\nUID:{number}@example.test\nDTSTART:20260302T090000Z\nDTEND:20260302T100000Z\nDTSTAMP:20260301T090000Z\n\
             SEQUENCE:0\nSTATUS:CONFIRMED\nTRANSP:OPAQUE\nCLASS:PUBLIC\nPRIORITY:5\nLOCATION:\nDESCRIPTION:\nSUMMARY:Call\n\
             ATTENDEE;CUTYPE=INDIVIDUAL;ROLE=REQ-PARTICIPANT;PARTSTAT=ACCEPTED;RSVP=TRUE;CN=Kim;X-NUM-GUESTS=0:mailto:kim@example.test\n\
             BEGIN:VALARM\nACTION:DISPLAY\nTRIGGER:-PT5M\nDESCRIPTION:Call\nEND:VALARM\nEND:VEVENT\n")).collect();
        let input = format!("BEGIN:VCALENDAR\nVERSION:2.0\n{events}END:VCALENDAR\n");
        assert!(input.len() > 140 * 1024 && !crowded(&input));
        assert!(parse(&input, Source::Subscription).is_ok());
        // A long web page as the description has its semicolons after the colon.
        let page = with_lines(&format!("X-ALT-DESC;FMTTYPE=text/html:{}", "&nbsp;".repeat(30_000)));
        assert!(parse(&page, Source::CalDav).is_ok());
    }

    #[test]
    fn the_count_before_the_parser_is_never_lower_than_what_the_parser_stores() {
        let mut state = 1_u64;
        let mut next = |bound: usize| {
            state = state.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
            (state >> 33) as usize % bound
        };
        let parts = ["A", ";", ";", ":", "=", "=", ",", "\"", "\"", " ", "\t", "\n", "\r\n", "\n ", "\n\t", "\u{a0}", ";A=", "B"];
        let mut compared = 0;
        for _ in 0..200_000 {
            let input: String = (0..1 + next(24)).map(|_| parts[next(parts.len())]).collect();
            let (items, most) = density(&input);
            let mut stored = 0;
            for property in ical::PropertyParser::from_reader(std::io::Cursor::new(input.as_bytes())).map_while(Result::ok) {
                let values: usize = property.params.iter().flatten().map(|(_, values)| values.len()).sum();
                assert!(values <= most, "{input:?}");
                stored += 1 + values;
                compared += values;
            }
            assert!(stored <= items, "{input:?}: {stored} stored, {items} counted");
        }
        assert!(compared > 10_000, "{compared}");
    }

    #[test]
    fn timed_until_includes_only_starts_through_the_cutoff_instant() {
        let start = NaiveDate::from_ymd_opt(2025, 10, 26).unwrap();
        let timed = (
            chrono_tz::America::New_York,
            NaiveTime::from_hms_opt(1, 30, 0).unwrap(),
        );
        for (until, expected) in [
            ("20251102T052959Z", "2025-11-01"),
            ("20251102T053000Z", "2025-11-02"),
            // 01:15 EST follows the first 01:30 EDT.
            ("20251102T061500Z", "2025-11-02"),
            ("20251109T062959Z", "2025-11-08"),
            ("20251109T063000Z", "2025-11-09"),
        ] {
            let rule = format!("FREQ=WEEKLY;UNTIL={until}");
            let result = repeat(&rule, start, Some(timed)).ok().unwrap();
            assert_eq!(result["end"]["date"], expected, "{until}");
        }
    }

    #[test]
    fn monthly_position_must_exactly_match_the_native_weekday_rule() {
        let start = NaiveDate::from_ymd_opt(2025, 1, 15).unwrap();
        let native = repeat("FREQ=MONTHLY;BYDAY=3WE;COUNT=12", start, None)
            .ok()
            .unwrap();
        let outlook = repeat("FREQ=MONTHLY;COUNT=12;BYDAY=WE;BYSETPOS=3", start, None)
            .ok()
            .unwrap();
        assert_eq!(outlook, native);
        for rule in [
            "FREQ=MONTHLY;BYDAY=WE;BYSETPOS=2",
            "FREQ=MONTHLY;BYDAY=TU;BYSETPOS=3",
            "FREQ=MONTHLY;BYDAY=TU,WE;BYSETPOS=3",
            "FREQ=MONTHLY;BYDAY=3WE;BYSETPOS=3",
            "FREQ=MONTHLY;BYDAY=WE;BYSETPOS=-1",
            "FREQ=MONTHLY;BYDAY=WE;BYSETPOS=3,4",
            "FREQ=MONTHLY;BYDAY=WE;BYSETPOS=3;BYSETPOS=3",
            "FREQ=MONTHLY;BYSETPOS=3",
            "FREQ=WEEKLY;BYDAY=WE;BYSETPOS=3",
        ] {
            assert!(repeat(rule, start, None).is_err(), "{rule}");
        }
    }

    #[test]
    fn a_damaged_weekday_in_an_embedded_timezone_is_refused() {
        let zone = |day: &str| format!(
            "BEGIN:VTIMEZONE\r\nTZID:Eastern Standard Time\r\nBEGIN:STANDARD\r\nDTSTART:20071104T020000\r\nRRULE:FREQ=YEARLY;BYDAY={day};BYMONTH=11\r\nTZOFFSETFROM:-0400\r\nTZOFFSETTO:-0500\r\nEND:STANDARD\r\nBEGIN:DAYLIGHT\r\nDTSTART:20070311T020000\r\nRRULE:FREQ=YEARLY;BYDAY=2SU;BYMONTH=3\r\nTZOFFSETFROM:-0500\r\nTZOFFSETTO:-0400\r\nEND:DAYLIGHT\r\nEND:VTIMEZONE\r\n"
        );
        let fields = "DTSTART;TZID=Eastern Standard Time:20260302T090000\r\nDTEND;TZID=Eastern Standard Time:20260302T100000";
        assert!(parse(&calendar(fields, &zone("1SU")), Source::File).is_ok());
        for day in ["1é", "éU", "1Sé", "é"] {
            assert!(parse(&calendar(fields, &zone(day)), Source::File).is_err(), "{day}");
        }
    }

    #[test]
    fn only_imports_translate_windows_timezones() {
        let input = calendar(
            "DTSTART;TZID=\"W. Europe Standard Time\":20260910T090000\r\nDTEND;TZID=W. Europe Standard Time:20260910T100000",
            "",
        );
        let events = parse(&input, Source::File).ok().unwrap();
        assert_eq!(events[0].details.timezone(), Some(chrono_tz::Europe::Berlin));
        assert_eq!(events[0].details.title(), "Eastern Standard Time");
        assert!(parse(&input, Source::CalDav).is_err());
        assert!(parse(&input, Source::Subscription).is_err());
        let empty = "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nEND:VCALENDAR\r\n";
        assert!(parse(empty, Source::File).is_err());
        assert!(parse(empty, Source::CalDav).is_err());
        assert!(parse(empty, Source::Subscription).is_ok());
    }

    #[test]
    fn windows_names_cannot_override_custom_rules_or_invalid_time_parameters() {
        let start = "DTSTART;TZID=Eastern Standard Time:20260302T090000";
        let end = "DTEND;TZID=Eastern Standard Time:20260302T100000";
        for bad in [
            "DTSTART;TZID=Fake Standard Time:20260302T090000",
            "DTSTART;TZID=Pacific Standard Time:20260302T090000",
            "DTSTART;TZID=Eastern Standard Time:20260302T090000Z",
            "DTSTART;TZID=Eastern Standard Time;TZID=Eastern Standard Time:20260302T090000",
            "DTSTART;TZID=Eastern Standard Time,Pacific Standard Time:20260302T090000",
        ] {
            assert!(parse(&calendar(&format!("{bad}\r\n{end}"), ""), Source::File).is_err(), "{bad}");
        }
        let all_day = "DTSTART;VALUE=DATE;TZID=Eastern Standard Time:20260302";
        assert!(parse(&calendar(all_day, ""), Source::File).is_err());
        let fields = format!("{start}\r\n{end}");
        for name in ["Eastern Standard Time", "America/New_York"] {
            let zone = format!(
                "BEGIN:VTIMEZONE\r\nTZID:{name}\r\nBEGIN:STANDARD\r\nDTSTART:19700101T000000\r\nTZOFFSETFROM:+0200\r\nTZOFFSETTO:+0200\r\nEND:STANDARD\r\nEND:VTIMEZONE\r\n"
            );
            assert!(parse(&calendar(&fields, &zone), Source::File).is_err());
        }
    }

    const EASTERN: &str = concat!(
        "BEGIN:VTIMEZONE\r\nTZID:Eastern Standard Time\r\n",
        "BEGIN:STANDARD\r\nDTSTART:16011104T020000\r\n",
        "RRULE:FREQ=YEARLY;BYDAY=1SU;BYMONTH=11\r\n",
        "TZOFFSETFROM:-0400\r\nTZOFFSETTO:-0500\r\nEND:STANDARD\r\n",
        "BEGIN:DAYLIGHT\r\nDTSTART:16010311T020000\r\n",
        "RRULE:FREQ=YEARLY;BYDAY=2SU;BYMONTH=3\r\n",
        "TZOFFSETFROM:-0500\r\nTZOFFSETTO:-0400\r\nEND:DAYLIGHT\r\nEND:VTIMEZONE\r\n"
    );
    const MEETING: &str = "DTSTART;TZID=Eastern Standard Time:20260302T090000\r\nDTEND;TZID=Eastern Standard Time:20260302T100000";

    #[test]
    fn outlook_rules_must_match_every_year_of_the_series() {
        let repeat = format!("{MEETING}\r\nRRULE:FREQ=WEEKLY;COUNT=60");
        let ics = calendar(&repeat, EASTERN);
        let imported = parse(&ics, Source::File).ok().unwrap();
        assert_eq!(
            imported[0].details.timezone(),
            Some(chrono_tz::America::New_York)
        );
        assert!(imported[0].timezones.is_empty());
        assert!(parse(&ics, Source::CalDav).is_err());
        assert!(parse(&ics, Source::Subscription).is_err());
        // The second Sunday in March is the eighth in 2026, but not in 2027.
        let one_year = EASTERN
            .replace("BYDAY=2SU", "BYMONTHDAY=8")
            .replace("16010311", "16010308");
        assert!(parse(&calendar(MEETING, &one_year), Source::File).is_ok());
        for rule in [
            "FREQ=WEEKLY;COUNT=60",
            "FREQ=WEEKLY;UNTIL=20270320T140000Z",
            "FREQ=WEEKLY",
        ] {
            let fields = format!("{MEETING}\r\nRRULE:{rule}");
            assert!(parse(&calendar(&fields, &one_year), Source::File).is_err());
        }
        assert!(
            parse(
                &calendar(&format!("{MEETING}\r\nRRULE:FREQ=DAILY"), EASTERN),
                Source::File
            )
            .is_err()
        );
        assert!(
            parse(
                &calendar(&format!("{MEETING}\r\nRRULE:FREQ=DAILY"), ""),
                Source::File
            )
            .is_ok()
        );
    }

    #[test]
    fn windows_rules_reject_conflicts_overrides_and_ambiguous_definitions() {
        for zone in [
            EASTERN.replace("BYDAY=2SU", "BYDAY=1SU"),
            EASTERN.replace("T020000", "T030000"),
            EASTERN.replace("TZOFFSETTO:-0500", "TZOFFSETTO:-0600"),
            EASTERN.replace("-0400", "-0460"),
            EASTERN.replace("BYMONTH=3", "BYMONTH=3;UNTIL=20260310T040000Z"),
            EASTERN.replace("BYMONTH=3", "BYMONTH=3,4"),
            EASTERN.replace("DTSTART:1601", "DTSTART:2030"),
            EASTERN.replace("BEGIN:DAYLIGHT", "BEGIN:DAYLIGHT\r\nRDATE:20260313T020000"),
            EASTERN.replace("DTSTART:", "DTSTART;TZID=UTC:"),
            EASTERN.replace("TZOFFSETTO:", "TZOFFSETTO:-0400\r\nTZOFFSETTO:"),
            format!("{EASTERN}{EASTERN}"),
            format!(
                "{EASTERN}{}",
                EASTERN.replace("Eastern Standard Time", "America/New_York")
            ),
        ] {
            assert!(
                parse(&calendar(MEETING, &zone), Source::File).is_err(),
                "{zone}"
            );
        }
    }

    #[test]
    fn fixed_windows_offset_checks_the_whole_year() {
        let zone = concat!(
            "BEGIN:VTIMEZONE\r\nTZID:India Standard Time\r\nBEGIN:STANDARD\r\n",
            "DTSTART:16010101T000000\r\nTZOFFSETFROM:+0530\r\nTZOFFSETTO:+0530\r\n",
            "END:STANDARD\r\nEND:VTIMEZONE\r\n"
        );
        let india = MEETING.replace("Eastern Standard Time", "India Standard Time");
        assert!(parse(&calendar(&india, zone), Source::File).is_ok());
        let fixed_eastern = zone
            .replace("India Standard Time", "Eastern Standard Time")
            .replace("+0530", "-0500");
        assert!(parse(&calendar(MEETING, &fixed_eastern), Source::File).is_err());
    }

    #[test]
    fn file_time_parameters_are_checked_for_iana_names_too() {
        for field in [
            "DTSTART;TZID=America/New_York:20260302T090000Z",
            "DTSTART;VALUE=DATE;TZID=America/New_York:20260302",
            "DTSTART;TZID=America/New_York;TZID=America/New_York:20260302T090000",
        ] {
            let end = if field.contains("VALUE=DATE") {
                "DTEND;VALUE=DATE:20260303"
            } else {
                "DTEND;TZID=America/New_York:20260302T100000"
            };
            assert!(parse(&calendar(&format!("{field}\r\n{end}"), ""), Source::File).is_err());
        }
    }
}
