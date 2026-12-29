use std::{collections::HashSet, net::IpAddr, path::Path, sync::Arc, time::Duration};

use axum::{
    Json,
    extract::State,
    http::{HeaderMap, StatusCode},
};
use chrono::{DateTime, Utc};
use fuzzypeanut_sdk::Access;
use reqwest::{Client, Url};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use sqlx::{PgConnection, types::Json as DbJson};
use uuid::Uuid;

use crate::{
    App, Fault, INVALID, actor,
    interchange_import::{self, Imported, stored_bounds},
};

const DIRECTORY: &str = "/run/fp/application/egress/calendar-subscriptions.json";
const BYTE_LIMIT: usize = 240 * 1024;
const FORBIDDEN: Fault = Fault(
    StatusCode::FORBIDDEN,
    "SUBSCRIPTION_DESTINATION_DENIED",
    "This subscription destination is not available.",
);
const READONLY: Fault = Fault(
    StatusCode::FORBIDDEN,
    "SUBSCRIPTION_READ_ONLY",
    "This subscribed calendar is read-only.",
);

#[derive(Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct Settings {
    destinations: Vec<Destination>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct Destination {
    origin: String,
    address: IpAddr,
    ca: Option<String>,
}

#[derive(Default)]
pub(crate) struct Policy {
    destinations: Vec<(Url, Client)>,
}

fn source(value: &str) -> Option<Url> {
    if value.len() > 2048 {
        return None;
    }
    let parsed = Url::parse(value).ok()?;
    (parsed.scheme() == "https"
        && parsed
            .host_str()
            .is_some_and(|host| host.parse::<IpAddr>().is_err() && !host.starts_with('['))
        && parsed.username().is_empty()
        && parsed.password().is_none()
        && parsed.fragment().is_none())
    .then_some(parsed)
}

impl Policy {
    pub(crate) fn load() -> anyhow::Result<Self> {
        let file = match std::fs::read(Path::new(DIRECTORY)) {
            Ok(bytes) => bytes,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                return Ok(Self::default());
            }
            Err(error) => return Err(error.into()),
        };
        let settings: Settings = serde_json::from_slice(&file)?;
        anyhow::ensure!(
            settings.destinations.len() <= 32,
            "Calendar subscription policy has too many origins"
        );
        let mut destinations = Vec::new();
        let mut origins = HashSet::new();
        for entry in settings.destinations {
            let origin = source(&entry.origin)
                .ok_or_else(|| anyhow::anyhow!("Invalid subscription origin"))?;
            anyhow::ensure!(
                origin.path() == "/" && origin.query().is_none(),
                "Only HTTPS origins can be admitted"
            );
            anyhow::ensure!(
                !entry.address.is_unspecified() && !entry.address.is_multicast(),
                "Invalid subscription address"
            );
            anyhow::ensure!(
                origins.insert(origin.origin()),
                "Duplicate subscription origin"
            );
            let mut builder = Client::builder()
                .redirect(reqwest::redirect::Policy::none())
                .no_proxy()
                .https_only(true)
                .timeout(Duration::from_secs(12))
                .resolve(
                    origin.host_str().unwrap_or_default(),
                    (entry.address, origin.port_or_known_default().unwrap_or(443)).into(),
                );
            if let Some(ca) = entry.ca {
                builder =
                    builder.add_root_certificate(reqwest::Certificate::from_pem(ca.as_bytes())?);
            }
            destinations.push((origin, builder.build()?));
        }
        Ok(Self { destinations })
    }

    fn client(&self, url: &Url) -> Option<&Client> {
        self.destinations
            .iter()
            .find(|(admitted, _)| admitted.origin() == url.origin())
            .map(|(_, client)| client)
    }

    async fn download(&self, value: &str) -> Result<Vec<Imported>, &'static str> {
        let url = source(value).ok_or("destinationUnavailable")?;
        let client = self.client(&url).ok_or("destinationUnavailable")?;
        let mut reply = client
            .get(url)
            .header(reqwest::header::ACCEPT, "text/calendar")
            .send()
            .await
            .map_err(|_| "downloadFailed")?;
        if !reply.status().is_success()
            || reply
                .content_length()
                .is_some_and(|length| length > BYTE_LIMIT as u64)
        {
            return Err("downloadFailed");
        }
        let mut data = Vec::new();
        while let Some(chunk) = reply.chunk().await.map_err(|_| "downloadFailed")? {
            if data.len().saturating_add(chunk.len()) > BYTE_LIMIT {
                return Err("downloadFailed");
            }
            data.extend_from_slice(&chunk);
        }
        let decoded = std::str::from_utf8(&data).map_err(|_| "unsupportedCalendar")?;
        interchange_import::parse(decoded, interchange_import::Source::Subscription).map_err(|_| "unsupportedCalendar")
    }
}

