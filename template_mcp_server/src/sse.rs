//! The legacy HTTP+SSE transport (MCP 2024-11-05), for `MCP_TRANSPORT_PROTOCOL=sse`.
//!
//! The Rust SDK only ships Streamable HTTP, so this adapts SSE to its transport interface.
//! Prefer `http`: the MCP specification deprecated this transport, and it needs sticky routing
//! when there is more than one replica.

use std::{
    collections::HashMap,
    convert::Infallible,
    sync::{Arc, Mutex, PoisonError},
    time::Duration,
};

use axum::{
    Json, Router,
    extract::{Query, State},
    http::StatusCode,
    response::{IntoResponse, Response, Sse, sse::Event, sse::KeepAlive},
    routing::{get, post},
};
use futures::{SinkExt, StreamExt, channel::mpsc, stream};
use rmcp::{RoleServer, ServiceExt, service::RxJsonRpcMessage};
use serde::Deserialize;
use tokio_util::sync::CancellationToken;

use crate::{mcp::TemplateMcpServer, oauth::service::random_token};

const MAX_SESSIONS: usize = 1024;
const CHANNEL_CAPACITY: usize = 16;

type Inbox = mpsc::Sender<RxJsonRpcMessage<RoleServer>>;
type Sessions = Arc<Mutex<HashMap<String, Inbox>>>;

#[derive(Clone)]
struct SseState {
    server: TemplateMcpServer,
    sessions: Sessions,
    shutdown: CancellationToken,
}

/// Removes the session when the client's stream is dropped, which also ends its MCP service.
struct SessionGuard {
    id: String,
    sessions: Sessions,
}

impl Drop for SessionGuard {
    fn drop(&mut self) {
        lock(&self.sessions).remove(&self.id);
    }
}

fn lock(sessions: &Sessions) -> std::sync::MutexGuard<'_, HashMap<String, Inbox>> {
    sessions.lock().unwrap_or_else(PoisonError::into_inner)
}

pub fn router(server: TemplateMcpServer, shutdown: CancellationToken) -> Router {
    Router::new()
        .route("/sse", get(connect))
        .route("/sse/message", post(message))
        .with_state(SseState {
            server,
            sessions: Sessions::default(),
            shutdown,
        })
}

async fn connect(State(state): State<SseState>) -> Response {
    let id = random_token();
    let (inbox, incoming) = mpsc::channel(CHANNEL_CAPACITY);
    let (outgoing, outbox) = mpsc::channel(CHANNEL_CAPACITY);
    {
        let mut sessions = lock(&state.sessions);
        if sessions.len() >= MAX_SESSIONS {
            return StatusCode::SERVICE_UNAVAILABLE.into_response();
        }
        sessions.insert(id.clone(), inbox);
    }
    let guard = SessionGuard {
        id: id.clone(),
        sessions: state.sessions,
    };

    tokio::spawn(async move {
        match state.server.serve((outgoing, incoming)).await {
            Ok(service) => drop(service.waiting().await),
            Err(error) => tracing::warn!(%error, "SSE session did not initialize"),
        }
    });

    let endpoint = Event::default()
        .event("endpoint")
        .data(format!("/sse/message?session_id={id}"));
    let messages = outbox.filter_map(move |message| {
        let _alive_with_stream = &guard;
        let event = Event::default().event("message").json_data(message);
        async move { event.ok() }
    });
    let events = stream::once(async { endpoint })
        .chain(messages)
        .map(Ok::<_, Infallible>)
        .take_until(state.shutdown.cancelled_owned());
    Sse::new(events)
        .keep_alive(KeepAlive::new().interval(Duration::from_secs(15)))
        .into_response()
}

#[derive(Deserialize)]
struct MessageQuery {
    session_id: String,
}

async fn message(
    State(state): State<SseState>,
    Query(query): Query<MessageQuery>,
    Json(message): Json<RxJsonRpcMessage<RoleServer>>,
) -> StatusCode {
    let inbox = lock(&state.sessions).get(&query.session_id).cloned();
    let Some(mut inbox) = inbox else {
        return StatusCode::NOT_FOUND;
    };
    match inbox.send(message).await {
        Ok(()) => StatusCode::ACCEPTED,
        Err(_) => StatusCode::GONE,
    }
}
