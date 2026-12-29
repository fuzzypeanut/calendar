#[cfg(test)]
mod allocations;
mod audit;
mod booking;
mod calendars;
mod capacity;
mod dav;
mod event;
mod guard;
mod invitations;
mod interchange;
mod interchange_import;
mod mail_scheduling;
mod preferences;
mod recurrence;
mod routes;
mod series;
mod settings;
mod sharing;
mod storage;
mod subscriptions;

use anyhow::{Result, ensure};
use axum::{
    Json, Router,
    extract::{DefaultBodyLimit, State},
    http::{HeaderMap, StatusCode, header},
    response::{IntoResponse, Response},
    routing::get,
};
use axum_server::tls_rustls::RustlsConfig;
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use fuzzypeanut_sdk::{ApplicationAccess, Client, ResourceReference, application_access};
use ring::signature::Ed25519KeyPair;
use rustls::{
    RootCertStore, ServerConfig,
    pki_types::{CertificateDer, PrivateKeyDer, pem::PemObject},
    server::WebPkiClientVerifier,
};
use serde::Deserialize;
use serde_json::{Value, json};
use sqlx::{
    PgPool,
    postgres::{PgConnectOptions, PgPoolOptions, PgSslMode},
};
use std::{fs, net::SocketAddr, path::Path, sync::Arc};
use uuid::Uuid;

const PLUGIN: &str = "org.fuzzypeanut.calendar";
const ACTION: &str = "org.fuzzypeanut.calendar.personal";
const PATH: &str = "/api/v1/plugins/org.fuzzypeanut.calendar/events";
const BUNDLE: &str = "/run/fp/workload";

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct Config {
    database_url: String,
    authorization_origin: String,
    workload_identity: String,
    organization: String,
    audit: audit::Config,
}
struct App {
    db: PgPool,
    organization: String,
    authorization: Client,
    principal: String,
    readiness: Arc<Ed25519KeyPair>,
    access: ApplicationAccess,
    subscriptions: subscriptions::Policy,
    capacity: capacity::Capacity,
}

#[derive(Deserialize)]
struct Claims {
    sub: Uuid,
    organization_id: String,
    device_protocol: Option<String>,
    #[serde(default)]
    device_books: Vec<String>,
    #[serde(skip)]
    delegation: String,
}

struct Fault(StatusCode, &'static str, &'static str);
const INVALID: Fault = Fault(
    StatusCode::BAD_REQUEST,
    "INVALID_REQUEST",
    "Check the event or request details.",
);
const UNAUTHORIZED: Fault = Fault(
    StatusCode::UNAUTHORIZED,
    "AUTHENTICATION_REQUIRED",
    "Sign in to access Calendar.",
);
const DENIED: Fault = Fault(
    StatusCode::FORBIDDEN,
    "ACCESS_DENIED",
    "Calendar access was denied.",
);
const UNAVAILABLE: Fault = Fault(
    StatusCode::SERVICE_UNAVAILABLE,
    "CALENDAR_UNAVAILABLE",
    "Calendar is temporarily unavailable.",
);

impl IntoResponse for Fault {
    fn into_response(self) -> Response {
        let mut response = (
            self.0,
            Json(json!({"code":self.1,"message":self.2,"requestId":Uuid::new_v4()})),
        )
            .into_response();
        if self.1 == capacity::BUSY.1 {
            response.headers_mut().insert(header::RETRY_AFTER, header::HeaderValue::from_static("5"));
        }
        response
    }
}
impl From<sqlx::Error> for Fault {
    fn from(_: sqlx::Error) -> Self {
        UNAVAILABLE
    }
}

async fn actor(app: &App, headers: &HeaderMap) -> Result<Claims, Fault> {
    authenticate(app,headers,false).await
}

async fn authenticate(app: &App, headers: &HeaderMap, device: bool) -> Result<Claims, Fault> {
    route_actor(app, headers, device, ACTION, "personal").await
}

