//! API REST + SSE + dashboard web mínimo de SolarHub.

use axum::extract::{Path, Query, RawQuery, Request, State};
use axum::http::header::{HeaderMap, HeaderValue, SET_COOKIE};
use axum::http::StatusCode;
use axum::middleware::{self, Next};
use axum::response::sse::{Event, KeepAlive, Sse};
use axum::response::{Html, IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use chrono::{DateTime, Duration as ChronoDuration, Utc};
use rand::RngCore;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use solarhub_core::{Measurement, Store};
use std::collections::HashMap;
use std::convert::Infallible;
use std::sync::{Arc, Mutex};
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
    pub auth_user: String,
    pub auth_password: Option<String>,
    pub sessions: Arc<Mutex<HashMap<String, DateTime<Utc>>>>,
}

impl ApiState {
    fn auth_required(&self) -> bool {
        self.auth_password.is_some() || self.token.as_deref().map(|t| !t.is_empty()).unwrap_or(false)
    }
}

pub fn router(state: ApiState) -> Router {
    Router::new()
        .route("/", get(dashboard))
        .route("/api/v1/health", get(health))
        .route("/api/v1/auth/status", get(auth_status))
        .route("/api/v1/auth/login", post(auth_login))
        .route("/api/v1/auth/logout", post(auth_logout))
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
    let path = req.uri().path();
    if matches!(
        path,
        "/" | "/api/v1/health" | "/api/v1/auth/status" | "/api/v1/auth/login" | "/api/v1/auth/logout"
    ) {
        return next.run(req).await;
    }
    if !state.auth_required() {
        return next.run(req).await;
    }
    if is_authenticated(&state, req.headers(), req.uri().query()) {
        next.run(req).await
    } else {
        error_response(StatusCode::UNAUTHORIZED, "no autorizado")
    }
}

fn cookie_value(headers: &HeaderMap, name: &str) -> Option<String> {
    let raw = headers.get("cookie")?.to_str().ok()?;
    for part in raw.split(';') {
        let mut kv = part.trim().splitn(2, '=');
        if kv.next() == Some(name) {
            return kv.next().map(|s| s.to_string());
        }
    }
    None
}

fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (x, y) in a.iter().zip(b) {
        diff |= x ^ y;
    }
    diff == 0
}

fn active_session(state: &ApiState, token: &str) -> bool {
    let mut sessions = state.sessions.lock().expect("mutex sesiones envenenado");
    let now = Utc::now();
    sessions.retain(|_, exp| *exp > now);
    sessions.contains_key(token)
}

fn is_authenticated(state: &ApiState, headers: &HeaderMap, query: Option<&str>) -> bool {
    if let Some(expected) = state.token.as_deref() {
        if !expected.is_empty() {
            let header_ok = headers
                .get("authorization")
                .and_then(|v| v.to_str().ok())
                .and_then(|s| s.strip_prefix("Bearer "))
                .map(|t| constant_time_eq(t.as_bytes(), expected.as_bytes()))
                .unwrap_or(false);
            let query_ok = query
                .map(|q| {
                    q.split('&').any(|kv| {
                        let mut parts = kv.splitn(2, '=');
                        parts.next() == Some("token")
                            && parts
                                .next()
                                .map(|t| constant_time_eq(t.as_bytes(), expected.as_bytes()))
                                .unwrap_or(false)
                    })
                })
                .unwrap_or(false);
            if header_ok || query_ok {
                return true;
            }
        }
    }
    if state.auth_password.is_some() {
        if let Some(session) = cookie_value(headers, "solarhub_session") {
            return active_session(state, &session);
        }
    }
    false
}

async fn auth_status(
    State(state): State<ApiState>,
    headers: HeaderMap,
    RawQuery(query): RawQuery,
) -> Json<Value> {
    let authenticated = !state.auth_required() || is_authenticated(&state, &headers, query.as_deref());
    Json(json!({
        "auth_enabled": state.auth_required(),
        "login_available": state.auth_password.is_some(),
        "authenticated": authenticated,
        "user": if authenticated && state.auth_password.is_some() { Some(state.auth_user.clone()) } else { None },
    }))
}

#[derive(Debug, Deserialize)]
struct LoginRequest {
    username: String,
    password: String,
}

async fn auth_login(State(state): State<ApiState>, Json(req): Json<LoginRequest>) -> Response {
    let Some(expected_password) = state.auth_password.as_deref() else {
        return error_response(
            StatusCode::BAD_REQUEST,
            "login no configurado (define SOLARHUB_AUTH_PASSWORD)",
        );
    };
    let user_ok = constant_time_eq(req.username.as_bytes(), state.auth_user.as_bytes());
    let pass_ok = constant_time_eq(req.password.as_bytes(), expected_password.as_bytes());
    if !(user_ok && pass_ok) {
        return error_response(StatusCode::UNAUTHORIZED, "usuario o contraseña incorrectos");
    }
    let mut bytes = [0u8; 32];
    rand::thread_rng().fill_bytes(&mut bytes);
    let token: String = bytes.iter().map(|b| format!("{b:02x}")).collect();
    let expires = Utc::now() + ChronoDuration::hours(168);
    state
        .sessions
        .lock()
        .expect("mutex sesiones envenenado")
        .insert(token.clone(), expires);

    let cookie = format!(
        "solarhub_session={token}; HttpOnly; SameSite=Lax; Path=/; Max-Age={}",
        7 * 24 * 3600
    );
    let mut headers = HeaderMap::new();
    if let Ok(v) = HeaderValue::from_str(&cookie) {
        headers.insert(SET_COOKIE, v);
    }
    (
        headers,
        Json(json!({ "ok": true, "user": state.auth_user })),
    )
        .into_response()
}

async fn auth_logout(State(state): State<ApiState>, headers: HeaderMap) -> Response {
    if let Some(session) = cookie_value(&headers, "solarhub_session") {
        state
            .sessions
            .lock()
            .expect("mutex sesiones envenenado")
            .remove(&session);
    }
    let mut out_headers = HeaderMap::new();
    out_headers.insert(
        SET_COOKIE,
        HeaderValue::from_static("solarhub_session=; HttpOnly; SameSite=Lax; Path=/; Max-Age=0"),
    );
    (out_headers, Json(json!({ "ok": true }))).into_response()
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