#[derive(Deserialize)]
#[serde(tag = "operation", rename_all = "camelCase", deny_unknown_fields)]
pub(crate) enum Change {
    Add {
        id: Uuid,
        name: String,
        url: String,
        minutes: i32,
    },
    Interval {
        id: Uuid,
        minutes: i32,
    },
    Refresh {
        id: Uuid,
    },
    Remove {
        id: Uuid,
    },
}

#[derive(Serialize, sqlx::FromRow)]
#[serde(rename_all = "camelCase")]
struct Subscription {
    id: Uuid,
    name: String,
    minutes: i32,
    refreshed_at: Option<DateTime<Utc>>,
    last_error: Option<String>,
    paused: bool,
}

pub(crate) async fn check_writable(
    db: &mut PgConnection,
    organization: &str,
    owner: Uuid,
    calendar: Option<Uuid>,
) -> Result<(), Fault> {
    if let Some(id) = calendar {
        let readonly: bool = sqlx::query_scalar(
            "SELECT EXISTS(SELECT 1 FROM calendar_subscriptions WHERE organization_id=$1 AND owner_id=$2 AND calendar_id=$3)",
        ).bind(organization).bind(owner).bind(id).fetch_one(db).await?;
        if readonly {
            return Err(READONLY);
        }
    }
    Ok(())
}

pub(crate) async fn list(
    State(app): State<Arc<App>>,
    headers: HeaderMap,
) -> Result<Json<Value>, Fault> {
    let who = actor(&app, &headers).await?;
    let items: Vec<Subscription> = sqlx::query_as(
        "SELECT s.calendar_id AS id,c.name,s.interval_minutes AS minutes,s.refreshed_at,s.last_error,s.denied_at IS NOT NULL AS paused
         FROM calendar_subscriptions s JOIN calendars c USING (organization_id,owner_id)
         WHERE c.id=s.calendar_id AND s.organization_id=$1 AND s.owner_id=$2 ORDER BY c.name,c.id LIMIT 100",
    ).bind(&who.organization_id).bind(who.sub).fetch_all(&app.db).await?;
    Ok(Json(
        json!({"enabled":!app.subscriptions.destinations.is_empty(),"items":items}),
    ))
}

