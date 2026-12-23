use actix_web::http::{StatusCode, header};
use actix_web::{HttpRequest, HttpResponse, ResponseError, web};
use bytes::Bytes;
use chrono::Utc;

use crate::auth::SentryAuth;
use crate::config::Config;
use crate::db::DbPool;
use crate::digest::processors::Processors;
use crate::error::{AppError, AppResult, INTERNAL_ERROR_MESSAGE};
use crate::ingest::forward::Forwarder;
use crate::ingest::{decompression, otlp, pipeline, read_body};
use crate::models::Product;
use crate::models::monitor::{CheckIn, CheckInStatus};
use crate::services::{CleanupJob, RateLimitService};

/// Response for successful ingestion.
/// `id` is absent for session-only envelopes, mirroring Relay's StoreResponse.
#[derive(serde::Serialize)]
pub struct IngestResponse {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
}

pub async fn ingest_envelope(
    pool: web::Data<DbPool>,
    config: web::Data<Config>,
    req: HttpRequest,
    auth: SentryAuth,
    payload: web::Payload,
    processors: web::Data<Processors>,
) -> AppResult<HttpResponse> {
    ingest(pool, config, req, auth, payload, processors, Body::Envelope).await
}

/// Relay's legacy store endpoint: a JSON event becomes the one item of an
/// envelope, and an envelope body is taken as it is.
pub async fn ingest_store(
    pool: web::Data<DbPool>,
    config: web::Data<Config>,
    req: HttpRequest,
    auth: SentryAuth,
    payload: web::Payload,
    processors: web::Data<Processors>,
) -> AppResult<HttpResponse> {
    let is_envelope = req
        .headers()
        .get(actix_web::http::header::CONTENT_TYPE)
        .is_some_and(|v| v.as_bytes().starts_with(b"application/x-sentry-envelope"));
    let body = if is_envelope {
        Body::Envelope
    } else {
        Body::Event
    };
    ingest(pool, config, req, auth, payload, processors, body).await
}

/// Relay's OTLP endpoint for traces: an OpenTelemetry exporter's spans become
/// an envelope of v2 spans. Every answer is in the exporter's own format,
/// a refused key included, so nothing here is left to the extractors.
pub async fn ingest_otlp_traces(
    pool: web::Data<DbPool>,
    config: web::Data<Config>,
    req: HttpRequest,
    auth: AppResult<SentryAuth>,
    payload: web::Payload,
    processors: web::Data<Processors>,
) -> HttpResponse {
    let Some(format) = otlp::Format::of(&req) else {
        return otlp::Format::Json.refused(
            StatusCode::UNSUPPORTED_MEDIA_TYPE,
            "Content-Type must be application/x-protobuf or application/json".to_string(),
        );
    };
    let answer = async {
        let body = Body::OtlpTraces(format);
        ingest(pool, config, req, auth?, payload, processors, body).await
    }
    .await;
    let (response, message) = match answer {
        Ok(response) if response.status().is_success() => return format.accepted(),
        Ok(response) => {
            let reason = response.status().canonical_reason().unwrap_or_default();
            (response, reason.to_string())
        }
        Err(e) => {
            let message = match e.status_code().is_server_error() {
                true => INTERNAL_ERROR_MESSAGE.to_string(),
                false => e.to_string(),
            };
            (e.error_response(), message)
        }
    };
    let mut refused = format.refused(response.status(), message);
    // When to come back, and the incident a 5xx is logged under.
    for (name, value) in response.headers() {
        if *name != header::CONTENT_TYPE && *name != header::CONTENT_LENGTH {
            refused.headers_mut().insert(name.clone(), value.clone());
        }
    }
    refused
}

/// What a request's body is, before it is an envelope.
#[derive(Clone, Copy)]
enum Body {
    Envelope,
    Event,
    OtlpTraces(otlp::Format),
}

impl Body {
    /// The most bytes of it, on the wire or decoded.
    fn limit(self) -> usize {
        match self {
            Self::Envelope | Self::Event => decompression::MAX_DECOMPRESSED_SIZE,
            Self::OtlpTraces(_) => otlp::MAX_BODY_SIZE,
        }
    }

    async fn into_envelope(self, body: Bytes) -> AppResult<Bytes> {
        match self {
            Self::Envelope => Ok(body),
            Self::Event => event_envelope(body),
            Self::OtlpTraces(format) if body.len() <= decompression::INLINE_DECODE_LIMIT => {
                otlp::envelope(&body, format)
            }
            // Off the worker thread, which serves every other request on it.
            Self::OtlpTraces(format) => {
                tokio::task::spawn_blocking(move || otlp::envelope(&body, format))
                    .await
                    .map_err(|e| AppError::Internal(format!("OTLP decoding stopped: {e}")))?
            }
        }
    }
}