async fn route_actor(
    app: &App, headers: &HeaderMap, device: bool, action: &str, route: &str,
) -> Result<Claims, Fault> {
    let mut auth = headers.get_all(header::AUTHORIZATION).iter();
    let token = auth
        .next()
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.strip_prefix("Bearer "))
        .filter(|value| value.len() <= 4096)
        .ok_or(UNAUTHORIZED)?;
    if auth.next().is_some() || headers.contains_key(header::COOKIE) {
        return Err(UNAUTHORIZED);
    }
    let (_, claims) = token
        .split_once('.')
        .and_then(|(first, tail)| tail.split_once('.').map(|(claims, _)| (first, claims)))
        .ok_or(UNAUTHORIZED)?;
    let bytes = URL_SAFE_NO_PAD.decode(claims).map_err(|_| UNAUTHORIZED)?;
    let mut claims: Claims = serde_json::from_slice(&bytes).map_err(|_| UNAUTHORIZED)?;
    if (device && (claims.device_protocol.as_deref() != Some("caldav") || !(1..=32).contains(&claims.device_books.len())))
        || (!device && claims.device_protocol.is_some()) {
        return Err(UNAUTHORIZED);
    }
    if claims.organization_id != app.organization {
        return Err(DENIED);
    }
    let resource = ResourceReference {
        organization_id: claims.organization_id.clone(),
        owner: PLUGIN.into(),
        resource_type: "platform.route".into(),
        id: route.into(),
        capability_version: "1.0.0".into(),
    };
    // The Authorization authority validates the signature and exact claims of this same proof.
    match app
        .authorization
        .authorization(action, &resource, token)
        .await
    {
        Ok(true) => {
            claims.delegation = token.to_owned();
            Ok(claims)
        },
        Ok(false)
        | Err(fuzzypeanut_sdk::Error::Api {
            status: 401 | 403, ..
        }) => Err(DENIED),
        Err(_) => Err(UNAVAILABLE),
    }
}

#[derive(Deserialize)]
struct Challenge {
    challenge: Uuid,
}

/// Ready while the database answers. Paused subscriptions are reported, but do not make Calendar unhealthy.
async fn health(State(app): State<Arc<App>>) -> Result<Json<Value>, Fault> {
    sqlx::query("SELECT id FROM calendar_events LIMIT 0")
        .execute(&app.db)
        .await?;
    Ok(Json(json!({"background":subscriptions::background(&app).await?})))
}

