use std::sync::Arc;

use axum::{
    Json,
    body::Bytes,
    extract::{OriginalUri, State},
    http::{HeaderMap, HeaderValue, Method, StatusCode, header},
    response::{IntoResponse, Response},
};
use futures_util::TryStreamExt;
use quick_xml::{Reader, events::Event as Xml};
use serde::Deserialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use sqlx::PgConnection;
use uuid::Uuid;

use crate::{
    App, Claims, DENIED, Fault, INVALID, actor, authenticate,
    capacity::{self, TOO_LARGE},
    interchange,
    sharing::{self, Access},
    storage::Holdings,
};

const ROOT: &str = "/dav/caldav/";
const PRIVATE: &str = "/api/v1/plugins/org.fuzzypeanut.calendar/dav";
const INSUFFICIENT: &str = "HTTP/1.1 507 Insufficient Storage";
const NOT_FOUND: Fault = Fault(
    StatusCode::NOT_FOUND,
    "CALDAV_NOT_FOUND",
    "Calendar resource not found.",
);

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Scope {
    books: Vec<String>,
}

pub(crate) async fn device_calendars(
    State(app): State<Arc<App>>,
    headers: HeaderMap,
    Json(scope): Json<Scope>,
) -> Result<Json<Value>, Fault> {
    let who = actor(&app, &headers).await?;
    if !(1..=32).contains(&scope.books.len()) {
        return Err(INVALID);
    }
    let mut tx = app.db.begin().await?;
    for book in scope.books {
        match collection(&app, &mut tx, &who, &book).await {
            Ok(_) => {}
            Err(Fault(StatusCode::FORBIDDEN | StatusCode::NOT_FOUND, _, _)) => {
                return Ok(Json(json!({"allowed":false})));
            }
            Err(error) => return Err(error),
        }
    }
    Ok(Json(json!({"allowed":true})))
}

struct Collection {
    id: Option<Uuid>,
    owner: Uuid,
    name: String,
    access: Access,
}

async fn collection(
    app: &App,
    db: &mut PgConnection,
    who: &Claims,
    key: &str,
) -> Result<Collection, Fault> {
    if key == "personal" {
        return Ok(Collection {
            id: None,
            owner: who.sub,
            name: "Personal".into(),
            access: Access::Owner,
        });
    }
    let id = key.parse::<Uuid>().map_err(|_| NOT_FOUND)?;
    if key != id.to_string() {
        return Err(NOT_FOUND);
    }
    let (owner, access) = sharing::calendar_access(app, db, who, id, false).await?;
    if access < Access::Full {
        return Err(DENIED);
    }
    let name = sqlx::query_scalar(
        "SELECT name FROM calendars WHERE organization_id=$1 AND owner_id=$2 AND id=$3",
    )
    .bind(&who.organization_id)
    .bind(owner)
    .bind(id)
    .fetch_optional(db)
    .await?
    .ok_or(NOT_FOUND)?;
    Ok(Collection {
        id: Some(id),
        owner,
        name,
        access,
    })
}

fn wire(entry: &interchange::Resource) -> String {
    let mut content = interchange::HEADER.to_owned();
    for zone in entry.timezones.values() { content.push_str(zone); }
    content.push_str(&entry.components);
    content.push_str(interchange::FOOTER);
    content
}

fn etag(value: &str) -> String {
    use std::fmt::Write;
    let mut result = String::from("\"");
    for byte in Sha256::digest(value.as_bytes()) {
        let _ = write!(result, "{byte:02x}");
    }
    result.push('"');
    result
}

fn xml(value: &str) -> String {
    quick_xml::escape::escape(value).into_owned()
}

struct Request {
    root: String,
    hrefs: Vec<String>,
    data: bool,
    range: Option<(chrono::DateTime<chrono::Utc>, chrono::DateTime<chrono::Utc>)>,
}

