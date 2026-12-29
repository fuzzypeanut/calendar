use std::sync::Arc;

use axum::{
    Json,
    extract::{Query, State},
    http::{HeaderMap, Method, StatusCode},
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use sha2::{Digest, Sha256};
use sqlx::PgConnection;
use uuid::Uuid;

use crate::{App, Claims, DENIED, Fault, INVALID, UNAVAILABLE, ACTION, PLUGIN, actor};

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq, PartialOrd, Ord)]
#[serde(rename_all = "camelCase")]
pub(crate) enum Access {
    Availability,
    Limited,
    Full,
    Editor,
    Manager,
    Owner,
}

impl Access {
    pub(crate) fn from_value(value: i16) -> Result<Self, Fault> {
        match value {
            1 => Ok(Self::Availability),
            2 => Ok(Self::Limited),
            3 => Ok(Self::Full),
            4 => Ok(Self::Editor),
            5 => Ok(Self::Manager),
            6 => Ok(Self::Owner),
            _ => Err(crate::UNAVAILABLE),
        }
    }

    fn value(self) -> i16 {
        self as i16 + 1
    }
}

#[derive(sqlx::FromRow)]
pub(crate) struct Grant {
    pub(crate) owner_id: Uuid,
    pub(crate) calendar_id: Uuid,
    pub(crate) access: i16,
    pub(crate) name: String,
}

/// The calendars that others share with a member.
#[derive(Default)]
pub(crate) struct Received {
    /// Those that the member's views read, at most 100.
    pub(crate) shown: Vec<Grant>,
    /// Up to 100 further ones, which the views leave out.
    pub(crate) surplus: Vec<Grant>,
    /// There are more than `surplus` holds, or there may be: not every group could be asked about.
    pub(crate) more: bool,
    /// Those that the member has hidden.
    pub(crate) hidden: Vec<Grant>,
}

const SHOWN: usize = 100;
const LISTED: usize = 200;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct GroupDecision {
    matched_group_ids: Vec<String>,
}

/// Ask Authorization in which of at most 32 groups the member is. None: it refused the question, which it also does
/// when a single one of the groups may not be asked about.
async fn ask_groups(app: &App, who: &Claims, group_ids: &[String]) -> Result<Option<Vec<String>>, Fault> {
    let body = serde_json::json!({
        "check": {
            "organizationId": who.organization_id,
            "action": crate::ACTION,
            "resource": {
                "organizationId": who.organization_id, "owner": crate::PLUGIN,
                "type": "platform.route", "id": "personal", "capabilityVersion": "1.0.0"
            }
        },
        "groupIds": group_ids
    });
    let answer: Result<GroupDecision, _> = app.authorization.request(
        Method::POST, "/api/v1/authorization/group-membership/check",
        &who.delegation, Some(&body), None,
    ).await;
    match answer {
        Ok(result) if result.matched_group_ids.iter().all(|id| group_ids.contains(id)) => Ok(Some(result.matched_group_ids)),
        Err(fuzzypeanut_sdk::Error::Api { status: 403, .. }) => Ok(None),
        Err(fuzzypeanut_sdk::Error::Api { status: 401, .. }) => Err(DENIED),
        _ => Err(UNAVAILABLE),
    }
}

/// The groups of a member among those that calendars are shared with.
#[derive(Default)]
pub(crate) struct Groups {
    matched: Vec<String>,
    /// Not every group could be asked about.
    more: bool,
}

/// Ask about any number of groups, with at most `calls` requests. A refused question is asked again in halves, so that
/// a group that may not be asked about hides no other. A group without an answer gives no access.
async fn matching_groups(app: &App, who: &Claims, candidates: &[String], mut calls: usize) -> Result<Groups, Fault> {
    let mut open: Vec<&[String]> = candidates.chunks(32).rev().collect();
    let mut groups = Groups::default();
    while !open.is_empty() {
        let round = open.split_off(open.len() - open.len().min(4).min(calls));
        if round.is_empty() {
            groups.more = true;
            break;
        }
        calls -= round.len();
        let answers = futures_util::future::join_all(round.iter().map(|part| ask_groups(app, who, part))).await;
        for (part, answer) in round.into_iter().zip(answers) {
            match answer? {
                Some(matched) => groups.matched.extend(matched),
                None if part.len() > 1 => {
                    let (one, other) = part.split_at(part.len() / 2);
                    open.extend([other, one]);
                }
                None => {}
            }
        }
    }
    Ok(groups)
}

