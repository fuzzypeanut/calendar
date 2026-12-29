//! Calendar settings v1. Read and update the same personal rows as /preferences.
use crate::{ACTION, App, Claims, DENIED, Fault, INVALID, PLUGIN, UNAVAILABLE, actor};
use axum::{
    Json,
    extract::{Path, State},
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Response},
};
use fuzzypeanut_sdk::{
    AuthorizationCheck, Decision, ResourceReference, SettingsPermission as Permission, SettingsPermissionCheck,
    settings::{Layers, Level, OverrideLayer, OverrideResult, resolve_override},
};
use serde::Deserialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use sqlx::PgConnection;
use std::sync::Arc;
use uuid::Uuid;

pub const PERSONAL: &str = "/api/v1/plugins/org.fuzzypeanut.calendar/settings/personal";
pub const EFFECTIVE: &str = "/api/v1/plugins/org.fuzzypeanut.calendar/settings/effective";
pub const SERVER: &str = "/api/v1/plugins/org.fuzzypeanut.calendar/settings/server";
pub const ORGANIZATION: &str = "/api/v1/plugins/org.fuzzypeanut.calendar/settings/organization";
pub const DIAGNOSIS: &str = "/api/v1/plugins/org.fuzzypeanut.calendar/settings/diagnosis/{member}";
const HOURS: &str = "org.fuzzypeanut.calendar.working-hours";
const INDICATOR: &str = "org.fuzzypeanut.calendar.current-time-indicator";
async fn admin(
    app: &App,
    headers: &HeaderMap,
    permission: Permission,
    member: Option<Uuid>,
) -> Result<Claims, Fault> {
    let who = actor(app, headers).await?;
    if who.organization_id.is_empty() {
        return Err(DENIED);
    }
    let request = SettingsPermissionCheck {
        check: AuthorizationCheck {
            organization_id: who.organization_id.clone(),
            action: ACTION.into(),
            resource: ResourceReference {
                organization_id: who.organization_id.clone(),
                owner: PLUGIN.into(),
                resource_type: "platform.route".into(),
                id: "personal".into(),
                capability_version: "1.0.0".into(),
            },
        },
        permission,
        member_id: member.map(|id| id.to_string()),
    };
    match app
        .authorization
        .check_settings_permission(&request, &who.delegation)
        .await
    {
        Ok(answer) if answer.decision == Decision::Allow => Ok(who),
        Ok(_) | Err(fuzzypeanut_sdk::Error::Api { status: 401 | 403, .. }) => Err(DENIED),
        Err(_) => Err(UNAVAILABLE),
    }
}

#[derive(Default, sqlx::FromRow)]
pub(crate) struct Stored {
    pub revision: i64,
    pub work_start: Option<i16>,
    pub work_end: Option<i16>,
    pub locked: bool,
    pub show_time: Option<bool>,
}

pub(crate) fn parse_hours(text: &str) -> Result<(i16, i16), Fault> {
    fn time(raw: &str) -> Option<i16> {
        let (h, m) = raw.split_once(':')?;
        if h.len() != 2 || m.len() != 2 || !h.bytes().chain(m.bytes()).all(|b| b.is_ascii_digit()) {
            return None;
        }
        let (h, m) = (h.parse::<i16>().ok()?, m.parse::<i16>().ok()?);
        (h < 24 && m < 60).then_some(60 * h + m)
    }
    let (start, end) = text.split_once('-').ok_or(INVALID)?;
    let (start, end) = (time(start).ok_or(INVALID)?, time(end).ok_or(INVALID)?);
    if start >= end {
        return Err(INVALID);
    }
    Ok((start, end))
}

impl Stored {
    fn layer(&self) -> Option<OverrideLayer> {
        let (a, b) = (self.work_start?, self.work_end?);
        Some(OverrideLayer {
            value: json!(format!("{:02}:{:02}-{:02}:{:02}", a / 60, a % 60, b / 60, b % 60)),
            locked: self.locked,
        })
    }
    fn values(&self) -> Value {
        let mut values = json!({});
        if let Some(layer) = self.layer() {
            values[HOURS] = json!(layer);
        }
        if let Some(show) = self.show_time {
            values[INDICATOR] = json!(show);
        }
        values
    }
    fn snapshot(&self) -> Value {
        json!({"revision":self.revision,"values":self.values()})
    }
}

// Lock before reading any layer. Policy writers take the exclusive lock, including
// the first organization write. Personal writers only serialize on their own row.
pub(crate) async fn policies(db: &mut PgConnection, org: &str, write: bool) -> Result<(Stored, Stored), Fault> {
    if org.is_empty() {
        return Err(DENIED);
    }
    let lock = if write { "FOR UPDATE" } else { "FOR SHARE" };
    let query = "SELECT revision,work_start,work_end,locked,NULL::boolean AS show_time FROM calendar_hours_policy";
    let top = sqlx::query_as(&format!("{query} WHERE scope='' {lock}"))
        .fetch_one(&mut *db)
        .await?;
    let local = sqlx::query_as(&format!("{query} WHERE scope=$1"))
        .bind(org)
        .fetch_optional(db)
        .await?
        .unwrap_or_default();
    Ok((top, local))
}

