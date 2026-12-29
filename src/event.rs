use crate::recurrence::Repeat;
use chrono::{DateTime, NaiveDate, NaiveDateTime, Utc};
use chrono_tz::Tz;
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub(crate) struct Details {
    title: String,
    description: String,
    location: String,
    when: Schedule,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) repeat: Option<Repeat>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) calendar_id: Option<uuid::Uuid>,
    #[serde(default)]
    pub(crate) availability: Availability,
    #[serde(default)]
    pub(crate) status: EventStatus,
    #[serde(default)]
    pub(crate) visibility: Visibility,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) attendees: Vec<Attendee>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) reminders: Vec<u16>,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct Attendee {
    pub(crate) email: String,
    pub(crate) role: AttendeeRole,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) account_id: Option<uuid::Uuid>,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub(crate) enum AttendeeRole {
    Required,
    Optional,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "camelCase", deny_unknown_fields)]
pub(crate) enum Visibility {
    #[default]
    Default,
    Private,
    Custom {
        actors: Vec<uuid::Uuid>,
    },
}

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) enum Availability {
    #[default]
    Busy,
    Free,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) enum EventStatus {
    #[default]
    Confirmed,
    Tentative,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(tag = "kind", deny_unknown_fields, rename_all = "camelCase")]
enum Schedule {
    Timed {
        start: NaiveDateTime,
        end: NaiveDateTime,
        timezone: Tz,
        #[serde(default, rename = "startFold")]
        start_fold: Fold,
        #[serde(default, rename = "endFold")]
        end_fold: Fold,
    },
    AllDay {
        start: NaiveDate,
        end: NaiveDate,
    },
}

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) enum Fold {
    #[default]
    Earlier,
    Later,
}

pub(crate) enum Bounds {
    Timed(DateTime<Utc>, DateTime<Utc>),
    AllDay(NaiveDate, NaiveDate),
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum InvalidEvent {
    Details,
    NonexistentLocalTime,
    Range,
}

impl Details {
    /// What this event uses of an answer: at least its memory and its JSON text, in which escaped characters are longer.
    pub(crate) fn weight(&self) -> usize {
        // 128 for the fields around it: identifiers, revision and times.
        128 + size_of::<Self>() + self.attendees.len() * size_of::<Attendee>() + crate::capacity::json_length(self)
    }

    pub(crate) fn matches(&self, query: &str) -> bool {
        [&self.title, &self.description, &self.location]
            .iter()
            .any(|field| field.to_lowercase().contains(query))
    }

    pub(crate) fn permitted(
        &self,
        actor: uuid::Uuid,
        access: crate::sharing::Access,
    ) -> crate::sharing::Access {
        use crate::sharing::Access;
        if access == Access::Owner {
            return access;
        }
        match &self.visibility {
            Visibility::Default => access,
            Visibility::Custom { actors } if actors.contains(&actor) => access,
            _ => Access::Availability,
        }
    }

    pub(crate) fn project(
        &mut self,
        access: crate::sharing::Access,
        bounds: Option<(DateTime<Utc>, DateTime<Utc>)>,
    ) -> bool {
        use crate::sharing::Access;
        if access != Access::Owner {
            self.attendees.clear();
            self.reminders.clear();
        }
        self.visibility = Visibility::Default;
        if access >= Access::Full {
            return true;
        }
        if access == Access::Availability {
            if matches!(self.availability, Availability::Free) {
                return false;
            }
            self.title = "Busy".into();
            self.status = EventStatus::Confirmed;
        }
        self.location.clear();
        self.description.clear();
        self.repeat = None;
        if let Some((start, end)) = bounds {
            self.when = Schedule::Timed {
                start: start.naive_utc(),
                end: end.naive_utc(),
                timezone: chrono_tz::UTC,
                start_fold: Fold::Earlier,
                end_fold: Fold::Earlier,
            };
        }
        true
    }

    pub(crate) fn valid_collaboration(&self) -> bool {
        let mut addresses = std::collections::HashSet::new();
        let mut accounts = std::collections::HashSet::new();
        let mut reminders = std::collections::HashSet::new();
        self.attendees.len() <= 50
            && self.attendees.iter().all(|attendee| {
                let email = &attendee.email;
                let Some((local, domain)) = email.split_once('@') else { return false };
                email.len() <= 254 && !local.is_empty() && !domain.is_empty()
                    && !domain.contains('@')
                    && !email.chars().any(|c| c.is_whitespace() || c.is_control())
                    && addresses.insert(email.to_ascii_lowercase())
                    && attendee.account_id.is_none_or(|id| !id.is_nil() && accounts.insert(id))
            })
            && self.reminders.len() <= 5
            && self.reminders.iter().all(|offset| *offset <= 10080 && reminders.insert(offset))
    }

    pub(crate) fn invitation_title(&self, actor: uuid::Uuid) -> &str {
        match self.visibility {
            Visibility::Default => &self.title,
            Visibility::Custom { ref actors } if actors.contains(&actor) => &self.title,
            _ => "Private event",
        }
    }

    pub(crate) fn date(&self) -> NaiveDate {
        match self.when {
            Schedule::Timed { start, .. } => start.date(),
            Schedule::AllDay { start, .. } => start,
        }
    }

