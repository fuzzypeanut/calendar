//! Validate the small VTIMEZONE subset used by Outlook file exports.
//! Store only the mapped IANA schedule after checking the embedded definition.
use super::{Details, Fault, INVALID, UNSUPPORTED};
use chrono::{Datelike, Duration, NaiveDate, NaiveDateTime, Offset, TimeZone};
use chrono_tz::Tz;
use ical::parser::ical::component::{
    IcalTimeZone, IcalTimeZoneTransition as Transition, IcalTimeZoneTransitionType as Kind,
};
use rrule::{Frequency, NWeekday, RRule, Unvalidated};

use crate::{event::Bounds, recurrence::RepeatEnd};

fn offset(raw: &str) -> Result<i32, Fault> {
    let [sign @ (b'+' | b'-'), h, hh, m, mm] = *raw.as_bytes() else {
        return Err(UNSUPPORTED);
    };
    if ![h, hh, m, mm].iter().all(u8::is_ascii_digit) || raw == "-0000" {
        return Err(UNSUPPORTED);
    }
    let hours = (h - b'0') * 10 + (hh - b'0');
    let minutes = (m - b'0') * 10 + (mm - b'0');
    if hours > 23 || minutes > 59 {
        return Err(UNSUPPORTED);
    }
    let seconds = i32::from(hours) * 3600 + i32::from(minutes) * 60;
    Ok(if sign == b'-' { -seconds } else { seconds })
}

fn annual_date(raw: &str, year: i32) -> Result<NaiveDate, Fault> {
    // No UNTIL, COUNT, INTERVAL, additional dates or other modifiers.
    // The rrule parser panics on some text that is not ASCII.
    if raw.len() > 100
        || !raw.is_ascii()
        || raw.split(';').count() != 3
        || !raw.split(';').all(|field| {
            matches!(
                field.split_once('='),
                Some(("FREQ" | "BYMONTH" | "BYDAY" | "BYMONTHDAY", _))
            )
        })
    {
        return Err(UNSUPPORTED);
    }
    let rule: RRule<Unvalidated> = raw.parse().map_err(|_| UNSUPPORTED)?;
    let [month] = rule.get_by_month() else {
        return Err(UNSUPPORTED);
    };
    if rule.get_freq() != Frequency::Yearly {
        return Err(UNSUPPORTED);
    }
    let month = u32::from(*month);
    if !(1..=12).contains(&month) {
        return Err(UNSUPPORTED);
    }
    match (rule.get_by_weekday(), rule.get_by_month_day()) {
        ([NWeekday::Nth(n, day)], []) => {
            let nth = |index| NaiveDate::from_weekday_of_month_opt(year, month, *day, index);
            match *n {
                -1 => nth(5).or_else(|| nth(4)),
                1..=4 => nth(*n as u8),
                _ => None,
            }
        }
        ([], [day @ 1..=31]) => NaiveDate::from_ymd_opt(year, month, *day as u32),
        _ => None,
    }
    .ok_or(UNSUPPORTED)
}

// A transition's local onset is expressed in the offset in effect immediately
// before the change, even when the clock jumps over that local time.
fn transition(t: &Transition, year: i32) -> Result<(NaiveDateTime, i32, i32), Fault> {
    let mut start = None;
    let mut from = None;
    let mut to = None;
    let mut rule = None;
    for field in &t.properties {
        let slot = match field.name.as_str() {
            "DTSTART" => &mut start,
            "TZOFFSETFROM" => &mut from,
            "TZOFFSETTO" => &mut to,
            "RRULE" => &mut rule,
            "TZNAME" | "COMMENT" => continue,
            _ => return Err(UNSUPPORTED),
        };
        if field.params.is_some()
            || slot
                .replace(field.value.as_deref().ok_or(INVALID)?)
                .is_some()
        {
            return Err(UNSUPPORTED);
        }
    }
    let from = offset(from.ok_or(UNSUPPORTED)?)?;
    let to = offset(to.ok_or(UNSUPPORTED)?)?;
    let start = NaiveDateTime::parse_from_str(start.ok_or(UNSUPPORTED)?, "%Y%m%dT%H%M%S")
        .map_err(|_| UNSUPPORTED)?;
    let local = match rule {
        None if from == to => start,
        Some(rule) if from != to && annual_date(rule, start.year())? == start.date() => {
            annual_date(rule, year)?.and_time(start.time())
        }
        _ => return Err(UNSUPPORTED),
    };
    if local < start || start.year() > year {
        return Err(UNSUPPORTED);
    }
    Ok((local - Duration::seconds(i64::from(from)), from, to))
}