/// The groups that decide what others share with a member. Call it without an open transaction: it waits for
/// Authorization.
pub(crate) async fn groups(app: &App, who: &Claims) -> Result<Groups, Fault> {
    const ASKED: usize = 1024;
    let mut candidates: Vec<String> = sqlx::query_scalar(
        "SELECT DISTINCT group_id FROM calendar_group_grants WHERE organization_id=$1 AND owner_id<>$2 ORDER BY group_id LIMIT $3",
    ).bind(&who.organization_id).bind(who.sub).bind(ASKED as i64 + 1).fetch_all(&app.db).await?;
    let more = candidates.len() > ASKED;
    candidates.truncate(ASKED);
    let mut groups = matching_groups(app, who, &candidates, 128).await?;
    groups.more |= more;
    Ok(groups)
}

pub(crate) async fn received(db: &mut PgConnection, who: &Claims, groups: Groups) -> Result<Received, Fault> {
    // Every owner's first calendar comes before anybody's second one, so that a member who shares many calendars
    // does not displace the calendars of others.
    let rows: Vec<(Uuid, Uuid, i16, String, bool)> = sqlx::query_as(
        "SELECT owner_id,calendar_id,access,name,hidden FROM (
             SELECT *,row_number() OVER (PARTITION BY hidden ORDER BY turn,calendar_id) AS place FROM (
                 SELECT a.owner_id,a.calendar_id,a.access,c.name,h.calendar_id IS NOT NULL AS hidden,
                     row_number() OVER (PARTITION BY a.owner_id,h.calendar_id IS NOT NULL ORDER BY a.calendar_id) AS turn
                 FROM (
                     SELECT owner_id,calendar_id,max(access) AS access FROM (
                         SELECT owner_id,calendar_id,access FROM calendar_grants WHERE organization_id=$1 AND grantee_id=$2
                         UNION ALL
                         SELECT owner_id,calendar_id,access FROM calendar_group_grants
                             WHERE organization_id=$1 AND owner_id<>$2 AND group_id=ANY($3)
                     ) AS applicable GROUP BY owner_id,calendar_id
                 ) a
                 JOIN calendars c ON c.organization_id=$1 AND c.owner_id=a.owner_id AND c.id=a.calendar_id
                 LEFT JOIN calendar_hidden_shares h
                     ON h.organization_id=$1 AND h.member_id=$2 AND h.calendar_id=a.calendar_id
             ) AS turns
         ) AS places WHERE place <= $4 ORDER BY hidden,place",
    ).bind(&who.organization_id).bind(who.sub).bind(&groups.matched).bind(LISTED as i64 + 1).fetch_all(db).await?;
    let mut received = Received { more: groups.more, ..Received::default() };
    for (owner_id, calendar_id, access, name, hidden) in rows {
        let grant = Grant { owner_id, calendar_id, access, name };
        if hidden {
            if received.hidden.len() < LISTED { received.hidden.push(grant); }
        } else if received.shown.len() < SHOWN {
            received.shown.push(grant);
        } else if received.shown.len() + received.surplus.len() < LISTED {
            received.surplus.push(grant);
        } else {
            received.more = true;
        }
    }
    Ok(received)
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct Hide {
    calendar_id: Uuid,
    hidden: bool,
}