fn request(bytes: &[u8]) -> Result<Request, Fault> {
    if bytes.is_empty() {
        return Ok(Request {
            root: "propfind".into(),
            hrefs: vec![],
            data: false,
            range: None,
        });
    }
    let mut reader = Reader::from_reader(bytes);
    reader.config_mut().trim_text(true);
    let mut root = String::new();
    let mut hrefs = Vec::new();
    let mut data = false;
    let mut depth = 0usize;
    let mut in_href = false;
    let mut nodes = 0;
    let mut range = None;
    loop {
        let node = reader.read_event().map_err(|_| INVALID)?;
        let opening = matches!(&node, Xml::Start(_));
        match node {
            Xml::Start(tag) | Xml::Empty(tag) => {
                let local = tag.local_name();
                let name = std::str::from_utf8(local.as_ref()).map_err(|_| INVALID)?;
                if root.is_empty() {
                    root = name.into();
                }
                match name {
                    "href" => in_href = true,
                    "calendar-data" => data = true,
                    "time-range" => {
                        if range.is_some() {
                            return Err(INVALID);
                        }
                        let mut start = None;
                        let mut end = None;
                        for attribute in tag.attributes() {
                            let attribute = attribute.map_err(|_| INVALID)?;
                            let value = std::str::from_utf8(attribute.value.as_ref())
                                .map_err(|_| INVALID)?;
                            let stamp =
                                chrono::NaiveDateTime::parse_from_str(value, "%Y%m%dT%H%M%SZ")
                                    .map_err(|_| INVALID)?
                                    .and_utc();
                            match attribute.key.as_ref() {
                                b"start" => start = Some(stamp),
                                b"end" => end = Some(stamp),
                                _ => return Err(INVALID),
                            }
                        }
                        range = Some((start.ok_or(INVALID)?, end.ok_or(INVALID)?));
                    }
                    "comp-filter" => {
                        let allowed = tag.attributes().any(|a| {
                            a.is_ok_and(|a| {
                                a.key.as_ref() == b"name"
                                    && matches!(a.value.as_ref(), b"VCALENDAR" | b"VEVENT")
                            })
                        });
                        if !allowed {
                            return Err(INVALID);
                        }
                    }
                    "prop-filter" | "param-filter" | "is-not-defined" => {
                        return Err(Fault(
                            StatusCode::FORBIDDEN,
                            "CALDAV_UNSUPPORTED_FILTER",
                            "This calendar filter is unavailable.",
                        ));
                    }
                    _ => {}
                }
                // Buffer size and node count bound both nested and self-closing XML.
                nodes += 1;
                if nodes > 1024 {
                    return Err(INVALID);
                }
                if opening {
                    depth += 1;
                }
            }
            Xml::End(tag) => {
                if tag.local_name().as_ref() == b"href" {
                    in_href = false
                }
                depth = depth.checked_sub(1).ok_or(INVALID)?;
            }
            Xml::Text(text) if in_href => {
                let text = text.decode().map_err(|_| INVALID)?;
                let text = quick_xml::escape::unescape(&text).map_err(|_| INVALID)?;
                if hrefs.len() >= 100 {
                    return Err(crate::routes::RESULT_LIMIT);
                }
                hrefs.push(text.into_owned());
            }
            Xml::Eof => break,
            Xml::DocType(_) | Xml::GeneralRef(_) => return Err(INVALID),
            _ => {}
        }
        if depth > 128 {
            return Err(INVALID);
        }
    }
    if depth != 0 || root.is_empty() {
        return Err(INVALID);
    }
    Ok(Request {
        root,
        hrefs,
        data,
        range,
    })
}

fn status(response: &mut String, href: &str, properties: &str) {
    response.push_str("<response><href>");
    response.push_str(&xml(href));
    response.push_str("</href><propstat><prop>");
    response.push_str(properties);
    response.push_str("</prop><status>HTTP/1.1 200 OK</status></propstat></response>");
}

async fn writable(db: &mut PgConnection, who: &Claims, calendar: &Collection) -> Result<bool, Fault> {
    if calendar.access < Access::Editor {
        return Ok(false);
    }
    match crate::subscriptions::check_writable(db, &who.organization_id, calendar.owner, calendar.id).await {
        Ok(()) => Ok(true),
        Err(Fault(StatusCode::FORBIDDEN, _, _)) => Ok(false),
        Err(error) => Err(error),
    }
}

fn collection_properties(name: &str, access: Access, writable: bool) -> String {
    let owner = if access == Access::Owner {
        format!("<owner><href>{ROOT}principal/</href></owner>")
    } else {
        String::new()
    };
    format!(
        concat!(
            "<resourcetype><collection/><C:calendar/></resourcetype>",
            "<displayname>{}</displayname>",
            "{}",
            "<current-user-principal><href>{}principal/</href></current-user-principal>",
            "<C:supported-calendar-component-set><C:comp name=\"VEVENT\"/></C:supported-calendar-component-set>",
            "<current-user-privilege-set><privilege><read/></privilege>",
            "<privilege><read-current-user-privilege-set/></privilege>{}</current-user-privilege-set>",
            "<supported-report-set><supported-report><report><C:calendar-query/></report></supported-report>",
            "<supported-report><report><C:calendar-multiget/></report></supported-report>",
            "</supported-report-set>"
        ),
        xml(name), owner, ROOT, if writable { "<privilege><write/></privilege>" } else { "" },
    )
}