    pub(crate) fn on_date(&self, date: NaiveDate) -> Result<Self, InvalidEvent> {
        let mut occurrence = self.clone();
        occurrence.when = self.schedule_on(date)?;
        Ok(occurrence)
    }

    /// The times of one occurrence, without a copy of the texts. A series can have thousands of occurrences.
    pub(crate) fn bounds_on(&self, date: NaiveDate) -> Result<Bounds, InvalidEvent> {
        self.schedule_on(date)?.bounds()
    }

    fn schedule_on(&self, date: NaiveDate) -> Result<Schedule, InvalidEvent> {
        let mut when = self.when.clone();
        let shift = date - self.date();
        match &mut when {
            Schedule::Timed { start, end, .. } => {
                *start = start.checked_add_signed(shift).ok_or(InvalidEvent::Range)?;
                *end = end.checked_add_signed(shift).ok_or(InvalidEvent::Range)?;
            }
            Schedule::AllDay { start, end } => {
                *start = start.checked_add_signed(shift).ok_or(InvalidEvent::Range)?;
                *end = end.checked_add_signed(shift).ok_or(InvalidEvent::Range)?;
            }
        }
        Ok(when)
    }

    pub(crate) fn bounds(&self) -> Result<Bounds, InvalidEvent> {
        if self.title.trim().is_empty()
            || self.title.chars().count() > 256
            || matches!(&self.visibility, Visibility::Custom { actors } if actors.is_empty() || actors.len() > 50 || actors.iter().any(uuid::Uuid::is_nil))
            || self.location.chars().count() > 512
            || self.description.chars().count() > 8192
            || [&self.title, &self.location, &self.description]
                .iter()
                .any(|value| value.contains('\0'))
        {
            return Err(InvalidEvent::Details);
        }
        self.time_bounds()
    }

    pub(crate) fn time_bounds(&self) -> Result<Bounds, InvalidEvent> {
        self.when.bounds()
    }
}

impl Schedule {
    fn bounds(&self) -> Result<Bounds, InvalidEvent> {
        match self {
            Schedule::Timed {
                start,
                end,
                timezone,
                start_fold,
                end_fold,
            } => {
                let start = instant(*start, *timezone, start_fold)?;
                let end = instant(*end, *timezone, end_fold)?;
                ordered(start, end).map(|()| Bounds::Timed(start, end))
            }
            Schedule::AllDay { start, end } => {
                ordered(*start, *end).map(|()| Bounds::AllDay(*start, *end))
            }
        }
    }
}

fn ordered<T: Ord>(start: T, end: T) -> Result<(), InvalidEvent> {
    if start >= end {
        return Err(InvalidEvent::Range);
    }
    Ok(())
}

pub(crate) fn instant(local: NaiveDateTime, timezone: Tz, fold: &Fold) -> Result<DateTime<Utc>, InvalidEvent> {
    use chrono::TimeZone;
    let result = timezone.from_local_datetime(&local);
    match fold {
        Fold::Earlier => result.earliest(),
        Fold::Later => result.latest(),
    }
    .map(|value| value.to_utc())
    .ok_or(InvalidEvent::NonexistentLocalTime)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spring_gaps_are_rejected_and_autumn_folds_select_distinct_instants() {
        for (timezone, gap, repeated) in [
            (
                chrono_tz::America::New_York,
                "2026-03-08T02:30:00",
                "2026-11-01T01:30:00",
            ),
            (
                chrono_tz::Europe::Berlin,
                "2026-03-29T02:30:00",
                "2026-10-25T02:30:00",
            ),
        ] {
            assert_eq!(
                instant(gap.parse().unwrap(), timezone, &Fold::Earlier),
                Err(InvalidEvent::NonexistentLocalTime)
            );
            let earlier = instant(repeated.parse().unwrap(), timezone, &Fold::Earlier).unwrap();
            let later = instant(repeated.parse().unwrap(), timezone, &Fold::Later).unwrap();
            assert_eq!(later - earlier, chrono::TimeDelta::hours(1));
        }
    }

    #[test]
    fn timed_until_skips_only_unusable_terminal_dates() {
        for (start, end, cutoff, expected) in [
            ("02:30", "03:30", "2025-03-09", "20250308T073000Z"),
            ("01:30", "02:30", "2025-03-09", "20250308T063000Z"),
            ("01:30", "03:30", "2025-03-09", "20250309T063000Z"),
            ("02:30", "03:30", "2025-03-10", "20250310T063000Z"),
        ] {
            let details: Details = serde_json::from_value(serde_json::json!({
                "title": "Clock change", "description": "", "location": "",
                "when":{"kind":"timed", "timezone":"America/New_York",
                        "start":format!("2025-03-02T{start}:00"), "end":format!("2025-03-02T{end}:00")},
                "repeat":{"frequency":"weekly", "interval":1, "end":{"kind":"date","date":cutoff}}
            }))
            .unwrap();
            let rule = details.mail_rule().ok().flatten().unwrap();
            assert!(rule.ends_with(&format!(";UNTIL={expected}")), "{rule}");
        }
    }

    #[test]
    fn all_day_events_keep_exclusive_dates_independent_of_dst() {
        let details: Details = serde_json::from_value(serde_json::json!({
            "title": "Trip", "description": "", "location": "",
            "when": {"kind": "allDay", "start": "2026-03-08", "end": "2026-03-09"}
        }))
        .unwrap();
        assert!(matches!(details.bounds(), Ok(Bounds::AllDay(start, end))
            if (end - start).num_days() == 1));
    }
}

impl Details {
    pub(crate) fn title(&self) -> &str { &self.title }
    pub(crate) fn description(&self) -> &str { &self.description }
    pub(crate) fn location(&self) -> &str { &self.location }

