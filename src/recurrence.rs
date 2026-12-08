use chrono::{Datelike, NaiveDate, Weekday};
use rrule::RRuleSet;
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub(crate) struct Repeat {
    pub frequency: Frequency,
    pub interval: u16,
    #[serde(default)]
    pub weekdays: Vec<Day>,
    #[serde(default)]
    pub month_mode: MonthMode,
    pub end: RepeatEnd,
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub(crate) enum Frequency {
    Daily,
    Weekly,
    Monthly,
    Yearly,
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "UPPERCASE")]
pub(crate) enum Day {
    Mo,
    Tu,
    We,
    Th,
    Fr,
    Sa,
    Su,
}

impl Day {
    fn ical(self) -> &'static str {
        match self {
            Self::Mo => "MO",
            Self::Tu => "TU",
            Self::We => "WE",
            Self::Th => "TH",
            Self::Fr => "FR",
            Self::Sa => "SA",
            Self::Su => "SU",
        }
    }
}

impl From<Weekday> for Day {
    fn from(value: Weekday) -> Self {
        match value {
            Weekday::Mon => Self::Mo,
            Weekday::Tue => Self::Tu,
            Weekday::Wed => Self::We,
            Weekday::Thu => Self::Th,
            Weekday::Fri => Self::Fr,
            Weekday::Sat => Self::Sa,
            Weekday::Sun => Self::Su,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub(crate) enum MonthMode {
    #[default]
    Date,
    Weekday,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "camelCase", deny_unknown_fields)]
pub(crate) enum RepeatEnd {
    Never,
    Date { date: NaiveDate },
    Count { count: u16 },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum RepeatError {
    Invalid,
    WorkLimit,
}

impl Repeat {
    // The date-only rule enumerates civil dates. Calendar applies the original
    // wall time, timezone and fold to each date before counting an occurrence.
    pub(crate) fn date_rule(&self, start: NaiveDate) -> Result<String, RepeatError> {
        if !(1..=366).contains(&self.interval)
            || self.weekdays.len() > 7
            || self
                .weekdays
                .iter()
                .enumerate()
                .any(|(i, day)| self.weekdays[..i].contains(day))
            || (!self.weekdays.is_empty()
                && !matches!(self.frequency, Frequency::Daily | Frequency::Weekly))
            || (self.month_mode != MonthMode::Date && self.frequency != Frequency::Monthly)
            || matches!(self.end, RepeatEnd::Count { count: 0 })
            || matches!(self.end, RepeatEnd::Date { date } if date < start)
        {
            return Err(RepeatError::Invalid);
        }
        let frequency = match self.frequency {
            Frequency::Daily => "DAILY",
            Frequency::Weekly => "WEEKLY",
            Frequency::Monthly => "MONTHLY",
            Frequency::Yearly => "YEARLY",
        };
        let mut rule = format!("FREQ={frequency};INTERVAL={}", self.interval);
        if self.month_mode == MonthMode::Weekday {
            let ordinal = (start.day() - 1) / 7 + 1;
            rule.push_str(&format!(
                ";BYDAY={ordinal}{}",
                Day::from(start.weekday()).ical()
            ));
        } else if !self.weekdays.is_empty() {
            let selected: Vec<_> = self.weekdays.iter().map(|day| day.ical()).collect();
            rule.push_str(&format!(";BYDAY={}", selected.join(",")));
        }
        Ok(rule)
    }

    pub(crate) fn validate(&self, start: NaiveDate) -> Result<(), RepeatError> {
        if !(1900..=2199).contains(&start.year())
            || (!self.weekdays.is_empty() && !self.weekdays.contains(&Day::from(start.weekday())))
        {
            return Err(RepeatError::Invalid);
        }
        self.date_rule(start)?;
        Ok(())
    }

    // Returns the ordinal of each valid occurrence so splitting a count-limited
    // series can keep its remaining count. The caller shares one work budget
    // across every series examined in a request.
    pub(crate) fn visit(
        &self,
        start: NaiveDate,
        through: NaiveDate,
        work: &mut usize,
        mut accept: impl FnMut(NaiveDate, u32) -> bool,
    ) -> Result<(), RepeatError> {
        self.validate(start)?;
        if through < start {
            return Ok(());
        }
        let through = match self.end {
            RepeatEnd::Date { date } => date.min(through),
            _ => through,
        };
        let set: RRuleSet = format!(
            "DTSTART:{}T000000Z\nRRULE:{};UNTIL={}T235959Z",
            start.format("%Y%m%d"),
            self.date_rule(start)?,
            through.format("%Y%m%d")
        )
        .parse()
        .map_err(|_| RepeatError::Invalid)?;
        let mut count = 0;
        for candidate in &set.limit() {
            *work = work.checked_sub(1).ok_or(RepeatError::WorkLimit)?;
            if accept(candidate.date_naive(), count + 1) {
                count += 1;
                if matches!(self.end, RepeatEnd::Count { count: limit } if count == u32::from(limit))
                {
                    break;
                }
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dates(start: &str, rule: serde_json::Value, end: &str) -> Vec<String> {
        let repeat: Repeat = serde_json::from_value(rule).unwrap();
        let mut actual = Vec::new();
        repeat
            .visit(
                start.parse().unwrap(),
                end.parse().unwrap(),
                &mut 300,
                |date, _| {
                    actual.push(date.to_string());
                    true
                },
            )
            .unwrap();
        actual
    }

    #[test]
    fn every_other_day_and_weekdays_honor_count_and_end_date() {
        assert_eq!(
            dates(
                "2026-03-09",
                serde_json::json!({
                    "frequency":"daily", "interval":2, "end":{"kind":"count","count":3}
                }),
                "2026-05-01"
            ),
            ["2026-03-09", "2026-03-11", "2026-03-13"]
        );
        assert_eq!(
            dates(
                "2026-03-12",
                serde_json::json!({
                    "frequency":"weekly", "interval":1, "weekdays":["MO","TU","WE","TH","FR"],
                    "end":{"kind":"date","date":"2026-03-16"}
                }),
                "2026-03-30"
            ),
            ["2026-03-12", "2026-03-13", "2026-03-16"]
        );
    }

    #[test]
    fn monthly_ordinal_and_missing_month_date_follow_the_civil_calendar() {
        assert_eq!(
            dates(
                "2026-01-12",
                serde_json::json!({
                    "frequency":"monthly", "interval":1, "monthMode":"weekday", "end":{"kind":"never"}
                }),
                "2026-03-31"
            ),
            ["2026-01-12", "2026-02-09", "2026-03-09"]
        );
        assert_eq!(
            dates(
                "2026-01-31",
                serde_json::json!({
                    "frequency":"monthly", "interval":1, "end":{"kind":"never"}
                }),
                "2026-03-31"
            ),
            ["2026-01-31", "2026-03-31"]
        );
    }

    #[test]
    fn rejected_instances_do_not_consume_the_count() {
        let rule: Repeat = serde_json::from_value(serde_json::json!({
            "frequency":"daily","interval":1,"end":{"kind":"count","count":2}
        }))
        .unwrap();
        let mut valid = Vec::new();
        rule.visit(
            "2026-03-07".parse().unwrap(),
            "2026-03-12".parse().unwrap(),
            &mut 10,
            |date, ordinal| {
                if date.day() == 8 {
                    return false;
                }
                valid.push((date.day(), ordinal));
                true
            },
        )
        .unwrap();
        assert_eq!(valid, [(7, 1), (9, 2)]);
    }
}