#[derive(sqlx::FromRow)]
struct Stored {
    id: Uuid,
    revision: i64,
    ical_uid: Option<String>,
    details: sqlx::types::Json<crate::event::Details>,
}

fn conditional<'a>(headers: &'a HeaderMap, key: header::HeaderName) -> Result<Option<&'a str>, Fault> {
    let mut values = headers.get_all(key).iter();
    let value = values.next().map(|value| value.to_str().map_err(|_| INVALID)).transpose()?;
    if values.next().is_some() { return Err(INVALID); }
    Ok(value)
}

// Attendees or reminders in a body, on the event or any exception.
fn adds_scheduling(event: &crate::interchange_import::Imported) -> bool {
    std::iter::once(&event.details).chain(event.exceptions.values().flatten())
        .any(|details| !details.attendees.is_empty() || !details.reminders.is_empty())
}

async fn write(
    app: &App, who: &Claims, key: &str, name: &str, method: &Method, headers: &HeaderMap, body: &Bytes, limit: usize,
) -> Result<Response, Fault> {
    use crate::{interchange_import as import, routes::{REVISION_REQUIRED, STALE}};
    let stem = name.strip_suffix(".ics").ok_or(INVALID)?;
    if stem.is_empty() || stem.len() > 180 || !stem.bytes().all(|b| b.is_ascii_alphanumeric() || b"-._~".contains(&b)) {
        return Err(INVALID);
    }
    let if_match = conditional(headers,header::IF_MATCH)?;
    let if_none = conditional(headers,header::IF_NONE_MATCH)?;
    if if_match.is_none() && if_none.is_none() { return Err(REVISION_REQUIRED); }
    if if_match.is_some() && if_none.is_some() { return Err(INVALID); }

    let event = if *method == Method::PUT {
        let mut events = import::parse(std::str::from_utf8(body).map_err(|_| INVALID)?,import::Source::CalDav)?;
        if events.len() != 1 { return Err(INVALID); }
        events.pop()
    } else {
        if if_none.is_some() || !body.is_empty() { return Err(INVALID); }
        None
    };

    let mut tx = app.db.begin().await?;
    let calendar = collection(app,&mut tx,who,key).await?;
    // Re-read access under the calendar row lock so a withdrawn grant denies this write
    // and concurrent writers to one shared calendar serialize.
    let access = match calendar.id {
        Some(id) => sharing::calendar_access(app,&mut tx,who,id,true).await?.1,
        None => Access::Owner,
    };
    if access < Access::Editor { return Err(DENIED); }
    let owner = calendar.owner;
    let shared = owner != who.sub;
    crate::subscriptions::check_writable(&mut tx,&who.organization_id,owner,calendar.id).await?;
    sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended($1,0))")
        .bind(format!("calendar-import:{}:{}",who.organization_id,owner)).execute(&mut *tx).await?;

    let native_id = stem.parse::<Uuid>().ok().filter(|id| id.to_string()==stem && !id.is_nil());
    let current: Option<Stored> = sqlx::query_as(
        "SELECT id,revision,ical_uid,details FROM calendar_events
         WHERE organization_id=$1 AND owner_id=$2 AND calendar_id IS NOT DISTINCT FROM $3::uuid
         AND (dav_name=$4 OR (dav_name IS NULL AND id=$5)) FOR UPDATE",
    ).bind(&who.organization_id).bind(owner).bind(calendar.id).bind(name).bind(native_id)
        .fetch_optional(&mut *tx).await?;

    let digest = Sha256::digest(body);
    let held = if event.is_some() {
        Some(Holdings::read(&mut tx, &who.organization_id, owner, calendar.id).await?)
    } else {
        None
    };
    let code = if let Some(current) = current {
        let mut tag=None;
        let selection=interchange::Selection { id:Some(current.id), ..Default::default() };
        interchange::visit_resources(&mut tx,who,owner,calendar.id,access,&selection,limit,|entry| {
            if entry.oversize { return Err(TOO_LARGE); }
            tag=Some(etag(&wire(&entry)));
            Ok(true)
        }).await?;
        let tag=tag.ok_or(STALE)?;
        if if_match != Some(tag.as_str()) { return Err(STALE); }
        if shared {
            // Like the browser, editors may not replace or remove scheduling or reminder
            // data, nor content that is private to them, including on exceptions.
            let restricted = |details: &crate::event::Details| {
                !details.attendees.is_empty() || !details.reminders.is_empty()
                    || details.permitted(who.sub, access) < Access::Editor
            };
            if restricted(&current.details.0) {
                return Err(STALE);
            }
            // One row at a time and without its long texts: a series can have thousands of changed occurrences.
            let mut overrides = sqlx::query_scalar::<_, sqlx::types::Json<crate::event::Details>>(
                "SELECT details || '{\"description\":\"\",\"location\":\"\"}' FROM calendar_event_overrides
                 WHERE organization_id=$1 AND owner_id=$2 AND event_id=$3 AND details IS NOT NULL",
            ).bind(&who.organization_id).bind(owner).bind(current.id).fetch(&mut *tx);
            while let Some(details) = overrides.try_next().await? {
                if restricted(&details.0) {
                    return Err(STALE);
                }
            }
        }
        let revision=current.revision.checked_add(1).ok_or(INVALID)?;
        if let Some(mut event) = event {
            let uid=current.ical_uid.unwrap_or_else(||format!("{}@calendar.fuzzypeanut",current.id));
            if uid != event.uid { return Err(STALE); }
            if shared {
                if adds_scheduling(&event) { return Err(STALE); }
                // Exceptions inherit the owner's event visibility in store_event.
                for details in event.exceptions.values_mut().flatten() {
                    details.visibility = crate::event::Visibility::Default;
                }
            }
            event.details.visibility=current.details.visibility.clone();
            event.details.reminders=current.details.reminders.clone();
            for attendee in &mut event.details.attendees {
                if let Some(old)=current.details.attendees.iter().find(|old| old.email.eq_ignore_ascii_case(&attendee.email)) {
                    attendee.account_id=old.account_id;
                }
            }
            if !event.details.valid_collaboration() { return Err(INVALID); }
            import::store_event(&mut tx,who,owner,calendar.id,event,current.id,revision,None,&digest[..]).await?;
        } else {
            sqlx::query("DELETE FROM calendar_events WHERE organization_id=$1 AND owner_id=$2 AND id=$3")
                .bind(&who.organization_id).bind(owner).bind(current.id).execute(&mut *tx).await?;
            sqlx::query("INSERT INTO calendar_event_changes (organization_id,owner_id,request_id,request_digest,event_id,revision,operation)
                VALUES ($1,$2,$3,$4,$5,$6,'delete')")
                .bind(&who.organization_id).bind(who.sub).bind(Uuid::new_v4()).bind(&digest[..])
                .bind(current.id).bind(revision).execute(&mut *tx).await?;
        }
        StatusCode::NO_CONTENT
    } else {
        let event=event.ok_or(STALE)?;
        if if_none != Some("*") { return Err(STALE); }
        if shared && (adds_scheduling(&event)
            || std::iter::once(&event.details).chain(event.exceptions.values().flatten())
                .any(|details| details.visibility != crate::event::Visibility::Default)) {
            return Err(DENIED);
        }
        if import::matching(&mut tx,who,owner,calendar.id,&event.uid).await?.is_some() {
            return Err(Fault(StatusCode::CONFLICT,"CALDAV_UID_CONFLICT","This calendar already contains the event UID."));
        }
        let id=native_id.unwrap_or_else(Uuid::new_v4);
        import::store_event(&mut tx,who,owner,calendar.id,event,id,1,Some(name),&digest[..]).await?;
        StatusCode::CREATED
    };
    if let Some(held) = held {
        held.check(&mut tx, &who.organization_id, owner, calendar.id).await
            .map_err(|fault| if fault.0 == StatusCode::CONFLICT { Fault(StatusCode::INSUFFICIENT_STORAGE, fault.1, fault.2) } else { fault })?;
    }
    tx.commit().await?;
    Ok(code.into_response())
}