    pub(crate) fn timezone(&self) -> Option<Tz> {
        match self.when {
            Schedule::Timed { timezone, .. } => Some(timezone),
            Schedule::AllDay { .. } => None,
        }
    }

    pub(crate) fn ical_times(&self, start: DateTime<Utc>, end: DateTime<Utc>) -> Result<(String,String), crate::Fault> {
        if let Schedule::Timed { start, end, timezone, .. } = &self.when
            && self.repeat.is_some() {
            return Ok((format!("DTSTART;TZID={timezone}:{}",start.format("%Y%m%dT%H%M%S")),
                       format!("DTEND;TZID={timezone}:{}",end.format("%Y%m%dT%H%M%S"))));
        }
        Ok((format!("DTSTART:{}",start.format("%Y%m%dT%H%M%SZ")),
            format!("DTEND:{}",end.format("%Y%m%dT%H%M%SZ"))))
    }

    pub(crate) fn mail_rule(&self) -> Result<Option<String>, crate::Fault> {
        use crate::recurrence::RepeatEnd;
        let Some(repeat) = &self.repeat else { return Ok(None) };
        let mut rule = repeat.date_rule(self.date()).map_err(|_| crate::INVALID)?;
        match repeat.end {
            RepeatEnd::Never => {}
            RepeatEnd::Count { count } => rule.push_str(&format!(";COUNT={count}")),
            RepeatEnd::Date { date } => {
                // An inclusive date can fall in a clock gap, even on a day
                // outside BYDAY. Expansion skips a missing start or end.
                // Move only the wire cutoff back to the last usable day.
                let mut day = date;
                let end = loop {
                    match self.bounds_on(day) {
                        Ok(Bounds::AllDay(day, _)) => break day.format("%Y%m%d").to_string(),
                        Ok(Bounds::Timed(start, _)) => break start.format("%Y%m%dT%H%M%SZ").to_string(),
                        Err(InvalidEvent::NonexistentLocalTime) if day > self.date() => {
                            day = day.pred_opt().ok_or(crate::INVALID)?;
                        }
                        Err(_) => return Err(crate::INVALID),
                    }
                };
                rule.push_str(&format!(";UNTIL={end}"));
            }
        }
        Ok(Some(rule))
    }

    pub(crate) fn ical_recurrence(&self, date: NaiveDate, property: &str) -> Result<String,crate::Fault> {
        let event = self.on_date(date).map_err(|_| crate::INVALID)?;
        match event.when {
            Schedule::AllDay { start, .. } => Ok(format!("{property};VALUE=DATE:{}",start.format("%Y%m%d"))),
            Schedule::Timed { start, timezone, .. } =>
                Ok(format!("{property};TZID={timezone}:{}",start.format("%Y%m%dT%H%M%S"))),
        }
    }

    pub(crate) fn ical_occurrence_day(&self, value: &str) -> Option<NaiveDate> {
        if let Schedule::Timed { timezone, .. } = &self.when && value.ends_with('Z') {
            let utc = NaiveDateTime::parse_from_str(value,"%Y%m%dT%H%M%SZ").ok()?.and_utc();
            return Some(utc.with_timezone(timezone).date_naive());
        }
        NaiveDate::parse_from_str(value.get(..8)?,"%Y%m%d").ok()
    }

    pub(crate) fn recurrence_matches(&self, day: NaiveDate, value: &str, zone: Option<&str>) -> bool {
        self.recurrence_matches_bounded(day, value, zone, &mut 5000)
    }

    pub(crate) fn recurrence_matches_bounded(&self, day: NaiveDate, value: &str, zone: Option<&str>, work: &mut usize) -> bool {
        let Some(rule) = &self.repeat else { return false };
        let mut valid = false;
        if rule.visit(self.date(),day,work,|date,_| {
            if date != day { return self.bounds_on(date).is_ok(); }
            valid = self.on_date(date).is_ok_and(|event| match event.when {
                Schedule::AllDay { start, .. } => zone.is_none() && start.format("%Y%m%d").to_string() == value,
                Schedule::Timed { start, timezone, .. } => {
                    zone == Some(timezone.name()) && start.format("%Y%m%dT%H%M%S").to_string() == value
                    || zone.is_none() && matches!(event.time_bounds(),Ok(Bounds::Timed(instant,_)) if instant.format("%Y%m%dT%H%M%SZ").to_string()==value)
                }
            });
            valid
        }).is_err() { return false; }
        valid
    }
}
