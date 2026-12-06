//! Loopback HTTP + SSE + WebSocket bridge over [`DesktopService`].
//!
//! Enables running the React + Ghostty WASM desktop frontend directly in a
//! browser during development (`pnpm dev`), during automated Playwright/browser
//! QA against `examples/demo.toml` + `examples/mock_harness.py`, and as the
//! future transport seam for remote/web access.
//!
//! Security: binds loopback only; requires a loopback `Host` (no DNS
//! rebinding) and, when present, a loopback `Origin`; sends no CORS headers,
//! so other sites cannot read responses; and requires the per-launch token on
//! every request: bearer header, `?token=` for `EventSource`, and a
//! single-use `/api/ws-ticket` for the terminal WebSocket (as in `t3code`).

use crate::{dto::*, pty_bridge::TerminalFrame, service::DesktopService};
use anyhow::{Context, Result, ensure};
use base64::{Engine as _, engine::general_purpose::STANDARD as BASE64};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    io::{BufRead, BufReader, Read, Write},
    net::{SocketAddr, TcpListener, TcpStream},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicUsize, Ordering},
        mpsc,
    },
    thread,
    time::{Duration, Instant},
};
use tungstenite::{
    Message as WsMessage, accept_hdr,
    handshake::server::{ErrorResponse as WsErrorResponse, Request as WsRequest},
};

const MAX_BODY: usize = 2 * 1024 * 1024;
/// Request line plus headers.
const MAX_HEAD: u64 = 16 * 1024;
const MAX_CONNECTIONS: usize = 64;
const WS_TICKET_TTL: Duration = Duration::from_secs(60);

struct ServerState {
    service: Arc<DesktopService>,
    token: String,
    default_project: String,
    connections: AtomicUsize,
    tickets: Mutex<HashMap<String, Instant>>,
}

impl ServerState {
    fn issue_ticket(&self) -> Result<String> {
        let ticket = format!(
            "{}{}",
            uuid::Uuid::new_v4().simple(),
            uuid::Uuid::new_v4().simple()
        );
        let mut map = self.tickets.lock().unwrap_or_else(|e| e.into_inner());
        let now = Instant::now();
        map.retain(|_, exp| *exp > now);
        map.insert(ticket.clone(), now + WS_TICKET_TTL);
        Ok(ticket)
    }

    fn consume_ticket(&self, ticket: &str) -> bool {
        let mut map = self.tickets.lock().unwrap_or_else(|e| e.into_inner());
        let now = Instant::now();
        map.retain(|_, exp| *exp > now);
        map.remove(ticket).is_some()
    }
}

/// Starts the loopback dev server on `addr` (e.g. `127.0.0.1:4789`).
pub fn serve(
    addr: SocketAddr,
    service: Arc<DesktopService>,
    default_project: String,
    token: String,
    stop: Arc<AtomicBool>,
) -> Result<SocketAddr> {
    ensure!(
        addr.ip().is_loopback(),
        "desktop-dev-server only binds loopback addresses"
    );
    ensure!(
        token.len() >= 16,
        "The access token needs at least 16 characters"
    );
    let listener = TcpListener::bind(addr).with_context(|| format!("Bind {addr}"))?;
    let bound = listener.local_addr()?;
    listener.set_nonblocking(true)?;

    let state = Arc::new(ServerState {
        service,
        token,
        default_project,
        connections: AtomicUsize::new(0),
        tickets: Mutex::new(HashMap::new()),
    });

    thread::Builder::new()
        .name("mr-desktop-dev-http".into())
        .spawn(move || {
            while !stop.load(Ordering::Relaxed) {
                match listener.accept() {
                    Ok((stream, _)) => {
                        let _ = stream.set_nonblocking(false);
                        if state.connections.fetch_add(1, Ordering::SeqCst) >= MAX_CONNECTIONS {
                            state.connections.fetch_sub(1, Ordering::SeqCst);
                            continue;
                        }
                        let st = Arc::clone(&state);
                        let stop_conn = Arc::clone(&stop);
                        let _ = thread::spawn(move || {
                            handle_connection(stream, &st, stop_conn);
                            st.connections.fetch_sub(1, Ordering::SeqCst);
                        });
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                        thread::sleep(Duration::from_millis(15));
                    }
                    Err(_) => break,
                }
            }
        })?;

    Ok(bound)
}