pub(crate) async fn member(
    db: &mut PgConnection,
    org: &str,
    id: Uuid,
    write: bool,
) -> Result<Option<Stored>, Fault> {
    if write {
        sqlx::query("INSERT INTO calendar_scheduling_preferences (organization_id,actor_id) VALUES ($1,$2) ON CONFLICT DO NOTHING")
            .bind(org).bind(id).execute(&mut *db).await?;
    }
    let lock = if write { "FOR UPDATE" } else { "" };
    Ok(sqlx::query_as(&format!(
        "SELECT revision,work_start,work_end,false AS locked,show_time
        FROM calendar_scheduling_preferences WHERE organization_id=$1 AND actor_id=$2 {lock}"
    ))
    .bind(org)
    .bind(id)
    .fetch_optional(db)
    .await?)
}

pub(crate) fn resolve(top: &Stored, local: &Stored, own: &Stored) -> Option<OverrideResult> {
    resolve_override(&Layers {
        server: top.layer(),
        organization: local.layer(),
        personal: own.layer(),
    })
}

pub(crate) async fn persist(db: &mut PgConnection, who: &Claims, own: &mut Stored) -> Result<(), Fault> {
    own.revision += 1;
    sqlx::query(
        "UPDATE calendar_scheduling_preferences SET work_start=$3,work_end=$4,show_time=$5,revision=$6
        WHERE organization_id=$1 AND actor_id=$2",
    )
    .bind(&who.organization_id)
    .bind(who.sub)
    .bind(own.work_start)
    .bind(own.work_end)
    .bind(own.show_time)
    .bind(own.revision)
    .execute(db)
    .await?;
    Ok(())
}

async fn projection(app: &App, who: Claims, target: Option<Uuid>) -> Result<Response, Fault> {
    let mut tx = app.db.begin().await?;
    let org = &who.organization_id;
    let (top, local) = policies(&mut tx, org, false).await?;
    let own = member(&mut tx, org, target.unwrap_or(who.sub), false)
        .await?
        .unwrap_or_default();
    if let Some(id) = target {
        sqlx::query("INSERT INTO calendar_settings_diagnosis (organization,actor,member) VALUES ($1,$2,$3)")
            .bind(org)
            .bind(who.sub)
            .bind(id)
            .execute(&mut *tx)
            .await?;
    }
    tx.commit().await?;
    let indicator = own.show_time.map(|value| json!({"value":value,"source":"personal"}));
    Ok(Json(json!({"values":{(HOURS):resolve(&top,&local,&own),(INDICATOR):indicator}})).into_response())
}

pub async fn effective(State(app): State<Arc<App>>, headers: HeaderMap) -> Result<Response, Fault> {
    projection(&app, actor(&app, &headers).await?, None).await
}