pub(crate) async fn change(
    State(app): State<Arc<App>>,
    headers: HeaderMap,
    body: Result<Json<Change>, axum::extract::rejection::JsonRejection>,
) -> Result<Json<Value>, Fault> {
    let who = actor(&app, &headers).await?;
    let Json(change) = body.map_err(|_| INVALID)?;
    let mut tx = app.db.begin().await?;
    let (id, operation, affected) = match change {
        Change::Add {
            id,
            name,
            url,
            minutes,
        } => {
            let name = name.trim();
            if id.is_nil()
                || name.is_empty()
                || name.chars().count() > 80
                || name.chars().any(char::is_control)
                || !(15..=10080).contains(&minutes)
            {
                return Err(INVALID);
            }
            let url = source(&url).ok_or(FORBIDDEN)?;
            app.subscriptions.client(&url).ok_or(FORBIDDEN)?;
            sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended($1,0))")
                .bind(format!("{}/{}", who.organization_id, who.sub))
                .execute(&mut *tx)
                .await?;
            let count: i64 = sqlx::query_scalar(
                "SELECT count(*) FROM calendars WHERE organization_id=$1 AND owner_id=$2",
            )
            .bind(&who.organization_id)
            .bind(who.sub)
            .fetch_one(&mut *tx)
            .await?;
            if count >= 100 {
                return Err(crate::routes::RESULT_LIMIT);
            }
            let created = sqlx::query(
                "INSERT INTO calendars (organization_id,owner_id,id,name,color) VALUES ($1,$2,$3,$4,'#23716c') ON CONFLICT DO NOTHING",
            ).bind(&who.organization_id).bind(who.sub).bind(id).bind(name).execute(&mut *tx).await?;
            if created.rows_affected() == 0 {
                let identical: bool = sqlx::query_scalar(
                    "SELECT EXISTS(SELECT 1 FROM calendar_subscriptions s JOIN calendars c USING (organization_id,owner_id)
                    WHERE c.id=s.calendar_id AND s.organization_id=$1 AND s.owner_id=$2 AND s.calendar_id=$3
                    AND c.name=$4 AND s.source=$5 AND s.interval_minutes=$6)",
                ).bind(&who.organization_id).bind(who.sub).bind(id).bind(name).bind(url.as_str()).bind(minutes)
                    .fetch_one(&mut *tx).await?;
                return if identical {
                    Ok(Json(json!({"id":id})))
                } else {
                    Err(crate::routes::REPLAY)
                };
            }
            let result = sqlx::query(
                "INSERT INTO calendar_subscriptions (organization_id,owner_id,calendar_id,source,interval_minutes) VALUES ($1,$2,$3,$4,$5)",
            ).bind(&who.organization_id).bind(who.sub).bind(id).bind(url.as_str()).bind(minutes).execute(&mut *tx).await?;
            (id, "create", result.rows_affected())
        }
        Change::Interval { id, minutes } if (15..=10080).contains(&minutes) => {
            let result = sqlx::query(
                "UPDATE calendar_subscriptions SET interval_minutes=$4, next_refresh=coalesce(refreshed_at,now())+make_interval(mins=>$4),fence=NULL
                 WHERE organization_id=$1 AND owner_id=$2 AND calendar_id=$3",
            ).bind(&who.organization_id).bind(who.sub).bind(id).bind(minutes).execute(&mut *tx).await?;
            (id, "update", result.rows_affected())
        }
        Change::Interval { .. } => return Err(INVALID),
        Change::Refresh { id } => {
            let result = sqlx::query(
                "UPDATE calendar_subscriptions SET next_refresh=LEAST(next_refresh, now()), fence=NULL
                 WHERE organization_id=$1 AND owner_id=$2 AND calendar_id=$3 AND (fence IS NULL AND
                   (refreshed_at IS NULL OR refreshed_at < now()-interval '1 minute'))",
            ).bind(&who.organization_id).bind(who.sub).bind(id).execute(&mut *tx).await?;
            (id, "update", result.rows_affected())
        }
        Change::Remove { id } => {
            let deleted = sqlx::query("DELETE FROM calendar_subscriptions WHERE organization_id=$1 AND owner_id=$2 AND calendar_id=$3")
                .bind(&who.organization_id).bind(who.sub).bind(id).execute(&mut *tx).await?;
            if deleted.rows_affected() == 1 {
                sqlx::query("DELETE FROM calendar_events WHERE organization_id=$1 AND owner_id=$2 AND calendar_id=$3")
                    .bind(&who.organization_id).bind(who.sub).bind(id).execute(&mut *tx).await?;
                sqlx::query(
                    "DELETE FROM calendars WHERE organization_id=$1 AND owner_id=$2 AND id=$3",
                )
                .bind(&who.organization_id)
                .bind(who.sub)
                .bind(id)
                .execute(&mut *tx)
                .await?;
            }
            (id, "delete", deleted.rows_affected())
        }
    };
    if affected != 1 {
        return Err(Fault(
            StatusCode::CONFLICT,
            "SUBSCRIPTION_NOT_UPDATED",
            "The subscription was not updated. Reload its current status.",
        ));
    }
    audit(&mut tx, &who.organization_id, who.sub, id, operation).await?;
    tx.commit().await?;
    Ok(Json(json!({"id":id})))
}