fn handle_connection(mut stream: TcpStream, state: &Arc<ServerState>, stop: Arc<AtomicBool>) {
    let _ = stream.set_read_timeout(Some(Duration::from_secs(15)));
    let Ok(peek_stream) = stream.try_clone() else {
        return;
    };
    let mut reader = BufReader::new(peek_stream);
    let mut head_left = MAX_HEAD;

    // Peek first request line without consuming if this is a WebSocket upgrade.
    let mut request_line = String::new();
    if read_head_line(&mut reader, &mut request_line, &mut head_left).unwrap_or(0) == 0 {
        return;
    }
    let parts: Vec<&str> = request_line.split_whitespace().collect();
    if parts.len() < 2 {
        let _ = write_json(&mut stream, 400, &json!({ "error": "Bad request" }));
        return;
    }
    let method = parts[0];
    let target = parts[1];

    // Check if this is a WebSocket PTY route before parsing the rest so we can
    // inspect headers cleanly.
    if method == "GET" && target.starts_with("/api/pty/") {
        // Re-wrap a stream that replays `request_line` + remaining buffered bytes
        // into `tungstenite`.
        let buffered = reader.buffer().to_vec();
        let mut prefix = request_line.into_bytes();
        prefix.extend_from_slice(&buffered);
        handle_pty_ws(PrefixStream::new(prefix, stream), Arc::clone(state), stop);
        return;
    }

    let mut headers: HashMap<String, String> = HashMap::new();
    let mut line = String::new();
    loop {
        line.clear();
        match read_head_line(&mut reader, &mut line, &mut head_left) {
            Ok(0) | Err(_) => {
                let _ = write_json(
                    &mut stream,
                    431,
                    &json!({ "error": "Bad or oversized headers" }),
                );
                return;
            }
            Ok(_) => {
                let trimmed = line.trim_end_matches(['\r', '\n']);
                if trimmed.is_empty() {
                    break;
                }
                if let Some((k, v)) = trimmed.split_once(':') {
                    headers.insert(k.trim().to_ascii_lowercase(), v.trim().to_owned());
                }
            }
        }
    }

    if !request_allowed(
        headers.get("host").map(String::as_str),
        headers.get("origin").map(String::as_str),
    ) {
        let _ = write_json(
            &mut stream,
            403,
            &json!({ "error": "Forbidden origin or host" }),
        );
        return;
    }
    let auth = headers
        .get("authorization")
        .and_then(|v| v.strip_prefix("Bearer "))
        .unwrap_or("");
    let path = target.split('?').next().unwrap_or(target);
    // Only `EventSource`, which cannot send headers, may put it in the URL.
    let query_token = (method == "GET" && path == "/api/events")
        .then(|| query_param(target, "token"))
        .flatten()
        .unwrap_or_default();
    if auth != state.token && query_token != state.token {
        let _ = write_json(&mut stream, 401, &json!({ "error": "Unauthorized" }));
        return;
    }

    if method == "GET" && path == "/api/health" {
        let _ = write_json(
            &mut stream,
            200,
            &json!({
                "ok": true,
                "default_project": state.default_project,
                "version": env!("CARGO_PKG_VERSION"),
            }),
        );
        return;
    }

    if method == "GET" && path == "/api/events" {
        handle_sse(stream, state, stop);
        return;
    }

    if method == "POST" && path == "/api/ws-ticket" {
        match state.issue_ticket() {
            Ok(ticket) => {
                let _ = write_json(&mut stream, 200, &json!({ "ticket": ticket }));
            }
            Err(e) => {
                let _ = write_json(&mut stream, 500, &json!({ "error": format!("{e:#}") }));
            }
        }
        return;
    }

    if method == "POST" && path.starts_with("/api/cmd/") {
        let cmd = path.trim_start_matches("/api/cmd/");
        let content_len = headers
            .get("content-length")
            .and_then(|v| v.parse::<usize>().ok())
            .unwrap_or(0);
        if content_len > MAX_BODY {
            let _ = write_json(&mut stream, 413, &json!({ "error": "Body too large" }));
            return;
        }
        let mut body = vec![0u8; content_len];
        if content_len > 0 && reader.read_exact(&mut body).is_err() {
            let _ = write_json(&mut stream, 400, &json!({ "error": "Truncated body" }));
            return;
        }
        let payload: Value = if body.is_empty() {
            json!({})
        } else {
            match serde_json::from_slice(&body) {
                Ok(v) => v,
                Err(e) => {
                    let _ = write_json(
                        &mut stream,
                        400,
                        &json!({ "error": format!("Invalid JSON: {e}") }),
                    );
                    return;
                }
            }
        };

        match dispatch_command(&state.service, cmd, payload) {
            Ok(val) => {
                let _ = write_json(&mut stream, 200, &val);
            }
            Err(err) => {
                let _ = write_json(&mut stream, 400, &json!({ "error": format!("{err:#}") }));
            }
        }
        return;
    }

    let _ = write_json(&mut stream, 404, &json!({ "error": "Not found" }));
}