/// Leave a received calendar out of the member's own views, or take it back. It changes nothing for anybody else.
pub(crate) async fn hide(
    State(app): State<Arc<App>>, headers: HeaderMap,
    body: Result<Json<Hide>, axum::extract::rejection::JsonRejection>,
) -> Result<Json<Value>, Fault> {
    let who = actor(&app, &headers).await?;
    let Json(change) = body.map_err(|_| INVALID)?;
    let mut db = app.db.acquire().await?;
    if change.hidden {
        let (owner, access) = calendar_access(&app, &mut db, &who, change.calendar_id, false).await?;
        if access == Access::Owner { return Err(INVALID); }
        sqlx::query(
            "INSERT INTO calendar_hidden_shares (organization_id,member_id,owner_id,calendar_id)
             SELECT organization_id,$2,owner_id,id FROM calendars WHERE organization_id=$1 AND owner_id=$3 AND id=$4
             ON CONFLICT DO NOTHING",
        ).bind(&who.organization_id).bind(who.sub).bind(owner).bind(change.calendar_id).execute(&mut *db).await?;
    } else {
        sqlx::query("DELETE FROM calendar_hidden_shares WHERE organization_id=$1 AND member_id=$2 AND calendar_id=$3")
            .bind(&who.organization_id).bind(who.sub).bind(change.calendar_id).execute(&mut *db).await?;
    }
    Ok(Json(json!({"calendarId":change.calendar_id,"hidden":change.hidden})))
}