/// The few fields Relay's `parse_event` reads before building the envelope.
#[derive(serde::Deserialize)]
struct MinimalEvent {
    event_id: Option<String>,
    #[serde(rename = "type")]
    ty: Option<String>,
}

fn event_envelope(event: Bytes) -> AppResult<Bytes> {
    let minimal: MinimalEvent = serde_json::from_slice(&event)
        .map_err(|e| AppError::Validation(format!("Invalid event JSON: {e}")))?;
    let header = match minimal.event_id {
        Some(id) => serde_json::json!({ "event_id": id }),
        None => serde_json::json!({}),
    };
    let item_type = match minimal.ty.as_deref() {
        Some("transaction") => "transaction",
        _ => "event",
    };
    let mut envelope = format!(
        "{header}\n{{\"type\":\"{item_type}\",\"length\":{}}}\n",
        event.len()
    )
    .into_bytes();
    envelope.extend_from_slice(&event);
    Ok(Bytes::from(envelope))
}

async fn ingest(
    pool: web::Data<DbPool>,
    config: web::Data<Config>,
    req: HttpRequest,
    auth: SentryAuth,
    payload: web::Payload,
    processors: web::Data<Processors>,
    kind: Body,
) -> AppResult<HttpResponse> {
    if !decompression::is_supported(decompression::content_encoding(&req)?.as_deref()) {
        return Ok(HttpResponse::UnsupportedMediaType()
            .insert_header((header::ACCEPT_ENCODING, decompression::ACCEPT_ENCODING))
            .finish());
    }
    let forward_dsn = auth.project.forward_dsn.as_deref().filter(|_| {
        // Relay takes one trace per envelope of v2 spans, and an exporter's
        // batch has many.
        auth.project.forward_enabled
            && !matches!(kind, Body::OtlpTraces(_))
            && !req
                .headers()
                .contains_key(crate::ingest::forward::FORWARDED_HEADER)
    });
    // A refused body is still read when it has to be forwarded.
    let refused = match (refusal(&processors, &config, &auth)?, forward_dsn) {
        (Some(refused), None) => return Ok(refused),
        (refused, _) => refused,
    };
    // Held until the envelope is parsed: see `LARGE_BODY_SLOTS`.
    let read = async {
        let (body, large_body) = read_body(auth.project.id, &req, payload, kind.limit()).await?;
        AppResult::Ok((kind.into_envelope(body).await?, large_body))
    }
    .await;
    // A refused SDK hears 429 and backs off, whatever its body was.
    let (body, large_body) = match read {
        Ok(read) => read,
        Err(e) => return refused.ok_or(e),
    };
    // Before the quota and the filters, so Sentry keeps receiving what it
    // did before Rustrak was put in front of it.
    if let (Some(dsn), Some(forwarder)) = (forward_dsn, req.app_data::<web::Data<Forwarder>>()) {
        forwarder.send(dsn, &req, &body);
    }
    if let Some(refused) = refused {
        return Ok(refused);
    }
    // Again now: requests that passed together may have used the last of
    // the quota while this body arrived.
    if let Some(refused) = refusal(&processors, &config, &auth)? {
        return Ok(refused);
    }
    let ingested_at = Utc::now();
    let remote_addr = req
        .connection_info()
        .realip_remote_addr()
        .map(|s| s.to_string());
    let shed = req
        .app_data::<web::Data<CleanupJob>>()
        .and_then(|job| job.rewriting())
        .map_or(&[][..], |table| pipeline::shed_by(&table));
    let (id, turned_away) = pipeline::process_envelope(
        &processors,
        pool.get_ref(),
        &auth.project,
        body,
        remote_addr,
        &auth.project.data_scrubbing(&config.data_scrubbing()),
        ingested_at,
        large_body,
        shed,
    )
    .await?;
    if turned_away {
        // Relay's answer when it drops some items for a rate limit and
        // queues the rest: a 429 naming the limited categories, which SDKs
        // stop sending for that long while still sending the others.
        let retry_after = crate::error::RETRY_AFTER_SECS;
        return Ok(HttpResponse::TooManyRequests()
            .insert_header(("Retry-After", retry_after.to_string()))
            .insert_header((
                "X-Sentry-Rate-Limits",
                format!("{retry_after}:{}:organization", shed.join(";")),
            ))
            .json(IngestResponse { id }));
    }
    Ok(HttpResponse::Ok().json(IngestResponse { id }))
}