async fn audit(
    db: &mut PgConnection,
    organization: &str,
    owner: Uuid,
    calendar: Uuid,
    operation: &str,
) -> Result<(), sqlx::Error> {
    let digest = Sha256::digest(calendar.as_bytes());
    sqlx::query(
        "INSERT INTO calendar_event_changes (organization_id,owner_id,request_id,request_digest,event_id,revision,operation,resource_kind)
         VALUES ($1,$2,$3,$4,$5,1,$6,'calendar.subscription')",
    ).bind(organization).bind(owner).bind(Uuid::new_v4()).bind(&digest[..]).bind(calendar).bind(operation)
        .execute(db).await?;
    Ok(())
}

#[derive(sqlx::FromRow)]
struct Task {
    owner_id: Uuid,
    calendar_id: Uuid,
    source: String,
    fence: Uuid,
}

pub(crate) async fn run(app: Arc<App>) {
    if app.subscriptions.destinations.is_empty() {
        return;
    }
    let mut report = Report::default();
    loop {
        if let Err(error) = refresh_one(&app).await {
            eprintln!("Calendar subscription refresh pending: {error}");
        }
        if let Err(error) = report.write(&app).await {
            eprintln!("Calendar background access: {error}");
        }
        tokio::time::sleep(Duration::from_secs(5)).await;
    }
}

/// Those of the owners who may use Calendar now (PRD 0098). Only the platform's explicit "no" is recorded. Without an
/// answer nothing is refreshed either, but nothing is recorded about the owner. The subscription stays in both cases.
async fn permitted(app: &App, owners: &[Uuid]) -> Vec<Uuid> {
    let (allowed, denied) = answers(app, owners).await;
    if !denied.is_empty() {
        let recorded = sqlx::query(
            "UPDATE calendar_subscriptions SET denied_at=coalesce(denied_at,now()),checked_at=now() WHERE organization_id=$1 AND owner_id=ANY($2)",
        ).bind(&app.organization).bind(&denied).execute(&app.db).await;
        if let Err(error) = recorded {
            eprintln!("Calendar background access: a denial was not recorded: {error}");
        }
    }
    allowed
}

/// The owners that the platform allows and those that it denies. Any other owner got no answer.
async fn answers(app: &App, owners: &[Uuid]) -> (Vec<Uuid>, Vec<Uuid>) {
    let ids: Vec<String> = owners.iter().map(Uuid::to_string).collect();
    let asked: Vec<&str> = ids.iter().map(String::as_str).collect();
    let answers = app.access.check(&app.authorization, &app.organization, &asked).await;
    let with = |access| {
        owners.iter().zip(&ids).filter(|(_, id)| answers.get(*id) == Some(&access)).map(|(owner, _)| *owner).collect::<Vec<_>>()
    };
    (with(Access::Allowed), with(Access::Denied))
}

/// Give a refresh back without a result. It is due at once, but starts only when the owner may use Calendar.
async fn release(app: &App, task: &Task) -> Result<(), sqlx::Error> {
    sqlx::query(
        "UPDATE calendar_subscriptions SET fence=NULL,next_refresh=now()
         WHERE organization_id=$1 AND owner_id=$2 AND calendar_id=$3 AND fence=$4",
    ).bind(&app.organization).bind(task.owner_id).bind(task.calendar_id).bind(task.fence).execute(&app.db).await?;
    Ok(())
}

/// What an administrator needs to notice subscriptions that stand still. It names no member and no calendar.
pub(crate) async fn background(app: &App) -> Result<Value, sqlx::Error> {
    let (paused, since): (i64, Option<DateTime<Utc>>) = sqlx::query_as(
        "SELECT count(DISTINCT owner_id),min(denied_at) FROM calendar_subscriptions WHERE organization_id=$1 AND denied_at IS NOT NULL",
    ).bind(&app.organization).fetch_one(&app.db).await?;
    let platform = app.access.health().await;
    Ok(json!({"pausedMembers":paused,"deniedSince":since,"unansweredChecks":platform.failures,"lastCheckStatus":platform.status}))
}