// Serialize grant changes and protected mutations against the calendar owner row.
// Policy admission at the route boundary still precedes this app-owned check.
pub(crate) async fn calendar_access(
    app: &App,
    db: &mut PgConnection,
    who: &Claims,
    calendar: Uuid,
    lock: bool,
) -> Result<(Uuid, Access), Fault> {
    let query = if lock {
        "SELECT owner_id FROM calendars WHERE organization_id=$1 AND id=$2 FOR UPDATE"
    } else {
        "SELECT owner_id FROM calendars WHERE organization_id=$1 AND id=$2"
    };
    let owner: Uuid = sqlx::query_scalar(query)
        .bind(&who.organization_id)
        .bind(calendar)
        .fetch_optional(&mut *db)
        .await?
        .ok_or(DENIED)?;
    if owner == who.sub {
        return Ok((owner, Access::Owner));
    }
    let direct: Option<i16> = sqlx::query_scalar(
        "SELECT access FROM calendar_grants WHERE organization_id=$1 AND owner_id=$2 AND calendar_id=$3 AND grantee_id=$4"
    ).bind(&who.organization_id).bind(owner).bind(calendar).bind(who.sub)
     .fetch_optional(&mut *db).await?;
    if direct == Some(Access::Manager.value()) {
        return Ok((owner, Access::Manager));
    }
    let rows: Vec<(String,i16)> = sqlx::query_as(
        "SELECT group_id,access FROM calendar_group_grants WHERE organization_id=$1 AND owner_id=$2 AND calendar_id=$3"
    ).bind(&who.organization_id).bind(owner).bind(calendar).fetch_all(&mut *db).await?;
    let candidates: Vec<_> = rows.iter().map(|(id,_)| id.clone()).collect();
    let matched = matching_groups(app, who, &candidates, 32).await?.matched;
    let access = rows.into_iter().filter(|(id,_)| matched.contains(id)).map(|(_,access)| access)
        .chain(direct).max().ok_or(DENIED)?;
    Ok((owner, Access::from_value(access)?))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct GrantQuery {
    calendar_id: Uuid,
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct GrantChange {
    calendar_id: Uuid,
    #[serde(skip_serializing_if = "Option::is_none")]
    grantee_id: Option<Uuid>,
    #[serde(skip_serializing_if = "Option::is_none")]
    group_id: Option<String>,
    access: Option<Access>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ShareWrite {
    revision: i64,
    grant: GrantChange,
}

async fn directory(app: &App, who: &Claims, id: Uuid, operation: Value) -> Result<Value, Fault> {
    let (_, claims) = who.delegation.split_once('.').ok_or(DENIED)?;
    let (claims, _) = claims.split_once('.').ok_or(DENIED)?;
    let claims: Value = serde_json::from_slice(&URL_SAFE_NO_PAD.decode(claims).map_err(|_| DENIED)?)
        .map_err(|_| DENIED)?;
    let delegation_id = claims["jti"].as_str().ok_or(DENIED)?;
    let body = json!({
        "delegation":who.delegation,
        "check":{"organizationId":who.organization_id,"action":ACTION,
            "resource":{"organizationId":who.organization_id,"owner":PLUGIN,
              "type":"platform.route","id":"personal","capabilityVersion":"1.0.0"}},
        "resourceType":"calendar","resourceId":id,"operation":operation
    });
    let now = chrono::Utc::now().timestamp();
    let message = format!("{}.{}",
        URL_SAFE_NO_PAD.encode(br#"{"alg":"EdDSA","typ":"JWT"}"#),
        URL_SAFE_NO_PAD.encode(serde_json::to_vec(&json!({
            "iss":app.principal,"sub":app.principal,"aud":"fp.authorization",
            "iat":now,"nbf":now,"exp":now+5,"jti":Uuid::new_v4(),
            "scope":"authorization:sharing-directory","delegation_id":delegation_id,
            "command_digest":URL_SAFE_NO_PAD.encode(Sha256::digest(serde_json::to_vec(&body).map_err(|_| INVALID)?)),
        })).map_err(|_| INVALID)?));
    let proof = format!("{}.{}", message, URL_SAFE_NO_PAD.encode(app.readiness.sign(message.as_bytes())));
    app.authorization.request(Method::POST, "/api/v1/authorization/sharing-directory", &proof, Some(&body), None)
        .await.map_err(|error| match error {
            fuzzypeanut_sdk::Error::Api { status:400, .. } => INVALID,
            fuzzypeanut_sdk::Error::Api { status:401 | 403, .. } => DENIED,
            _ => UNAVAILABLE,
        })
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub(crate) struct Search {
    calendar_id: Uuid,
    query: String,
    cursor: Option<String>,
}

pub(crate) async fn search(
    State(app): State<Arc<App>>, headers: HeaderMap, Json(search): Json<Search>,
) -> Result<Json<Value>, Fault> {
    let who = actor(&app, &headers).await?;
    let mut db = app.db.acquire().await?;
    let (owner, access) = calendar_access(&app, &mut db, &who, search.calendar_id, false).await?;
    if access < Access::Manager { return Err(DENIED); }
    crate::subscriptions::check_writable(&mut db, &who.organization_id, owner, Some(search.calendar_id)).await?;
    drop(db);
    let mut page = directory(&app, &who, search.calendar_id,
        json!({"kind":"search","query":search.query,"cursor":search.cursor})).await?;
    let owner = owner.to_string();
    let items = page["items"].as_array_mut().ok_or(UNAVAILABLE)?;
    items.retain(|item| item["kind"] != "account" || item["id"] != owner);
    Ok(Json(page))
}

fn target(entry: &GrantChange) -> Value {
    if let Some(id) = entry.grantee_id {
        json!({"kind":"account","id":id})
    } else {
        json!({"kind":"group","id":entry.group_id})
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ResolvedGrant {
    #[serde(flatten)]
    grant: GrantChange,
    #[serde(skip_serializing_if = "Option::is_none")]
    display_name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    disambiguator: Option<String>,
}

#[derive(Serialize)]
pub(crate) struct ShareSet {
    revision: i64,
    grants: Vec<ResolvedGrant>,
}

pub(crate) async fn list(
    State(app): State<Arc<App>>,
    headers: HeaderMap,
    Query(query): Query<GrantQuery>,
) -> Result<Json<ShareSet>, Fault> {
    let who = actor(&app, &headers).await?;
    let mut tx = app.db.begin().await?;
    sqlx::query("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ READ ONLY")
        .execute(&mut *tx)
        .await?;
    let (owner, access) = calendar_access(&app, &mut tx, &who, query.calendar_id, false).await?;
    if access < Access::Manager {
        return Err(DENIED);
    }
    let rows: Vec<(Uuid, i16)> = sqlx::query_as(
        "SELECT grantee_id,access FROM calendar_grants WHERE organization_id=$1 AND owner_id=$2 AND calendar_id=$3 ORDER BY grantee_id"
    ).bind(&who.organization_id).bind(owner).bind(query.calendar_id).fetch_all(&mut *tx).await?;
    let groups: Vec<(String, i16)> = sqlx::query_as(
        "SELECT group_id,access FROM calendar_group_grants WHERE organization_id=$1 AND owner_id=$2 AND calendar_id=$3 ORDER BY group_id"
    ).bind(&who.organization_id).bind(owner).bind(query.calendar_id).fetch_all(&mut *tx).await?;
    let revision = revision(&mut tx, &who, query.calendar_id).await?;
    tx.commit().await?;
    let mut grants = rows
        .into_iter()
        .map(|(grantee_id, access)| {
            Ok(GrantChange {
                calendar_id: query.calendar_id,
                grantee_id: Some(grantee_id),
                group_id: None,
                access: Some(Access::from_value(access)?),
            })
        })
        .collect::<Result<Vec<_>, Fault>>()?;
    for (group_id, access) in groups {
        grants.push(GrantChange {
            calendar_id: query.calendar_id, grantee_id: None, group_id: Some(group_id),
            access: Some(Access::from_value(access)?),
        });
    }
    let mut resolved = Vec::with_capacity(grants.len());
    let mut grants = grants.into_iter();
    loop {
        let batch: Vec<_> = grants.by_ref().take(25).collect();
        if batch.is_empty() { break; }
        let recipients: Vec<_> = batch.iter().map(target).collect();
        let response = directory(&app, &who, query.calendar_id,
            json!({"kind":"resolve","recipients":recipients})).await.ok();
        let labels = response.as_ref().and_then(|result| result["items"].as_array());
        for (grant, recipient) in batch.into_iter().zip(recipients) {
            let name = labels.and_then(|labels| labels.iter().find(|row|
                row["kind"] == recipient["kind"] && row["id"] == recipient["id"]));
            resolved.push(ResolvedGrant {
                display_name: name.and_then(|label| label["displayName"].as_str()).map(str::to_owned),
                disambiguator: name.and_then(|label| label["disambiguator"].as_str()).map(str::to_owned),
                grant,
            });
        }
    }
    Ok(Json(ShareSet { revision, grants: resolved }))
}

pub(crate) async fn change(
    State(app): State<Arc<App>>,
    headers: HeaderMap,
    body: axum::body::Bytes,
) -> Result<Json<serde_json::Value>, Fault> {
    let who = actor(&app, &headers).await?;
    let ShareWrite {
        revision: expected,
        grant: change,
    } = serde_json::from_slice(&body).map_err(|_| INVALID)?;
    let next = expected
        .checked_add(1)
        .filter(|_| expected >= 0)
        .ok_or(INVALID)?;
    if crate::routes::single_header(&headers, "if-match")
        .ok_or(crate::routes::REVISION_REQUIRED)?
        .as_bytes()
        != format!("\"{expected}\"").as_bytes()
    {
        return Err(INVALID);
    }
    let request = crate::routes::request_id(&headers)?;
    let digest = Sha256::digest(&body);
    if change.grantee_id.is_some() == change.group_id.is_some()
        || change.grantee_id.is_some_and(|id| id.is_nil())
        || change.group_id.as_ref().is_some_and(|id| id.is_empty() || id.len() > 128 || id.chars().any(char::is_control))
        || change.access == Some(Access::Owner) {
        return Err(INVALID);
    }
    let mut tx = app.db.begin().await?;
    let (owner, access) = calendar_access(&app, &mut tx, &who, change.calendar_id, true).await?;
    crate::subscriptions::check_writable(&mut tx,&who.organization_id,owner,Some(change.calendar_id)).await?;
    if access < Access::Manager || change.grantee_id == Some(owner) {
        return Err(DENIED);
    }
    let recorded: Option<Vec<u8>> = sqlx::query_scalar(
        "SELECT request_digest FROM calendar_event_changes WHERE organization_id=$1 AND owner_id=$2 AND request_id=$3"
    ).bind(&who.organization_id).bind(who.sub).bind(request).fetch_optional(&mut *tx).await?;
    if let Some(recorded) = recorded {
        return if recorded == digest[..] {
            Ok(Json(serde_json::json!({"revision":next})))
        } else {
            Err(crate::routes::REPLAY)
        };
    }
    if change.access.is_some() {
        let decision = directory(&app, &who, change.calendar_id,
            json!({"kind":"validate","recipient":target(&change)})).await?;
        if decision["eligible"] != true { return Err(DENIED); }
    }
    let bumped = sqlx::query(
        "UPDATE calendars SET share_revision=$4 WHERE organization_id=$1 AND id=$2 AND share_revision=$3"
    ).bind(&who.organization_id).bind(change.calendar_id).bind(expected).bind(next)
     .execute(&mut *tx).await?.rows_affected();
    if bumped == 0 {
        return Err(crate::routes::STALE);
    }

    if let Some(group) = change.group_id.as_ref() {
        if let Some(level) = change.access {
            ask_groups(&app, &who, std::slice::from_ref(group)).await?.ok_or(DENIED)?;
            let allowed: bool = sqlx::query_scalar(
                "SELECT count(*) < 32 OR coalesce(bool_or(group_id=$4),false) FROM calendar_group_grants
                 WHERE organization_id=$1 AND owner_id=$2 AND calendar_id=$3",
            ).bind(&who.organization_id).bind(owner).bind(change.calendar_id).bind(group)
             .fetch_one(&mut *tx).await?;
            if !allowed { return Err(Fault(StatusCode::CONFLICT, "GRANT_LIMIT", "This calendar has 32 group grants.")); }
            sqlx::query(
                "INSERT INTO calendar_group_grants (organization_id,owner_id,calendar_id,group_id,access)
                 VALUES ($1,$2,$3,$4,$5)
                 ON CONFLICT (organization_id,owner_id,calendar_id,group_id) DO UPDATE SET access=EXCLUDED.access",
            ).bind(&who.organization_id).bind(owner).bind(change.calendar_id).bind(group).bind(level.value())
             .execute(&mut *tx).await?;
        } else {
            sqlx::query("DELETE FROM calendar_group_grants WHERE organization_id=$1 AND owner_id=$2 AND calendar_id=$3 AND group_id=$4")
                .bind(&who.organization_id).bind(owner).bind(change.calendar_id).bind(group)
                .execute(&mut *tx).await?;
        }
    } else if let Some(level) = change.access {
        // Bound entries per calendar before the write. Existing grants can be
        // changed at the limit.
        let allowed: bool = sqlx::query_scalar(
            "SELECT count(*) < 100 OR coalesce(bool_or(grantee_id=$4),false) FROM calendar_grants
             WHERE organization_id=$1 AND owner_id=$2 AND calendar_id=$3",
        )
        .bind(&who.organization_id)
        .bind(owner)
        .bind(change.calendar_id)
        .bind(change.grantee_id)
        .fetch_one(&mut *tx)
        .await?;
        if !allowed {
            return Err(Fault(
                StatusCode::CONFLICT,
                "GRANT_LIMIT",
                "This calendar has 100 grants.",
            ));
        }
        sqlx::query(
            "INSERT INTO calendar_grants (organization_id,owner_id,calendar_id,grantee_id,access) VALUES ($1,$2,$3,$4,$5)
             ON CONFLICT (organization_id,owner_id,calendar_id,grantee_id) DO UPDATE SET access=EXCLUDED.access"
        ).bind(&who.organization_id).bind(owner).bind(change.calendar_id).bind(change.grantee_id)
         .bind(level.value()).execute(&mut *tx).await?;
    } else {
        sqlx::query("DELETE FROM calendar_grants WHERE organization_id=$1 AND owner_id=$2 AND calendar_id=$3 AND grantee_id=$4")
            .bind(&who.organization_id).bind(owner).bind(change.calendar_id).bind(change.grantee_id)
            .execute(&mut *tx).await?;
    }
    let claimed = sqlx::query(
        "INSERT INTO calendar_event_changes
             (organization_id,owner_id,request_id,request_digest,event_id,revision,operation,resource_kind)
         VALUES ($1,$2,$3,$4,$5,$6,$7,'calendar.share') ON CONFLICT DO NOTHING"
    ).bind(&who.organization_id).bind(who.sub).bind(request).bind(&digest[..])
     .bind(change.calendar_id).bind(next).bind(if change.access.is_some() { "update" } else { "delete" })
     .execute(&mut *tx).await?.rows_affected();
    if claimed == 0 {
        return Err(crate::routes::REPLAY);
    }
    tx.commit().await?;
    Ok(Json(serde_json::json!({"revision":next})))
}

async fn revision(db: &mut PgConnection, who: &Claims, calendar: Uuid) -> Result<i64, Fault> {
    Ok(sqlx::query_scalar(
        "SELECT share_revision FROM calendars WHERE organization_id=$1 AND id=$2",
    )
    .bind(&who.organization_id)
    .bind(calendar)
    .fetch_one(db)
    .await?)
}