/// Shedding and the quota. They need no body, so they run before reading up
/// to 100 MiB of it (or holding a large-body slot for it), and again once
/// it has arrived.
fn refusal(
    processors: &Processors,
    config: &Config,
    auth: &SentryAuth,
) -> AppResult<Option<HttpResponse>> {
    let pending = processors.errors.pending().counts(auth.project.id);
    processors.admit(pending.installation)?;
    let Some(exceeded) = RateLimitService::check_quota(
        &auth.installation_quota,
        &auth.project,
        &config.rate_limit,
        pending,
    ) else {
        return Ok(None);
    };
    log::warn!(
        "Rate limit exceeded for project {}: retry_after={}s",
        auth.project.id,
        exceeded.retry_after
    );
    Ok(Some(
        HttpResponse::TooManyRequests()
            .insert_header(("Retry-After", exceeded.retry_after.to_string()))
            .insert_header(("X-Sentry-Rate-Limits", exceeded.sentry_rate_limits_header()))
            .json(serde_json::json!({
                "error": "rate_limit_exceeded",
                "retry_after": exceeded.retry_after
            })),
    ))
}

/// OPTIONS for CORS preflight (handled by middleware, but kept for explicit routing)
pub async fn options() -> HttpResponse {
    HttpResponse::Ok().finish()
}

pub fn configure(cfg: &mut web::ServiceConfig) {
    let options = || web::method(actix_web::http::Method::OPTIONS).to(options);
    cfg.service(
        web::resource("/api/{project_id}/envelope/")
            .route(web::post().to(ingest_envelope))
            .route(options()),
    )
    .service(
        web::resource("/api/{project_id}/store/")
            .route(web::post().to(ingest_store))
            .route(options()),
    );
    for path in [
        "/api/{project_id}/integration/otlp/v1/traces",
        "/api/{project_id}/integration/otlp/v1/traces/",
    ] {
        cfg.service(
            web::resource(path)
                .route(web::post().to(ingest_otlp_traces))
                .route(options()),
        );
    }
    for path in [
        "/api/{project_id}/cron/{monitor_slug}/{sentry_key}/",
        "/api/{project_id}/cron/{monitor_slug}/{sentry_key}",
        "/api/{project_id}/cron/{monitor_slug}/",
        "/api/{project_id}/cron/{monitor_slug}",
    ] {
        cfg.service(web::resource(path).route(web::route().to(cron_check_in)));
    }
}

/// Query string of Relay's HTTP check-in endpoint (endpoints/monitor.rs).
#[derive(serde::Deserialize)]
pub struct CronQuery {
    status: CheckInStatus,
    check_in_id: Option<uuid::Uuid>,
    environment: Option<String>,
    duration: Option<f64>,
}

/// Relay's HTTP check-in endpoint, for jobs that check in with `curl`. A
/// JSON body is a full check-in (the slug in the path wins); otherwise the
/// query string carries it and no `monitor_config`. Answers 202 like Relay,
/// but a check-in that cannot be recorded is a 400 with the reason, not a
/// silent drop: nothing else would tell a `curl` user.
pub async fn cron_check_in(
    pool: web::Data<DbPool>,
    processors: web::Data<Processors>,
    req: HttpRequest,
    auth: SentryAuth,
    payload: web::Payload,
) -> AppResult<HttpResponse> {
    // Shedding only: Relay limits check-ins by their own monitor category,
    // never by the error-event quota.
    processors.admit(
        processors
            .errors
            .pending()
            .counts(auth.project.id)
            .installation,
    )?;
    // The envelope endpoint's reader, held to the `check_in` item's size: a
    // body that stops arriving is refused instead of holding the request open.
    let (body, large_body) = read_body(
        auth.project.id,
        &req,
        payload,
        crate::ingest::parser::MAX_CHECK_IN_SIZE,
    )
    .await?;
    let slug = req.match_info().get("monitor_slug").unwrap_or_default();
    let is_json = req
        .headers()
        .get(actix_web::http::header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.starts_with("application/json"));

    let check_in = if is_json {
        CheckIn::parse_as(&body, Some(slug))?
    } else {
        let query = web::Query::<CronQuery>::from_query(req.query_string())
            .map_err(|e| AppError::Validation(format!("Invalid check-in query: {e}")))?
            .into_inner();
        CheckIn::new(
            query.check_in_id.unwrap_or_default(),
            slug,
            query.status,
            query.environment,
            query.duration,
            None,
            None,
        )?
    };
    // Parsed: the body's slot is not held through the database write.
    drop((body, large_body));

    // Crons turned off: accepted and not stored, the same answer the envelope
    // path gives, so a monitored job never sees a failure from its monitor.
    if !auth.project.keeps(Product::Crons) {
        return Ok(HttpResponse::Accepted().finish());
    }

    pipeline::process_check_in(
        &processors,
        &pool,
        auth.project.id,
        Ok(check_in),
        Utc::now(),
    )
    .await?;
    Ok(HttpResponse::Accepted().finish())
}