/// One log line when refreshing stops or starts again for members, and one an hour while it stands still.
#[derive(Default)]
struct Report {
    paused: i64,
    unanswered: bool,
    logged: Option<tokio::time::Instant>,
}

impl Report {
    async fn write(&mut self, app: &App) -> Result<(), sqlx::Error> {
        let state = background(app).await?;
        let paused = state["pausedMembers"].as_i64().unwrap_or(0);
        // One failed check passes unnoticed; repeated ones mean that no subscription is refreshed.
        let unanswered = state["unansweredChecks"].as_u64().unwrap_or(0) > 3;
        let changed = (paused, unanswered) != (self.paused, self.unanswered);
        let hour = Duration::from_secs(3600);
        if changed || ((paused > 0 || unanswered) && self.logged.is_none_or(|at| at.elapsed() >= hour)) {
            if unanswered {
                let status = &state["lastCheckStatus"];
                let advice = if *status == 404 { ". This platform is older than this Calendar: update the platform" } else { "" };
                eprintln!("Calendar background access: the platform does not say who may use Calendar (last status {status}), so no subscription is refreshed{advice}");
            }
            eprintln!(
                "Calendar background access: subscriptions are paused for {paused} member(s) who may not use Calendar now; first denial {}",
                state["deniedSince"].as_str().unwrap_or("none"),
            );
            self.logged = Some(tokio::time::Instant::now());
        }
        (self.paused, self.unanswered) = (paused, unanswered);
        Ok(())
    }
}

async fn refresh_one(app: &App) -> Result<(), sqlx::Error> {
    // A denied owner is asked about again once a minute, by one replica or another.
    let owners: Vec<Uuid> = sqlx::query_scalar(
        "SELECT owner_id FROM calendar_subscriptions WHERE organization_id=$1 AND next_refresh<=now()
         AND (checked_at IS NULL OR denied_at IS NULL OR checked_at<now()-interval '1 minute')
         GROUP BY owner_id ORDER BY min(next_refresh),owner_id LIMIT 100",
    ).bind(&app.organization).fetch_all(&app.db).await?;
    if owners.is_empty() {
        return Ok(());
    }
    let owners = permitted(app, &owners).await;
    // Access that has returned. A denial from the last seconds may be newer than this answer and stays.
    sqlx::query(
        "UPDATE calendar_subscriptions SET denied_at=NULL WHERE organization_id=$1 AND owner_id=ANY($2)
         AND denied_at IS NOT NULL AND checked_at<now()-interval '5 seconds'",
    ).bind(&app.organization).bind(&owners).execute(&app.db).await?;
    let claimed: Option<Task> = sqlx::query_as(
        "WITH due AS (
            SELECT organization_id,owner_id,calendar_id FROM calendar_subscriptions
            WHERE organization_id=$1 AND next_refresh<=now()
              AND denied_at IS NULL AND owner_id=ANY($3)
            ORDER BY next_refresh,calendar_id FOR UPDATE SKIP LOCKED LIMIT 1
         ) UPDATE calendar_subscriptions s SET fence=$2,next_refresh=now()+interval '2 minutes'
         FROM due WHERE (s.organization_id,s.owner_id,s.calendar_id)=(due.organization_id,due.owner_id,due.calendar_id)
         RETURNING s.owner_id,s.calendar_id,s.source,s.fence",
    ).bind(&app.organization).bind(Uuid::new_v4()).bind(&owners).fetch_optional(&app.db).await?;
    let Some(task) = claimed else { return Ok(()) };
    // The database may have kept the claim waiting for longer than the answer holds.
    if permitted(app, &[task.owner_id]).await.is_empty() {
        return release(app, &task).await;
    }
    let owner = task.owner_id.to_string();
    let downloaded = tokio::select! {
        downloaded = app.subscriptions.download(&task.source) => downloaded,
        _ = app.access.lost(&app.authorization, &app.organization, &owner) => return release(app, &task).await,
    };
    let mut tx = app.db.begin().await?;
    let current: Option<Uuid> = sqlx::query_scalar(
        "SELECT fence FROM calendar_subscriptions WHERE organization_id=$1 AND owner_id=$2 AND calendar_id=$3
         AND fence=$4 FOR UPDATE",
    ).bind(&app.organization).bind(task.owner_id).bind(task.calendar_id).bind(task.fence)
        .fetch_optional(&mut *tx).await?;
    if current != Some(task.fence) {
        return Ok(());
    }
    let failure = match downloaded {
        Ok(events) => {
            snapshot(&mut tx, &app.organization, &task, events).await?;
            None
        }
        Err(code) => Some(code),
    };
    sqlx::query(
        "UPDATE calendar_subscriptions SET fence=NULL,next_refresh=now()+make_interval(mins=>interval_minutes),
         refreshed_at=CASE WHEN $4::text IS NULL THEN now() ELSE refreshed_at END,last_error=$4
         WHERE organization_id=$1 AND owner_id=$2 AND calendar_id=$3",
    ).bind(&app.organization).bind(task.owner_id).bind(task.calendar_id).bind(failure).execute(&mut *tx).await?;
    audit(
        &mut tx,
        &app.organization,
        task.owner_id,
        task.calendar_id,
        "update",
    )
    .await?;
    // Access may have ended while a slow server answered or while this waited for a lock. This transaction holds the
    // subscription, so a denial is recorded only after it has ended.
    if answers(app, &[task.owner_id]).await.0.is_empty() {
        tx.rollback().await?;
        permitted(app, &[task.owner_id]).await;
        return release(app, &task).await;
    }
    tx.commit().await?;
    Ok(())
}

