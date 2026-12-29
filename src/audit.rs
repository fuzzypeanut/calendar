use anyhow::{Context, Result, anyhow};
use axum::http::Method;
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use chrono::{DateTime, Utc};
use fuzzypeanut_sdk::Client;
use ring::signature::Ed25519KeyPair;
use serde::Deserialize;
use serde_json::{Value, json};
use sqlx::PgPool;
use std::{sync::Arc, time::Duration};
use uuid::Uuid;

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub(crate) struct Config {
    origin: String,
    issuer: String,
    key: String,
}

pub(crate) struct Delivery {
    client: Client,
    issuer: String,
    signer: Ed25519KeyPair,
    organization: String,
}

#[derive(sqlx::FromRow)]
struct Change {
    audit_id: Uuid,
    owner_id: Uuid,
    request_id: Uuid,
    event_id: Uuid,
    operation: String,
    resource_kind: String,
    changed_at: DateTime<Utc>,
}

impl Delivery {
    pub(crate) fn new(config: Config, organization: String, ca: &[u8]) -> Result<Self> {
        let client = Client::new(&config.origin, ca)
            .map_err(|_| anyhow!("invalid Audit origin or trust root"))?;
        let key = URL_SAFE_NO_PAD
            .decode(config.key)
            .context("invalid Audit key encoding")?;
        let signer = Ed25519KeyPair::from_pkcs8_maybe_unchecked(&key)
            .map_err(|_| anyhow!("invalid Audit key"))?;
        Ok(Self {
            client,
            issuer: config.issuer,
            signer,
            organization,
        })
    }

    pub(crate) async fn run(self: Arc<Self>, db: PgPool) {
        loop {
            match self.deliver_batch(&db).await {
                Ok(16) => continue,
                Ok(_) => tokio::time::sleep(Duration::from_secs(1)).await,
                Err(error) => {
                    eprintln!("Calendar audit delivery pending: {error}");
                    tokio::time::sleep(Duration::from_secs(5)).await;
                }
            }
        }
    }

    async fn deliver_batch(&self, db: &PgPool) -> Result<usize> {
        let changes: Vec<Change> = sqlx::query_as(
            "SELECT audit_id, owner_id, request_id, event_id, operation, resource_kind, changed_at
             FROM calendar_event_changes WHERE organization_id = $1 AND audit_delivered_at IS NULL
             AND (audit_refused_at IS NULL OR audit_refused_at < now() - interval '1 hour')
             ORDER BY audit_refused_at NULLS FIRST, changed_at, audit_id LIMIT 16",
        )
        .bind(&self.organization)
        .fetch_all(db)
        .await?;
        for change in &changes {
            if let Some(status) = self.send(change).await? {
                // The records after it must not wait. It is kept, and tried again in an hour.
                eprintln!("Calendar audit record {} was refused with HTTP {status}", change.audit_id);
                sqlx::query("UPDATE calendar_event_changes SET audit_refused_at = now()
                             WHERE organization_id = $1 AND audit_id = $2 AND audit_delivered_at IS NULL")
                    .bind(&self.organization).bind(change.audit_id).execute(db).await?;
                continue;
            }
            sqlx::query("UPDATE calendar_event_changes SET audit_delivered_at = now()
                         WHERE organization_id = $1 AND audit_id = $2 AND audit_delivered_at IS NULL")
                .bind(&self.organization).bind(change.audit_id).execute(db).await?;
        }
        Ok(changes.len())
    }

    /// Deliver one record. Some(status) means that Audit refused this record; an error means that nothing can be
    /// delivered now, for example because Audit is away or does not accept Calendar's proof.
    async fn send(&self, change: &Change) -> Result<Option<u16>> {
        let action = format!(
            "org.fuzzypeanut.calendar.{}.{}",
            change.resource_kind, change.operation
        );
        let now = Utc::now().timestamp();
        let header = URL_SAFE_NO_PAD.encode(br#"{"alg":"EdDSA","typ":"JWT"}"#);
        let claims = json!({
            "iss": self.issuer, "aud": "fp.audit", "sub": change.owner_id,
            "iat": now, "nbf": now, "exp": now + 5, "jti": Uuid::new_v4(),
            "scope": "audit:write", "organization_id": self.organization,
            "action": action, "target": change.event_id, "event_id": change.audit_id
        });
        let message = format!(
            "{header}.{}",
            URL_SAFE_NO_PAD.encode(serde_json::to_vec(&claims)?)
        );
        let proof = format!(
            "{message}.{}",
            URL_SAFE_NO_PAD.encode(self.signer.sign(message.as_bytes()))
        );
        let event = json!({
            "id": change.audit_id, "organizationId": self.organization, "actorId": change.owner_id,
            "action": action, "outcome": "success", "target": change.event_id,
            "occurredAt": change.changed_at, "requestId": change.request_id
        });
        let answer = self.client
            .request::<Value>(
                Method::POST,
                "/api/v1/audit/records",
                &proof,
                Some(&event),
                None,
            )
            .await;
        match answer {
            Ok(_) => Ok(None),
            Err(fuzzypeanut_sdk::Error::Api { status: status @ (400 | 409 | 413 | 422), .. }) => Ok(Some(status)),
            Err(fuzzypeanut_sdk::Error::Api { status, .. }) => Err(anyhow!("platform Audit returned HTTP {status}")),
            Err(_) => Err(anyhow!("platform Audit request failed")),
        }
    }
}