pub(super) fn verify(
    zone: Tz,
    definition: &IcalTimeZone,
    year: i32,
    work: &mut usize,
) -> Result<(), Fault> {
    if !(1900..=2199).contains(&year) {
        return Err(UNSUPPORTED);
    }
    // Bound work across all zones and events in the file. Each (TZID, year)
    // is checked once, including years crossed by a recurring event.
    *work = work.checked_sub(366).ok_or(UNSUPPORTED)?;
    let actual = |utc| zone.offset_from_utc_datetime(&utc).fix().local_minus_utc();
    let mut day = NaiveDate::from_ymd_opt(year, 1, 1)
        .ok_or(UNSUPPORTED)?
        .and_hms_opt(0, 0, 0)
        .unwrap();
    let (first, second) = match definition.transitions.as_slice() {
        [one] if matches!(one.transition, Kind::STANDARD) => {
            let fixed = transition(one, year)?;
            if fixed.1 != fixed.2 || fixed.0 > day {
                return Err(UNSUPPORTED);
            }
            (fixed, fixed)
        }
        [a, b]
            if matches!(
                (&a.transition, &b.transition),
                (Kind::STANDARD, Kind::DAYLIGHT) | (Kind::DAYLIGHT, Kind::STANDARD)
            ) =>
        {
            let a = transition(a, year)?;
            let b = transition(b, year)?;
            if a.1 == a.2 || a.1 != b.2 || b.1 != a.2 {
                return Err(UNSUPPORTED);
            }
            for (instant, from, to) in [a, b] {
                if actual(instant - Duration::seconds(1)) != from || actual(instant) != to {
                    return Err(UNSUPPORTED);
                }
            }
            if a.0 < b.0 { (a, b) } else { (b, a) }
        }
        _ => return Err(UNSUPPORTED),
    };
    while day.year() == year {
        let expected = if day < first.0 || day >= second.0 {
            first.1
        } else {
            first.2
        };
        if actual(day) != expected {
            return Err(UNSUPPORTED);
        }
        day += Duration::days(1);
    }
    Ok(())
}

pub(super) fn last_year(event: &Details, work: &mut usize) -> Result<i32, Fault> {
    let Bounds::Timed(_, end) = event.time_bounds().map_err(|_| INVALID)? else {
        return Err(UNSUPPORTED);
    };
    let first_end = end
        .with_timezone(&event.timezone().ok_or(UNSUPPORTED)?)
        .date_naive();
    let Some(rule) = &event.repeat else {
        return Ok(first_end.year());
    };
    let last = match rule.end {
        RepeatEnd::Never => return Err(UNSUPPORTED),
        RepeatEnd::Date { date } => date,
        RepeatEnd::Count { count } => {
            let mut last = None;
            let through = NaiveDate::from_ymd_opt(2199, 12, 31).unwrap();
            rule.visit(event.date(), through, work, |date, ordinal| {
                // A local time in a gap does not consume a native recurrence.
                if event.on_date(date).and_then(|e| e.time_bounds()).is_err() {
                    return false;
                }
                if ordinal == u32::from(count) {
                    last = Some(date);
                }
                true
            })
            .map_err(|_| UNSUPPORTED)?;
            last.ok_or(UNSUPPORTED)?
        }
    };
    Ok(last
        .checked_add_signed(first_end - event.date())
        .ok_or(UNSUPPORTED)?
        .year())
}