async fn snapshot(
    db: &mut PgConnection,
    org: &str,
    task: &Task,
    events: Vec<Imported>,
) -> Result<(), sqlx::Error> {
    let seen: Vec<_> = events.iter().map(|row| row.uid.clone()).collect();
    sqlx::query(
        "DELETE FROM calendar_events WHERE organization_id=$1 AND owner_id=$2 AND calendar_id=$3 AND NOT(ical_uid=ANY($4))",
    ).bind(org).bind(task.owner_id).bind(task.calendar_id).bind(seen).execute(&mut *db).await?;
    for mut event in events {
        event.details.calendar_id = Some(task.calendar_id);
        let (timed, all_day) = stored_bounds(&event.details)
            .map_err(|_| sqlx::Error::Protocol("Invalid subscription event".into()))?;
        let id: Uuid = sqlx::query_scalar(
            "INSERT INTO calendar_events (organization_id,owner_id,id,calendar_id,ical_uid,details,timed,all_day,ical_timezones)
             VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9)
             ON CONFLICT (organization_id,owner_id,calendar_id,ical_uid) WHERE ical_uid IS NOT NULL
             DO UPDATE SET details=excluded.details,timed=excluded.timed,all_day=excluded.all_day,ical_timezones=excluded.ical_timezones,revision=calendar_events.revision+1
             RETURNING id",
        ).bind(org).bind(task.owner_id).bind(Uuid::new_v4()).bind(task.calendar_id).bind(&event.uid)
            .bind(DbJson(event.details)).bind(timed).bind(all_day).bind(DbJson(event.timezones)).fetch_one(&mut *db).await?;
        sqlx::query("DELETE FROM calendar_event_overrides WHERE organization_id=$1 AND owner_id=$2 AND event_id=$3")
            .bind(org).bind(task.owner_id).bind(id).execute(&mut *db).await?;
        for (date, mut details) in event.exceptions {
            if let Some(details) = &mut details {
                details.calendar_id = Some(task.calendar_id);
            }
            let (timed, all_day) = details
                .as_ref()
                .map(stored_bounds)
                .transpose()
                .map_err(|_| sqlx::Error::Protocol("Invalid subscription exception".into()))?
                .unwrap_or_default();
            sqlx::query(
                "INSERT INTO calendar_event_overrides (organization_id,owner_id,event_id,occurrence_date,details,timed,all_day)
                 VALUES ($1,$2,$3,$4,$5,$6,$7)",
            ).bind(org).bind(task.owner_id).bind(id).bind(date).bind(details.map(DbJson))
                .bind(timed).bind(all_day).execute(&mut *db).await?;
        }
    }
    Ok(())
}
