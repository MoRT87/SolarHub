//! API REST + SSE + dashboard web mínimo de SolarHub.

use axum::extract::{Path, Query, Request, State};
use axum::http::StatusCode;
use axum::middleware::{self, Next};
use axum::response::sse::{Event, KeepAlive, Sse};
use axum::response::{Html, IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use chrono::Utc;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use solarhub_core::{Measurement, Store};
use std::convert::Infallible;
use std::sync::Arc;
use tokio::sync::broadcast;

use crate::alarms::AlarmEngine;
use crate::AdapterMap;

#[derive(Clone)]
pub struct ApiState {
    pub store: Arc<Store>,
    pub token: Option<String>,
    pub events: broadcast::Sender<Measurement>,
    pub adapters: AdapterMap,
    pub alarms: Arc<AlarmEngine>,
}

pub fn router(state: ApiState) -> Router {
    Router::new()
        .route("/", get(dashboard))
        .route("/api/v1/health", get(health))
        .route("/api/v1/devices", get(list_devices))
        .route("/api/v1/devices/{id}/latest", get(latest))
        .route("/api/v1/devices/{id}/series", get(series))
        .route("/api/v1/devices/{id}/write", post(write_register))
        .route("/api/v1/adapters", get(list_adapters))
        .route("/api/v1/alarms", get(list_alarms))
        .route("/api/v1/events", get(events))
        .layer(middleware::from_fn_with_state(state.clone(), auth_middleware))
        .with_state(state)
}

fn error_response(status: StatusCode, msg: impl Into<String>) -> Response {
    (status, Json(json!({ "error": msg.into() }))).into_response()
}

fn internal_error(e: anyhow::Error) -> Response {
    error_response(StatusCode::INTERNAL_SERVER_ERROR, e.to_string())
}

async fn auth_middleware(
    State(state): State<ApiState>,
    req: Request,
    next: Next,
) -> Response {
    let token = match state.token.as_deref() {
        Some(t) if !t.is_empty() => t,
        _ => return next.run(req).await,
    };
    let path = req.uri().path();
    if path == "/" || path == "/api/v1/health" {
        return next.run(req).await;
    }

    let header_ok = req
        .headers()
        .get("authorization")
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.strip_prefix("Bearer "))
        .map(|t| t == token)
        .unwrap_or(false);
    let query_ok = req
        .uri()
        .query()
        .map(|q| {
            q.split('&').any(|kv| {
                let mut parts = kv.splitn(2, '=');
                parts.next() == Some("token") && parts.next() == Some(token)
            })
        })
        .unwrap_or(false);

    if header_ok || query_ok {
        next.run(req).await
    } else {
        error_response(StatusCode::UNAUTHORIZED, "no autorizado")
    }
}

async fn dashboard() -> Html<&'static str> {
    Html(include_str!("dashboard.html"))
}

async fn health() -> Json<Value> {
    Json(json!({
        "status": "ok",
        "service": "solarhub",
        "version": env!("CARGO_PKG_VERSION"),
        "ts": Utc::now().to_rfc3339(),
    }))
}

async fn list_devices(State(state): State<ApiState>) -> Response {
    match state.store.list_devices() {
        Ok(devices) => Json(json!({ "devices": devices })).into_response(),
        Err(e) => internal_error(e),
    }
}

async fn latest(State(state): State<ApiState>, Path(id): Path<String>) -> Response {
    match state.store.latest(&id) {
        Ok(Some(m)) => Json(m).into_response(),
        Ok(None) => error_response(StatusCode::NOT_FOUND, "dispositivo o muestra no encontrada"),
        Err(e) => internal_error(e),
    }
}

#[derive(Debug, Deserialize)]
struct SeriesQuery {
    from: Option<String>,
    to: Option<String>,
    limit: Option<usize>,
}

async fn series(
    State(state): State<ApiState>,
    Path(id): Path<String>,
    Query(q): Query<SeriesQuery>,
) -> Response {
    match state
        .store
        .series(&id, q.from.as_deref(), q.to.as_deref(), q.limit)
    {
        Ok(samples) => Json(json!({ "device_id": id, "samples": samples })).into_response(),
        Err(e) => internal_error(e),
    }
}

#[derive(Debug, Deserialize)]
struct WriteRequest {
    key: String,
    value: String,
}

async fn write_register(
    State(state): State<ApiState>,
    Path(id): Path<String>,
    Json(req): Json<WriteRequest>,
) -> Response {
    let Some(adapter) = state.adapters.get(&id).cloned() else {
        return error_response(
            StatusCode::NOT_FOUND,
            "dispositivo sin adaptador controlable",
        );
    };
    if !adapter.capabilities().control {
        return error_response(StatusCode::BAD_REQUEST, "el adaptador es solo lectura");
    }
    match adapter.write(&req.key, &req.value).await {
        Ok(()) => Json(json!({
            "ok": true,
            "device_id": id,
            "key": req.key,
            "value": req.value,
        }))
        .into_response(),
        Err(e) => error_response(StatusCode::BAD_REQUEST, e.to_string()),
    }
}

#[derive(Debug, Serialize)]
struct AdapterInfo {
    id: String,
    name: &'static str,
    brands: &'static [&'static str],
    read: bool,
    control: bool,
}

async fn list_adapters(State(state): State<ApiState>) -> Json<Value> {
    let mut list: Vec<AdapterInfo> = state
        .adapters
        .iter()
        .map(|(id, a)| {
            let caps = a.capabilities();
            AdapterInfo {
                id: id.clone(),
                name: a.name(),
                brands: a.brands(),
                read: caps.read,
                control: caps.control,
            }
        })
        .collect();
    list.sort_by(|a, b| a.id.cmp(&b.id));
    Json(json!({ "adapters": list }))
}

async fn list_alarms(State(state): State<ApiState>) -> Response {
    match state.store.list_events(100) {
        Ok(events) => Json(json!({
            "active": state.alarms.active(),
            "events": events,
        }))
        .into_response(),
        Err(e) => internal_error(e),
    }
}

async fn events(
    State(state): State<ApiState>,
) -> Sse<impl futures_util::Stream<Item = Result<Event, Infallible>>> {
    let mut rx = state.events.subscribe();
    let stream = async_stream::stream! {
        loop {
            match rx.recv().await {
                Ok(measurement) => {
                    let data = serde_json::to_string(&measurement).unwrap_or_else(|_| "{}".to_string());
                    yield Ok(Event::default().event("measurement").data(data));
                }
                Err(broadcast::error::RecvError::Lagged(_)) => continue,
                Err(broadcast::error::RecvError::Closed) => break,
            }
        }
    };
    Sse::new(stream).keep_alive(KeepAlive::default())
}