pub(crate) async fn serve(
    State(app): State<Arc<App>>,
    OriginalUri(uri): OriginalUri,
    method: Method,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Response, Fault> {
    let who = authenticate(&app, &headers, true).await?;
    if method == Method::OPTIONS {
        return Ok((
            StatusCode::OK,
            [
                (header::ALLOW, "OPTIONS, PROPFIND, REPORT, GET, HEAD, PUT, DELETE"),
                (header::HeaderName::from_static("dav"), "1, calendar-access"),
            ],
        )
            .into_response());
    }
    let suffix = uri
        .path()
        .strip_prefix(PRIVATE)
        .ok_or(NOT_FOUND)?
        .trim_matches('/');
    let pieces: Vec<_> = suffix.split('/').collect();
    if matches!(method,Method::PUT | Method::DELETE) {
        let ["calendars",key,name]=pieces.as_slice() else { return Err(NOT_FOUND); };
        if !who.device_books.iter().any(|scope| scope==key) { return Err(NOT_FOUND); }
        // Reading a large file needs several times its size.
        if body.len() > capacity::SMALL_INPUT {
            let _slot = app.capacity.enter(who.sub, capacity::Lane::Large).await?;
            return write(&app,&who,key,name,&method,&headers,&body,capacity::LARGE).await;
        }
        let (response, _slot) = app.capacity.measured(who.sub, |limit| {
            Box::pin(write(&app,&who,key,name,&method,&headers,&body,limit))
        }).await?;
        return Ok(response);
    }
    let report = request(&body)?;
    let ((status, headers, text), slot) = app.capacity.measured(who.sub, |limit| {
        Box::pin(read(&app, &who, &method, suffix, &headers, &report, limit))
    }).await?;
    Ok((status, headers, capacity::send(text.into_bytes(), slot)).into_response())
}

type Answer = (StatusCode, HeaderMap, String);

async fn read(
    app: &App, who: &Claims, method: &Method, suffix: &str, headers: &HeaderMap, report: &Request, limit: usize,
) -> Result<Answer, Fault> {
    let pieces: Vec<_> = suffix.split('/').collect();
    let mut tx = app.db.begin().await?;
    sqlx::query("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ READ ONLY")
        .execute(&mut *tx)
        .await?;
    let mut result = "<?xml version=\"1.0\" encoding=\"utf-8\"?><multistatus xmlns=\"DAV:\" xmlns:C=\"urn:ietf:params:xml:ns:caldav\">".to_owned();
    let depth = headers
        .get("depth")
        .and_then(|value| value.to_str().ok())
        .unwrap_or("0");
    if !matches!(depth, "0" | "1") && method.as_str() == "PROPFIND" {
        return Err(DENIED);
    }
    match (method.as_str(), pieces.as_slice()) {
        ("PROPFIND", [""] | ["principal"] | ["calendars"]) if report.root == "propfind" => {
            let location = if suffix.is_empty() {
                ROOT.into()
            } else {
                format!("{ROOT}{suffix}/")
            };
            let kind = if suffix == "principal" {
                "<principal/>"
            } else {
                ""
            };
            status(
                &mut result,
                &location,
                &format!(
                    "<resourcetype><collection/>{kind}</resourcetype>                <current-user-principal><href>{ROOT}principal/</href></current-user-principal>                <principal-URL><href>{ROOT}principal/</href></principal-URL>                <C:calendar-home-set><href>{ROOT}calendars/</href></C:calendar-home-set>"
                ),
            );
            if suffix == "calendars" && depth == "1" {
                for key in &who.device_books {
                    match collection(app, &mut tx, who, key).await {
                        Ok(calendar) => status(
                            &mut result,
                            &format!("{ROOT}calendars/{key}/"),
                            &collection_properties(&calendar.name, calendar.access,
                                writable(&mut tx, who, &calendar).await?),
                        ),
                        Err(Fault(StatusCode::FORBIDDEN | StatusCode::NOT_FOUND, _, _)) => {}
                        Err(error) => return Err(error),
                    }
                }
            }
        }
        ("PROPFIND" | "REPORT" | "GET" | "HEAD", ["calendars", key] | ["calendars", key, _]) => {
            if !who.device_books.iter().any(|scope| scope == key) {
                return Err(NOT_FOUND);
            }
            let calendar = collection(app, &mut tx, who, key).await?;
            let path = format!("{ROOT}calendars/{key}/");
            let item = pieces.get(2).copied();
            if method.as_str() == "PROPFIND" && item.is_none() {
                status(
                    &mut result,
                    &path,
                    &collection_properties(&calendar.name, calendar.access,
                        writable(&mut tx, who, &calendar).await?),
                );
            }
            if item.is_some() || depth == "1" || method.as_str() == "REPORT" {
                if method.as_str() == "REPORT"
                    && !matches!(report.root.as_str(), "calendar-query" | "calendar-multiget")
                {
                    return Err(INVALID);
                }
                let resource_id = if let Some(name) = item {
                    let native = name.strip_suffix(".ics").and_then(|value|value.parse::<Uuid>().ok())
                        .filter(|id| format!("{id}.ics")==name);
                    Some(sqlx::query_scalar::<_,Uuid>(
                        "SELECT id FROM calendar_events WHERE organization_id=$1 AND owner_id=$2
                         AND calendar_id IS NOT DISTINCT FROM $3::uuid AND (dav_name=$4 OR (dav_name IS NULL AND id=$5))",
                    ).bind(&who.organization_id).bind(calendar.owner).bind(calendar.id).bind(name).bind(native)
                        .fetch_optional(&mut *tx).await?.ok_or(NOT_FOUND)?)
                } else { None };
                let multiget = report.root == "calendar-multiget" && item.is_none();
                let names: Vec<String> = report.hrefs.iter()
                    .filter_map(|href| href.strip_prefix(&path)).map(str::to_owned).collect();
                let selection = interchange::Selection {
                    range: report.range,
                    id: resource_id,
                    names: multiget.then_some(names.as_slice()),
                    ..Default::default()
                };
                let mut missing = report.hrefs.clone();
                let mut single = None;
                let mut withheld = 0;
                interchange::visit_resources(
                    &mut tx, who, calendar.owner, calendar.id, calendar.access, &selection, limit,
                    |entry| {
                        let href = format!("{path}{}", entry.name);
                        missing.retain(|value| value != &href);
                        let reading = matches!(*method, Method::GET | Method::HEAD);
                        if entry.oversize && (reading || limit < capacity::LARGE) {
                            return Err(TOO_LARGE);
                        }
                        let content = if entry.oversize { String::new() } else { wire(&entry) };
                        let tag = etag(&content);
                        if reading {
                            single = Some((content, tag));
                            return Ok(false);
                        }
                        let data = method.as_str() == "REPORT" && report.data;
                        let payload = if data {
                            format!(
                                "<C:calendar-data>{}</C:calendar-data>",
                                xml(&content).replace('\r', "&#13;")
                            )
                        } else {
                            String::new()
                        };
                        if entry.oversize || result.len() + payload.len() > limit {
                            if limit < capacity::LARGE {
                                return Err(TOO_LARGE);
                            }
                            // Name every event that this answer has no room for, so that the device can ask for it.
                            result.push_str(&format!(
                                "<response><href>{}</href><status>{INSUFFICIENT}</status></response>", xml(&href)));
                            withheld += 1;
                            return Ok(true);
                        }
                        status(
                            &mut result,
                            &href,
                            &format!(
                                "<resourcetype/><getetag>{}</getetag>                        <getcontenttype>text/calendar; charset=utf-8</getcontenttype>                        <getcontentlength>{}</getcontentlength>{payload}",
                                xml(&tag),
                                content.len()
                            ),
                        );
                        Ok(true)
                    },
                )
                .await?;
                if let Some((content, tag)) = single {
                    let current = headers
                        .get(header::IF_NONE_MATCH)
                        .is_some_and(|value| value.as_bytes() == tag.as_bytes());
                    let mut fields = HeaderMap::new();
                    fields.insert(header::CONTENT_TYPE, HeaderValue::from_static("text/calendar; charset=utf-8"));
                    fields.insert(header::ETAG, HeaderValue::from_str(&tag).map_err(|_| INVALID)?);
                    return Ok((
                        if current { StatusCode::NOT_MODIFIED } else { StatusCode::OK },
                        fields,
                        if current || *method == Method::HEAD { String::new() } else { content },
                    ));
                }
                if withheld > 0 && !multiget {
                    result.push_str(&format!(
                        "<response><href>{}</href><status>{INSUFFICIENT}</status><error><number-of-matches-within-limits/></error></response>",
                        xml(&path)));
                }
                if matches!(*method, Method::GET | Method::HEAD) {
                    return Err(NOT_FOUND);
                }
                for href in missing {
                    if href.starts_with(&path) {
                        result.push_str(&format!("<response><href>{}</href><status>HTTP/1.1 404 Not Found</status></response>",xml(&href)));
                    }
                }
            }
        }
        _ => return Err(NOT_FOUND),
    }
    result.push_str("</multistatus>");
    let mut fields = HeaderMap::new();
    fields.insert(header::CONTENT_TYPE, HeaderValue::from_static("application/xml; charset=utf-8"));
    fields.insert(header::HeaderName::from_static("dav"), HeaderValue::from_static("1, calendar-access"));
    Ok((StatusCode::MULTI_STATUS, fields, result))
}