async fn readiness(
    State(app): State<Arc<App>>,
    Json(challenge): Json<Challenge>,
) -> Result<Json<Value>, Fault> {
    let _ = health(State(app.clone())).await?;
    let now = chrono::Utc::now().timestamp();
    let header = URL_SAFE_NO_PAD.encode(br#"{"alg":"EdDSA","typ":"JWT"}"#);
    let claims = URL_SAFE_NO_PAD.encode(
        serde_json::to_vec(&json!({
            "iss":app.principal,"sub":app.principal,"aud":"fp.identity","iat":now,"nbf":now,
            "exp":now+5,"jti":challenge.challenge,"scope":"identity:workload-readiness"
        }))
        .map_err(|_| UNAVAILABLE)?,
    );
    let message = format!("{header}.{claims}");
    let signature = URL_SAFE_NO_PAD.encode(app.readiness.sign(message.as_bytes()));
    Ok(Json(json!({"proof":format!("{message}.{signature}")})))
}

/// Prepares a connection for its next user when it comes back to the pool, also from a request that gave up at a time
/// limit or because its client went away. It covers two faults of sqlx 0.8.6, which 0.9.1 repairs, and a habit:
/// - A statement that fails after its request gave up leaves its error on the connection. sqlx then closes the
///   connection, which over TLS waits for PostgreSQL to say more and may never end, and the pool counts it as taken for
///   good. When every connection is lost, nothing is answered until a restart (issue 4449). So the error is read here.
/// - A `begin` that is given up leaves its transaction open. The next statement without a transaction of its own runs in
///   it, is answered as done and is never committed (issue 4393). So any open transaction is ended here. The pair does
///   nothing on a sound connection; `ROLLBACK` alone would put a warning into PostgreSQL's log each time. In a failed
///   transaction `BEGIN` is refused, and then only `ROLLBACK` helps.
/// - A connection keeps its buffers at the size of the largest content it has carried. So they shrink here; the last one
///   goes with the ping that the pool sends next.
async fn tidy(connection: &mut sqlx::PgConnection) -> std::result::Result<bool, sqlx::Error> {
    use sqlx::{Connection, Executor};
    let mut result = connection.execute("BEGIN; ROLLBACK").await;
    for _ in 0..3 {
        if !matches!(result, Err(sqlx::Error::Database(_))) { break; }
        result = connection.execute("ROLLBACK").await;
    }
    result?;
    connection.shrink_buffers();
    Ok(true)
}
#[tokio::main]
async fn main() -> Result<()> {
    guard::quiet_panics();
    rustls::crypto::ring::default_provider()
        .install_default()
        .map_err(|_| anyhow::anyhow!("TLS provider unavailable"))?;
    if std::env::args().nth(1).as_deref() == Some("migrate") {
        let path = std::env::var("FP_DATABASE_URL_FILE")?;
        let options = fs::read_to_string(path)?
            .trim()
            .parse::<PgConnectOptions>()?
            .ssl_mode(PgSslMode::VerifyFull);
        let db = PgPoolOptions::new()
            .max_connections(2)
            .connect_with(options)
            .await?;
        sqlx::migrate!().run(&db).await?;
        return Ok(());
    }
    let bundle = Path::new(BUNDLE);
    let config: Config = serde_json::from_slice(&fs::read(bundle.join("application.json"))?)?;
    let ca_path = bundle.join("gateway-ca.crt");
    let options = config
        .database_url
        .parse::<PgConnectOptions>()?
        .ssl_mode(PgSslMode::VerifyFull)
        .ssl_root_cert(&ca_path);
    // A statement of a request ends in time, so that no connection is held for ever. No statement needs that long: an
    // import and a long list are many short ones. Migrations use their own connections above.
    let options = options.options([("statement_timeout", "25000"), ("lock_timeout", "20000")]);
    let db = PgPoolOptions::new()
        .max_connections(8)
        .after_release(|connection, _| Box::pin(tidy(connection)))
        .connect_with(options)
        .await?;
    let authorization = Client::new(&config.authorization_origin, &fs::read(&ca_path)?)
        .map_err(|_| anyhow::anyhow!("invalid Authorization configuration"))?;
    ensure!(
        config.workload_identity.starts_with("fp.workload."),
        "invalid workload identity"
    );
    let readiness_key =
        Ed25519KeyPair::from_pkcs8_maybe_unchecked(&fs::read(bundle.join("readiness.pk8"))?)
            .map_err(|_| anyhow::anyhow!("invalid readiness key"))?;
    let readiness_key = Arc::new(readiness_key);
    let signer = readiness_key.clone();
    let access = ApplicationAccess::new(
        config.workload_identity.clone(),
        application_access::Route { action: ACTION.into(), route_id: "personal".into(), capability_version: "1.0.0".into() },
        move |message| signer.sign(message).as_ref().to_vec(),
    );
    let mut roots = RootCertStore::empty();
    for cert in CertificateDer::pem_file_iter(&ca_path)? {
        roots.add(cert?)?;
    }
    let client = WebPkiClientVerifier::builder(Arc::new(roots)).build()?;
    let certs =
        CertificateDer::pem_file_iter(bundle.join("tls.crt"))?.collect::<Result<Vec<_>, _>>()?;
    let key = PrivateKeyDer::from_pem_file(bundle.join("tls.key"))?;
    let tls = ServerConfig::builder()
        .with_client_cert_verifier(client)
        .with_single_cert(certs, key)?;
    let audit = audit::Delivery::new(
        config.audit,
        config.organization.clone(),
        &fs::read(&ca_path)?,
    )?;
    let (audit, changes) = (Arc::new(audit), db.clone());
    tokio::spawn(guard::restarted("audit delivery", move || audit.clone().run(changes.clone())));
    let state = Arc::new(App {
        db,
        organization: config.organization,
        authorization,
        principal: config.workload_identity,
        readiness: readiness_key,
        access,
        subscriptions: subscriptions::Policy::load()?,
        capacity: capacity::Capacity::new(),
    });
    let worker = state.clone();
    tokio::spawn(guard::restarted("subscription worker", move || subscriptions::run(worker.clone())));
    let app = Router::new()
        .route(PATH, get(routes::list).post(routes::change))
        .route("/api/v1/plugins/org.fuzzypeanut.calendar/resources", get(booking::discover))
        .route("/api/v1/plugins/org.fuzzypeanut.calendar/resources/availability", get(booking::availability))
        .route("/api/v1/plugins/org.fuzzypeanut.calendar/admin/resources", get(booking::catalog).post(booking::manage))
        .route("/api/v1/plugins/org.fuzzypeanut.calendar/bookings", get(booking::mine).post(booking::reserve))
        .route(
            "/api/v1/plugins/org.fuzzypeanut.calendar/calendars",
            get(calendars::list).post(calendars::create),
        )
        .route(
            "/api/v1/plugins/org.fuzzypeanut.calendar/shares",
            get(sharing::list).post(sharing::change),
        )
        .route("/api/v1/plugins/org.fuzzypeanut.calendar/shares/hidden", axum::routing::post(sharing::hide))
        .route(
            "/api/v1/plugins/org.fuzzypeanut.calendar/shares/recipients",
            axum::routing::post(sharing::search).layer(axum::extract::DefaultBodyLimit::max(4096)),
        )
        .route(
            "/api/v1/plugins/org.fuzzypeanut.calendar/availability",
            get(routes::availability),
        )
        .route("/api/v1/plugins/org.fuzzypeanut.calendar/invitations", get(invitations::list).post(invitations::reply))
        .route("/api/v1/plugins/org.fuzzypeanut.calendar/mail-scheduling", get(mail_scheduling::list).post(mail_scheduling::prepare))
        .route("/api/v1/plugins/org.fuzzypeanut.calendar/mail-replies", get(mail_scheduling::cursor).post(mail_scheduling::replies))
        .route(
            settings::SERVER, get(settings::server).put(settings::set_server),
        )
        .route(settings::ORGANIZATION, get(settings::organization).put(settings::set_organization))
        .route(settings::PERSONAL, get(settings::personal).put(settings::set_personal))
        .route(settings::EFFECTIVE, get(settings::effective))
        .route(settings::DIAGNOSIS, get(settings::diagnosis))
        .route(
            "/api/v1/plugins/org.fuzzypeanut.calendar/preferences",
            get(preferences::get).post(preferences::save),
        )
        .route("/api/v1/plugins/org.fuzzypeanut.calendar/export", get(interchange::export))
        .route("/api/v1/plugins/org.fuzzypeanut.calendar/device-calendars", axum::routing::post(dav::device_calendars))
        .route("/api/v1/plugins/org.fuzzypeanut.calendar/dav/", axum::routing::any(dav::serve))
        .route("/api/v1/plugins/org.fuzzypeanut.calendar/dav/{*path}", axum::routing::any(dav::serve))
        .route("/api/v1/plugins/org.fuzzypeanut.calendar/subscriptions", get(subscriptions::list).post(subscriptions::change))
        .layer(DefaultBodyLimit::max(64 * 1024))
        .merge(Router::new()
            .route("/api/v1/plugins/org.fuzzypeanut.calendar/import/preview", axum::routing::post(interchange_import::preview))
            .route("/api/v1/plugins/org.fuzzypeanut.calendar/import", axum::routing::post(interchange_import::commit))
            .layer(DefaultBodyLimit::max(512 * 1024)))
        .route("/health", get(health))
        .route("/.well-known/fp/readiness", axum::routing::post(readiness))
        .layer(axum::middleware::from_fn(guard::answer))
        .with_state(state);
    axum_server::bind_rustls(
        SocketAddr::from(([0, 0, 0, 0], 8080)),
        RustlsConfig::from_config(Arc::new(tls)),
    )
    .serve(app.into_make_service())
    .await?;
    Ok(())
}
