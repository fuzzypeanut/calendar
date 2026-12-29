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
        let subscribed: Vec<Uuid> = sqlx::query_scalar(
            "SELECT calendar_id FROM calendar_subscriptions WHERE organization_id=$1 AND owner_id=$2",
        ).bind(organization).bind(owner).fetch_all(&mut *db).await?;
        // Right after an import the database has no statistics yet and would compare every event with every exception,
        // which takes a minute at the limit. Without nested loops it takes 30 milliseconds.
        sqlx::query("SET LOCAL enable_nestloop=off").execute(&mut *db).await?;
        let holdings = sqlx::query_as(
            "SELECT e.*,x.* FROM (
                 SELECT count(*) FILTER (WHERE calendar_id IS NOT DISTINCT FROM $3::uuid) AS calendar_events,count(*) AS events
                 FROM calendar_events
                 WHERE organization_id=$1 AND owner_id=$2 AND (calendar_id IS NULL OR calendar_id<>ALL($4))
             ) e, (
                 SELECT count(*) FILTER (WHERE s.calendar_id IS NOT DISTINCT FROM $3::uuid) AS calendar_exceptions,
                     count(*) AS exceptions
                 FROM calendar_event_overrides o JOIN calendar_events s
                     ON (s.organization_id,s.owner_id,s.id)=(o.organization_id,o.owner_id,o.event_id)
                 WHERE o.organization_id=$1 AND o.owner_id=$2 AND (s.calendar_id IS NULL OR s.calendar_id<>ALL($4))
             ) x",
        ).bind(organization).bind(owner).bind(calendar).bind(&subscribed).fetch_one(&mut *db).await?;
        sqlx::query("SET LOCAL enable_nestloop=on").execute(db).await?;
        Ok(holdings)
    }

    /// Like `check`, for a write that only cancels an occurrence. It has twice the room, so that a member who may not
    /// change any further occurrence can still cancel one.
    pub(crate) async fn check_cancelled(
        self, db: &mut PgConnection, organization: &str, owner: Uuid, calendar: Option<Uuid>,
    ) -> Result<(), Fault> {
        self.check_within(db, organization, owner, calendar, 2).await
    }

    /// Refuse a transaction that added something beyond a limit. `self` was read before it wrote. Call this last: it
    /// waits for other writers of the same owner, so that two of them cannot pass the limit together.
    pub(crate) async fn check(
        self, db: &mut PgConnection, organization: &str, owner: Uuid, calendar: Option<Uuid>,
    ) -> Result<(), Fault> {
        self.check_within(db, organization, owner, calendar, 1).await
    }

    async fn check_within(
        self, db: &mut PgConnection, organization: &str, owner: Uuid, calendar: Option<Uuid>, room: i64,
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
        if exceeds(self.calendar_exceptions, after.calendar_exceptions, room * CALENDAR_EXCEPTIONS)
            || exceeds(self.exceptions, after.exceptions, room * MEMBER_EXCEPTIONS)
        {
            return Err(EXCEPTION_LIMIT);
        }
        Ok(())
    }
}
