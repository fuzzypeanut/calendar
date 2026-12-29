//! How many events and exceptions a calendar and a member may hold. They bound what one member can add to the
//! database, whoever writes: an editor's events count for the owner of the calendar.
//!
//! What is stored above a limit stays readable, and it can be changed and deleted. Subscribed calendars do not count:
//! a member has at most 100 calendars, and a feed is limited to 240 KiB.
use axum::http::StatusCode;
use sqlx::PgConnection;
use uuid::Uuid;

use crate::Fault;

const CALENDAR_EVENTS: i64 = 10_000;
const MEMBER_EVENTS: i64 = 20_000;
const CALENDAR_EXCEPTIONS: i64 = 20_000;
const MEMBER_EXCEPTIONS: i64 = 40_000;

const EVENT_LIMIT: Fault = Fault(
    StatusCode::CONFLICT,
    "EVENT_LIMIT",
    "There is no room for more events. A calendar holds 10,000 and a member 20,000. Delete events that are no longer needed.",
);
const EXCEPTION_LIMIT: Fault = Fault(
    StatusCode::CONFLICT,
    "EXCEPTION_LIMIT",
    "There is no room for more changed occurrences. A calendar holds 20,000 and a member 40,000. Delete series that are no longer needed.",
);

/// What an owner holds, in one calendar and in total.
#[derive(sqlx::FromRow)]
pub(crate) struct Holdings {
    calendar_events: i64,
    events: i64,
    calendar_exceptions: i64,
    exceptions: i64,
}

impl Holdings {
    pub(crate) async fn read(
        db: &mut PgConnection, organization: &str, owner: Uuid, calendar: Option<Uuid>,
    ) -> Result<Self, Fault> {
        Ok(sqlx::query_as(
            "WITH own AS MATERIALIZED (
                 SELECT e.id,e.calendar_id IS NOT DISTINCT FROM $3::uuid AS here FROM calendar_events e
                 WHERE e.organization_id=$1 AND e.owner_id=$2 AND NOT EXISTS (
                     SELECT 1 FROM calendar_subscriptions s
                     WHERE s.organization_id=$1 AND s.owner_id=$2 AND s.calendar_id=e.calendar_id)
             ), changed AS (
                 SELECT own.here FROM calendar_event_overrides o JOIN own ON own.id=o.event_id
                 WHERE o.organization_id=$1 AND o.owner_id=$2
             )
             SELECT e.*,x.* FROM
                 (SELECT count(*) FILTER (WHERE here) AS calendar_events,count(*) AS events FROM own) e,
                 (SELECT count(*) FILTER (WHERE here) AS calendar_exceptions,count(*) AS exceptions FROM changed) x",
        ).bind(organization).bind(owner).bind(calendar).fetch_one(db).await?)
    }

    /// Refuse a transaction that added something beyond a limit. `self` was read before it wrote. Call this last: it
    /// waits for other writers of the same owner, so that two of them cannot pass the limit together.
    pub(crate) async fn check(
        self, db: &mut PgConnection, organization: &str, owner: Uuid, calendar: Option<Uuid>,
    ) -> Result<(), Fault> {
        sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended($1,0))")
            .bind(format!("calendar-storage:{organization}:{owner}")).execute(&mut *db).await?;
        let after = Self::read(db, organization, owner, calendar).await?;
        let exceeds = |before: i64, after: i64, limit: i64| after > limit && after > before;
        if exceeds(self.calendar_events, after.calendar_events, CALENDAR_EVENTS)
            || exceeds(self.events, after.events, MEMBER_EVENTS)
        {
            return Err(EVENT_LIMIT);
        }
        if exceeds(self.calendar_exceptions, after.calendar_exceptions, CALENDAR_EXCEPTIONS)
            || exceeds(self.exceptions, after.exceptions, MEMBER_EXCEPTIONS)
        {
            return Err(EXCEPTION_LIMIT);
        }
        Ok(())
    }
}