pub async fn diagnosis(
    State(app): State<Arc<App>>,
    headers: HeaderMap,
    Path(id): Path<Uuid>,
) -> Result<Response, Fault> {
    projection(
        &app,
        admin(&app, &headers, Permission::Diagnose, Some(id)).await?,
        Some(id),
    )
    .await
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub(crate) struct Write {
    request_id: String,
    revision: i64,
    values: serde_json::Map<String, Value>,
}

fn conflict(code: &str) -> Response {
    (StatusCode::CONFLICT, Json(json!({"code":code}))).into_response()
}

async fn settings(app: &App, headers: HeaderMap, level: Level, body: Option<Body>) -> Result<Response, Fault> {
    let (who, route) = match level {
        Level::Server => (admin(app, &headers, Permission::Server, None).await?, "server"),
        Level::Organization => (
            admin(app, &headers, Permission::Organization, None).await?,
            "organization",
        ),
        Level::Personal => (actor(app, &headers).await?, "personal"),
    };
    let org = &who.organization_id;
    let scope = if level == Level::Server { "" } else { org.as_str() };
    let mut tx = app.db.begin().await?;
    let write = body.is_some();
    let (top, local) = policies(&mut tx, org, write && level != Level::Personal).await?;
    let blocked = match level {
        Level::Server => false,
        Level::Organization => top.locked,
        Level::Personal => top.locked || local.locked,
    };
    let inherited =
        if level == Level::Organization && headers.get("x-fp-include-inherited").is_some_and(|v| v == "server") {
            Some(top.values())
        } else {
            None
        };
    let mut row = match level {
        Level::Server => top,
        Level::Organization => local,
        Level::Personal => member(&mut tx, org, who.sub, write).await?.unwrap_or_default(),
    };
    let Some(body) = body else {
        let mut result = row.snapshot();
        if let Some(values) = inherited {
            result["inherited"] = values;
        }
        return Ok(Json(result).into_response());
    };
    let Json(change) = body.map_err(|_| INVALID)?;
    let id = Uuid::parse_str(&change.request_id).map_err(|_| INVALID)?;
    if id.to_string() != change.request_id
        || change.values.is_empty()
        || !(0..9007199254740991).contains(&change.revision)
    {
        return Err(INVALID);
    }
    if let Some((changes,snapshot)) = sqlx::query_as::<_,(Value,Value)>(
        "SELECT changes,snapshot FROM calendar_settings_receipt WHERE level=$1 AND scope=$2 AND actor=$3 AND request_id=$4")
        .bind(route).bind(scope).bind(who.sub).bind(id).fetch_optional(&mut *tx).await? {
        return Ok(if changes == Value::Object(change.values) && snapshot["revision"] == change.revision+1 {
            Json(snapshot).into_response()
        } else { conflict("REQUEST_ID_REUSED") });
    }
    if row.revision != change.revision {
        return Ok(conflict("STALE_REVISION"));
    }
    for (name, value) in &change.values {
        match name.as_str() {
            HOURS => {
                if blocked {
                    return Err(DENIED);
                }
                if value.is_null() {
                    row.work_start = None;
                    row.work_end = None;
                    row.locked = false;
                } else {
                    let layer: OverrideLayer = serde_json::from_value(value.clone()).map_err(|_| INVALID)?;
                    if layer.locked && level == Level::Personal {
                        return Err(INVALID);
                    }
                    let (start, end) = parse_hours(layer.value.as_str().ok_or(INVALID)?)?;
                    row.work_start = Some(start);
                    row.work_end = Some(end);
                    row.locked = layer.locked;
                }
            }
            INDICATOR if level == Level::Personal => {
                row.show_time = if value.is_null() {
                    None
                } else {
                    Some(value.as_bool().ok_or(INVALID)?)
                };
            }
            _ => return Err(INVALID),
        }
    }
    if level == Level::Personal {
        persist(&mut tx, &who, &mut row).await?;
    } else {
        row.revision += 1;
        sqlx::query(
            "INSERT INTO calendar_hours_policy (scope,revision,work_start,work_end,locked) VALUES ($1,$2,$3,$4,$5)
            ON CONFLICT (scope) DO UPDATE SET revision=excluded.revision,work_start=excluded.work_start,
            work_end=excluded.work_end,locked=excluded.locked",
        )
        .bind(scope)
        .bind(row.revision)
        .bind(row.work_start)
        .bind(row.work_end)
        .bind(row.locked)
        .execute(&mut *tx)
        .await?;
        // The policy has no identifier, so the record's target is the nil UUID. Its action names the level.
        let digest = Sha256::digest(serde_json::to_vec(&change.values).map_err(|_| INVALID)?);
        let claimed = sqlx::query(
            "INSERT INTO calendar_event_changes
                 (organization_id,owner_id,request_id,request_digest,event_id,revision,operation,resource_kind)
             VALUES ($1,$2,$3,$4,$5,$6,'update',$7) ON CONFLICT DO NOTHING",
        ).bind(org).bind(who.sub).bind(id).bind(&digest[..]).bind(Uuid::nil()).bind(row.revision)
         .bind(format!("settings.{route}")).execute(&mut *tx).await?.rows_affected();
        if claimed == 0 {
            return Ok(conflict("REQUEST_ID_REUSED"));
        }
    }
    let snapshot = row.snapshot();
    sqlx::query("INSERT INTO calendar_settings_receipt (level,scope,actor,request_id,changes,snapshot) VALUES ($1,$2,$3,$4,$5,$6)")
        .bind(route).bind(scope).bind(who.sub).bind(id).bind(Value::Object(change.values)).bind(&snapshot).execute(&mut *tx).await?;
    tx.commit().await?;
    Ok(Json(snapshot).into_response())
}

type Body = Result<Json<Write>, axum::extract::rejection::JsonRejection>;

pub async fn server(State(app): State<Arc<App>>, headers: HeaderMap) -> Result<Response, Fault> {
    settings(&app, headers, Level::Server, None).await
}
pub async fn set_server(State(app): State<Arc<App>>, headers: HeaderMap, body: Body) -> Result<Response, Fault> {
    settings(&app, headers, Level::Server, Some(body)).await
}

pub async fn organization(State(app): State<Arc<App>>, headers: HeaderMap) -> Result<Response, Fault> {
    settings(&app, headers, Level::Organization, None).await
}
pub async fn set_organization(
    State(app): State<Arc<App>>,
    headers: HeaderMap,
    body: Body,
) -> Result<Response, Fault> {
    settings(&app, headers, Level::Organization, Some(body)).await
}

pub async fn personal(State(app): State<Arc<App>>, headers: HeaderMap) -> Result<Response, Fault> {
    settings(&app, headers, Level::Personal, None).await
}
pub async fn set_personal(State(app): State<Arc<App>>, headers: HeaderMap, body: Body) -> Result<Response, Fault> {
    settings(&app, headers, Level::Personal, Some(body)).await
}