fn handle_sse(mut stream: TcpStream, state: &ServerState, stop: Arc<AtomicBool>) {
    let _ = stream.set_read_timeout(None);
    let _ = stream.set_write_timeout(Some(Duration::from_secs(10)));
    let header = "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nCache-Control: no-cache\r\nConnection: close\r\n\r\n";
    if stream.write_all(header.as_bytes()).is_err() {
        return;
    }
    let rx = state.service.subscribe_events();
    let _ = stream.write_all(b": connected\n\n");
    let _ = stream.flush();
    while !stop.load(Ordering::Relaxed) {
        match rx.recv_timeout(Duration::from_secs(10)) {
            Ok(frame) => {
                let Ok(encoded) = serde_json::to_string(&frame) else {
                    continue;
                };
                if stream
                    .write_all(format!("data: {encoded}\n\n").as_bytes())
                    .is_err()
                    || stream.flush().is_err()
                {
                    break;
                }
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {
                if stream.write_all(b": keepalive\n\n").is_err() || stream.flush().is_err() {
                    break;
                }
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
        }
    }
}

#[derive(Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum WsClientMsg {
    Input {
        data_b64: String,
    },
    Resize {
        cols: u16,
        rows: u16,
    },
    Ack {
        seq: u64,
    },
    Detach {
        #[serde(default)]
        release_host: bool,
    },
    FinishWithHandoff,
}

fn handle_pty_ws(stream: PrefixStream, state: Arc<ServerState>, stop: Arc<AtomicBool>) {
    let mut uri_slot: Option<String> = None;
    // Origin, host, and ticket are checked before the upgrade completes.
    let ws = accept_hdr(stream, |req: &WsRequest, resp| {
        let header = |name: &str| req.headers().get(name).and_then(|v| v.to_str().ok());
        let uri = req.uri().to_string();
        let ticket = query_param(&uri, "ticket").unwrap_or_default();
        if !request_allowed(header("host"), header("origin")) || !state.consume_ticket(&ticket) {
            let mut reject = WsErrorResponse::new(Some("Forbidden".into()));
            *reject.status_mut() = tungstenite::http::StatusCode::FORBIDDEN;
            return Err(reject);
        }
        uri_slot = Some(uri);
        Ok(resp)
    });
    let Ok(mut ws) = ws else {
        return;
    };
    let uri = uri_slot.unwrap_or_default();
    let path_only = uri.split('?').next().unwrap_or("");
    let run_id = path_only.trim_start_matches("/api/pty/").to_owned();
    let project = query_param(&uri, "project").unwrap_or_else(|| state.default_project.clone());
    let cols = query_param(&uri, "cols")
        .and_then(|s| s.parse::<u16>().ok())
        .unwrap_or(100);
    let rows = query_param(&uri, "rows")
        .and_then(|s| s.parse::<u16>().ok())
        .unwrap_or(30);

    let (tx, rx) = mpsc::channel::<TerminalFrame>();
    let attach = match state
        .service
        .pty_attach(&project, &run_id, cols, rows, true, move |frame| {
            tx.send(frame).is_ok()
        }) {
        Ok(attach) => attach,
        Err(err) => {
            let _ = ws.send(WsMessage::Text(
                json!({ "type": "error", "message": format!("{err:#}") })
                    .to_string()
                    .into(),
            ));
            let _ = ws.close(None);
            return;
        }
    };

    // Blocking writes; reads wait briefly so outbound frames keep flowing.
    let _ = ws
        .get_ref()
        .inner
        .set_read_timeout(Some(Duration::from_millis(15)));
    let _ = ws
        .get_ref()
        .inner
        .set_write_timeout(Some(Duration::from_secs(10)));
    let mut release_on_exit = false;

    while !stop.load(Ordering::Relaxed) {
        // Drain outbound PTY frames.
        loop {
            let frame = match rx.try_recv() {
                Ok(frame) => frame,
                Err(mpsc::TryRecvError::Empty) => break,
                // A newer attachment replaced this one; it owns the run now.
                Err(mpsc::TryRecvError::Disconnected) => {
                    let _ = ws.close(None);
                    return;
                }
            };
            let is_exit = matches!(frame, TerminalFrame::Exit { .. });
            if let Ok(text) = serde_json::to_string(&frame)
                && ws.send(WsMessage::Text(text.into())).is_err()
            {
                state.service.pty_detach(&run_id, attach, release_on_exit);
                return;
            }
            if is_exit {
                let _ = ws.close(None);
                state.service.pty_detach(&run_id, attach, false);
                return;
            }
        }

        // Read inbound client messages.
        match ws.read() {
            Ok(WsMessage::Text(text)) => {
                if let Ok(msg) = serde_json::from_str::<WsClientMsg>(&text) {
                    match msg {
                        WsClientMsg::Input { data_b64 } => {
                            if let Ok(bytes) = BASE64.decode(data_b64) {
                                let _ = state.service.pty_write(&run_id, attach, &bytes);
                            }
                        }
                        WsClientMsg::Resize { cols, rows } => {
                            let _ = state.service.pty_resize(&run_id, attach, cols, rows);
                        }
                        WsClientMsg::Ack { seq } => {
                            state.service.pty_ack(&run_id, attach, seq);
                        }
                        WsClientMsg::Detach { release_host } => {
                            release_on_exit = release_host;
                            break;
                        }
                        WsClientMsg::FinishWithHandoff => {
                            state.service.pty_finish_with_handoff(&run_id);
                        }
                    }
                }
            }
            Ok(WsMessage::Close(_)) => break,
            Ok(_) => {}
            Err(tungstenite::Error::Io(ref e))
                if matches!(
                    e.kind(),
                    std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                ) => {}
            Err(_) => break,
        }
    }

    state.service.pty_detach(&run_id, attach, release_on_exit);
}

fn dispatch_command(service: &DesktopService, cmd: &str, payload: Value) -> Result<Value> {
    match cmd {
        "list_recent_projects" => Ok(serde_json::to_value(service.list_recent_projects())?),
        "open_project" => {
            let project = str_field(&payload, "project")?;
            Ok(serde_json::to_value(service.open_project(&project)?)?)
        }
        "repo_info" => {
            let project = str_field(&payload, "project")?;
            Ok(serde_json::to_value(service.repo_info(&project)?)?)
        }
        "trust_review" => {
            let project = str_field(&payload, "project")?;
            Ok(serde_json::to_value(service.trust_review(&project)?)?)
        }
        "trust_approve" => {
            let project = str_field(&payload, "project")?;
            let digest = str_field(&payload, "digest")?;
            Ok(serde_json::to_value(
                service.trust_approve(&project, &digest)?,
            )?)
        }
        "trust_revoke" => {
            let project = str_field(&payload, "project")?;
            Ok(serde_json::to_value(service.trust_revoke(&project)?)?)
        }
        "save_workflow" => {
            let req: SaveWorkflowRequest = serde_json::from_value(payload)?;
            Ok(serde_json::to_value(service.save_workflow(req)?)?)
        }
        "preview_run" => {
            let project = str_field(&payload, "project")?;
            let workflow = str_field(&payload, "workflow")?;
            let task = str_field(&payload, "task")?;
            Ok(serde_json::to_value(
                service.preview_run(&project, &workflow, &task)?,
            )?)
        }
        "list_runs" => {
            let project = str_field(&payload, "project")?;
            Ok(serde_json::to_value(service.list_runs(&project)?)?)
        }
        "get_run" => {
            let project = str_field(&payload, "project")?;
            let run_id = str_field(&payload, "run_id")?;
            Ok(serde_json::to_value(service.get_run(&project, &run_id)?)?)
        }
        "start_run" => {
            let req: StartRunRequest = serde_json::from_value(payload)?;
            Ok(serde_json::to_value(service.start_run(req)?)?)
        }
        "adopt_detached" => {
            let project = str_field(&payload, "project")?;
            let cols = payload.get("cols").and_then(Value::as_u64).unwrap_or(100) as u16;
            let rows = payload.get("rows").and_then(Value::as_u64).unwrap_or(30) as u16;
            Ok(serde_json::to_value(
                service.adopt_detached(&project, cols, rows)?,
            )?)
        }
        "cancel_run" => {
            let run_id = str_field(&payload, "run_id")?;
            Ok(json!({ "cancelled": service.cancel_run(&run_id)? }))
        }
        "confirm_stage" => {
            let project = str_field(&payload, "project")?;
            let run_id = str_field(&payload, "run_id")?;
            Ok(serde_json::to_value(
                service.confirm_stage(&project, &run_id)?,
            )?)
        }
        "retry_stage" => {
            let req: RetryStageRequest = serde_json::from_value(payload)?;
            Ok(serde_json::to_value(service.retry_stage(req)?)?)
        }
        "retry_candidate" => {
            let project = str_field(&payload, "project")?;
            let run_id = str_field(&payload, "run_id")?;
            let stage_id = str_field(&payload, "stage_id")?;
            let candidate_id = str_field(&payload, "candidate_id")?;
            Ok(serde_json::to_value(service.retry_candidate(
                &project,
                &run_id,
                &stage_id,
                &candidate_id,
            )?)?)
        }
        "take_over" => {
            let project = str_field(&payload, "project")?;
            let run_id = str_field(&payload, "run_id")?;
            Ok(serde_json::to_value(service.take_over(&project, &run_id)?)?)
        }
        "allow_repair" => {
            let project = str_field(&payload, "project")?;
            let run_id = str_field(&payload, "run_id")?;
            Ok(serde_json::to_value(
                service.allow_repair(&project, &run_id)?,
            )?)
        }
        "edit_handoff" => {
            let project = str_field(&payload, "project")?;
            let run_id = str_field(&payload, "run_id")?;
            let summary = str_field(&payload, "summary")?;
            Ok(serde_json::to_value(
                service.edit_handoff(&project, &run_id, summary)?,
            )?)
        }
        "fork_run" => {
            let req: ForkRunRequest = serde_json::from_value(payload)?;
            Ok(serde_json::to_value(service.fork_run(req)?)?)
        }
        "get_run_diff" => {
            let project = str_field(&payload, "project")?;
            let run_id = str_field(&payload, "run_id")?;
            let stage_id = payload.get("stage_id").and_then(Value::as_str);
            Ok(serde_json::to_value(
                service.get_run_diff(&project, &run_id, stage_id)?,
            )?)
        }
        "get_run_activity" => {
            let project = str_field(&payload, "project")?;
            let run_id = str_field(&payload, "run_id")?;
            Ok(serde_json::to_value(
                service.run_activity(&project, &run_id)?,
            )?)
        }
        "get_handoffs" => {
            let project = str_field(&payload, "project")?;
            let run_id = str_field(&payload, "run_id")?;
            Ok(serde_json::to_value(
                service.get_handoffs(&project, &run_id)?,
            )?)
        }
        "apply_worktree_plan" => {
            let project = str_field(&payload, "project")?;
            let run_id = str_field(&payload, "run_id")?;
            Ok(serde_json::to_value(
                service.apply_worktree_plan(&project, &run_id)?,
            )?)
        }
        "apply_worktree" => {
            let project = str_field(&payload, "project")?;
            let run_id = str_field(&payload, "run_id")?;
            let check_only = payload
                .get("check_only")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            let digest = str_field(&payload, "approved_digest")?;
            Ok(serde_json::to_value(
                service.apply_worktree(&project, &run_id, check_only, &digest)?,
            )?)
        }
        "ship_plan" => {
            let project = str_field(&payload, "project")?;
            let run_id = str_field(&payload, "run_id")?;
            Ok(serde_json::to_value(service.ship_plan(&project, &run_id)?)?)
        }
        "ship_confirm_stage" => {
            let project = str_field(&payload, "project")?;
            let run_id = str_field(&payload, "run_id")?;
            let digest = str_field(&payload, "approved_digest")?;
            Ok(serde_json::to_value(
                service.ship_confirm_stage(&project, &run_id, &digest)?,
            )?)
        }
        "ship_apply" => {
            let project = str_field(&payload, "project")?;
            let run_id = str_field(&payload, "run_id")?;
            let digest = str_field(&payload, "approved_digest")?;
            let mut logs = Vec::new();
            let outcome = service.ship_apply(&project, &run_id, &digest, |l| logs.push(l))?;
            Ok(json!({ "outcome": outcome, "logs": logs }))
        }
        "doctor" => {
            let project = str_field(&payload, "project")?;
            Ok(serde_json::to_value(service.doctor(&project)?)?)
        }
        "refresh_catalog" => {
            let project = str_field(&payload, "project")?;
            let harness = str_field(&payload, "harness")?;
            Ok(serde_json::to_value(
                service.refresh_catalog(&project, &harness)?,
            )?)
        }
        "get_stats" => {
            let project = str_field(&payload, "project")?;
            let all = payload
                .get("all_projects")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            Ok(serde_json::to_value(service.get_stats(&project, all)?)?)
        }
        "list_schedules" => {
            let project = str_field(&payload, "project")?;
            Ok(serde_json::to_value(service.list_schedules(&project)?)?)
        }
        "approve_schedule" => {
            let project = str_field(&payload, "project")?;
            let schedule_id = str_field(&payload, "schedule_id")?;
            let digest = str_field(&payload, "digest")?;
            Ok(serde_json::to_value(service.approve_schedule(
                &project,
                &schedule_id,
                &digest,
            )?)?)
        }
        "shell_env_status" => Ok(serde_json::to_value(service.shell_env_status())?),
        "refresh_shell_env" => Ok(serde_json::to_value(service.refresh_shell_env()?)?),
        "quit_status" => Ok(serde_json::to_value(service.quit_status())?),
        other => anyhow::bail!("Unknown command: {other}"),
    }
}

fn str_field(payload: &Value, key: &str) -> Result<String> {
    payload
        .get(key)
        .and_then(Value::as_str)
        .map(str::to_owned)
        .with_context(|| format!("Missing required string field '{key}'"))
}

fn query_param(uri: &str, key: &str) -> Option<String> {
    let (_, query) = uri.split_once('?')?;
    for pair in query.split('&') {
        let (k, v) = pair.split_once('=').unwrap_or((pair, ""));
        if k == key {
            return Some(percent_decode(v));
        }
    }
    None
}

fn percent_decode(input: &str) -> String {
    let mut out = Vec::with_capacity(input.len());
    let bytes = input.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && i + 2 < bytes.len()
            && let Ok(hex) =
                u8::from_str_radix(std::str::from_utf8(&bytes[i + 1..i + 3]).unwrap_or(""), 16)
        {
            out.push(hex);
            i += 3;
            continue;
        } else if bytes[i] == b'+' {
            out.push(b' ');
        } else {
            out.push(bytes[i]);
        }
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Reads one head line, refusing a head longer than `left` bytes in total.
fn read_head_line(
    reader: &mut BufReader<TcpStream>,
    line: &mut String,
    left: &mut u64,
) -> std::io::Result<usize> {
    let n = reader.by_ref().take(*left).read_line(line)?;
    *left -= n as u64;
    if n > 0 && !line.ends_with('\n') {
        return Err(std::io::Error::other("request head too large"));
    }
    Ok(n)
}

/// Loopback `Host` (defeats DNS rebinding) and, when the browser sends one,
/// loopback `Origin` (other sites cannot drive the server).
fn request_allowed(host: Option<&str>, origin: Option<&str>) -> bool {
    /// `localhost`, `127.0.0.1`, or `[::1]`, then an optional 1-5 digit
    /// port and nothing else (as `serve::http::loopback_origin`).
    fn loopback_authority(authority: &str) -> bool {
        let authority = authority.to_ascii_lowercase();
        let (host, rest) = match authority.strip_prefix("[::1]") {
            Some(rest) => ("[::1]", rest),
            None => authority.split_at(authority.find(':').unwrap_or(authority.len())),
        };
        let port_ok = rest.is_empty()
            || rest.strip_prefix(':').is_some_and(|digits| {
                (1..=5).contains(&digits.len()) && digits.bytes().all(|b| b.is_ascii_digit())
            });
        matches!(host, "localhost" | "127.0.0.1" | "[::1]") && port_ok
    }
    host.is_some_and(loopback_authority)
        && origin.is_none_or(|o| {
            o.strip_prefix("http://")
                .or_else(|| o.strip_prefix("https://"))
                .is_some_and(loopback_authority)
        })
}

fn write_json(stream: &mut TcpStream, status: u16, value: &Value) -> std::io::Result<()> {
    let body = serde_json::to_vec(value).unwrap_or_else(|_| b"{}".to_vec());
    let reason = match status {
        200 => "OK",
        400 => "Bad Request",
        401 => "Unauthorized",
        403 => "Forbidden",
        404 => "Not Found",
        413 => "Payload Too Large",
        431 => "Request Header Fields Too Large",
        _ => "Internal Server Error",
    };
    let head = format!(
        "HTTP/1.1 {status} {reason}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        body.len()
    );
    stream.write_all(head.as_bytes())?;
    stream.write_all(&body)?;
    stream.flush()
}

/// Replays already-read bytes before delegating reads/writes to the underlying
/// `TcpStream`, so `tungstenite` sees the full HTTP Upgrade handshake.
struct PrefixStream {
    prefix: Vec<u8>,
    pos: usize,
    inner: TcpStream,
}

impl PrefixStream {
    fn new(prefix: Vec<u8>, inner: TcpStream) -> Self {
        Self {
            prefix,
            pos: 0,
            inner,
        }
    }
}

impl Read for PrefixStream {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        if self.pos < self.prefix.len() {
            let n = (self.prefix.len() - self.pos).min(buf.len());
            buf[..n].copy_from_slice(&self.prefix[self.pos..self.pos + n]);
            self.pos += n;
            return Ok(n);
        }
        self.inner.read(buf)
    }
}

impl Write for PrefixStream {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.inner.write(buf)
    }
    fn flush(&mut self) -> std::io::Result<()> {
        self.inner.flush()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const TOKEN: &str = "0123456789abcdef0123456789abcdef";

    fn request(addr: SocketAddr, head: &str) -> String {
        let mut stream = TcpStream::connect(addr).unwrap();
        stream.write_all(head.as_bytes()).unwrap();
        // WebSocket frames after a 101 are binary: read bytes, then decode.
        let mut out = Vec::new();
        let _ = stream.read_to_end(&mut out);
        String::from_utf8_lossy(&out).into_owned()
    }

    fn status(response: &str) -> &str {
        response.split_whitespace().nth(1).unwrap_or("")
    }

    #[test]
    fn requires_token_loopback_host_and_origin() {
        let guard = crate::ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let service = DesktopService::new(None);
        drop(guard);
        let stop = Arc::new(AtomicBool::new(false));
        let addr = serve(
            "127.0.0.1:0".parse().unwrap(),
            service,
            "/tmp".into(),
            TOKEN.into(),
            Arc::clone(&stop),
        )
        .unwrap();
        let get = |extra: &str| {
            request(
                addr,
                &format!("GET /api/health HTTP/1.1\r\n{extra}Connection: close\r\n\r\n"),
            )
        };
        let auth = format!("Authorization: Bearer {TOKEN}\r\n");

        let ok = get(&format!("Host: 127.0.0.1:5173\r\n{auth}"));
        assert_eq!(status(&ok), "200", "{ok}");
        assert!(!ok.contains("Access-Control-Allow-Origin"), "{ok}");
        assert_eq!(status(&get("Host: 127.0.0.1:5173\r\n")), "401");
        assert_eq!(
            status(&get("Host: localhost\r\nAuthorization: Bearer wrong\r\n")),
            "401"
        );
        // A page on another site, or one reached by DNS rebinding, is refused
        // even with the token.
        assert_eq!(
            status(&get(&format!(
                "Host: 127.0.0.1:4789\r\nOrigin: https://evil.example\r\n{auth}"
            ))),
            "403"
        );
        assert_eq!(
            status(&get(&format!("Host: evil.example:4789\r\n{auth}"))),
            "403"
        );
        for host in [
            "127.0.0.1.evil.example",
            "[::1].evil.example",
            "[::1",
            "127.0.0.1:",
            "localhost:99999x",
        ] {
            assert_eq!(
                status(&get(&format!("Host: {host}\r\n{auth}"))),
                "403",
                "{host}"
            );
        }
        assert_eq!(
            status(&get(&format!(
                "Host: 127.0.0.1\r\nOrigin: https://[::1]@evil.example\r\n{auth}"
            ))),
            "403"
        );
        assert_eq!(
            status(&get(&format!(
                "Host: [::1]:4789\r\nOrigin: http://localhost:5173\r\n{auth}"
            ))),
            "200"
        );

        // The terminal socket needs a fresh single-use ticket.
        let upgrade = |ticket: &str| {
            request(
                addr,
                &format!(
                    "GET /api/pty/run-1?ticket={ticket} HTTP/1.1\r\nHost: 127.0.0.1\r\n\
                     Connection: Upgrade\r\nUpgrade: websocket\r\nSec-WebSocket-Version: 13\r\n\
                     Sec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\n\r\n"
                ),
            )
        };
        assert_eq!(status(&upgrade("forged")), "403");
        let issued = request(
            addr,
            &format!(
                "POST /api/ws-ticket HTTP/1.1\r\nHost: 127.0.0.1\r\n{auth}Content-Length: 0\r\nConnection: close\r\n\r\n"
            ),
        );
        let body = issued.split("\r\n\r\n").nth(1).unwrap();
        let ticket = serde_json::from_str::<Value>(body).unwrap()["ticket"]
            .as_str()
            .unwrap()
            .to_owned();
        assert_eq!(status(&upgrade(&ticket)), "101");
        assert_eq!(status(&upgrade(&ticket)), "403");
        stop.store(true, Ordering::Relaxed);
    }
}
