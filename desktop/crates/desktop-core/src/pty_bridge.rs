//! Coalesced, backpressured PTY bridge over `model_router::process::StreamAttachment`.
//!
//! Incorporates two proven patterns from `pingdotgg/t3code` (MIT):
//! 1. **2 ms output coalescing + sliding credit/ACK window** (`OutputProtocol.ts`):
//!    coalesces bursts up to 2 ms or 64 KiB, bounds in-flight unacked frames to
//!    8 chunks / 64 KiB, and falls back to `request_redraw()` snapshot resync
//!    if a slow UI overflows the 8 MiB client queue.
//! 2. **Escape-sequence-safe history tail slicing** (`packages/contracts/src/terminal.ts`):
//!    slices bounded `stdout.log` scrollback tails cleanly on UTF-8 and
//!    CSI/OSC/DCS boundaries so initial Ghostty WASM hydration never starts
//!    mid-sequence.

use anyhow::Result;
use base64::{Engine as _, engine::general_purpose::STANDARD as BASE64};
use model_router::process::{InteractiveSession, StreamAttachment};
use serde::{Deserialize, Serialize};
use std::{
    collections::VecDeque,
    fs,
    io::{Read, Seek, SeekFrom},
    sync::{
        Arc, Condvar, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

/// Output coalescing window before flushing a partial frame.
pub const COALESCE_WINDOW: Duration = Duration::from_millis(2);
/// Maximum raw bytes per emitted `Data` frame.
pub const MAX_CHUNK_BYTES: usize = 64 * 1024;
/// Sliding ACK window limits matching `t3code`'s `OutputProtocol.ts`.
pub const MAX_PENDING_CHUNKS: usize = 8;
pub const MAX_PENDING_BYTES: usize = 64 * 1024;
/// Overflow cap before dropping live deltas and forcing a full screen resync.
pub const MAX_OVERFLOW_BYTES: usize = 8 * 1024 * 1024;
/// Default bounded scrollback read from attempt `stdout.log` on first attach.
pub const DEFAULT_HISTORY_BYTES: usize = 512 * 1024;

/// Frames emitted from [`TerminalPump`] to Ghostty WASM (via Tauri Channel or WebSocket).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum TerminalFrame {
    /// Full `TERMINAL_RESET` + screen/mode redraw (initial attach, resize, or resync).
    Snapshot {
        seq: u64,
        cols: u16,
        rows: u16,
        data_b64: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        history_b64: Option<String>,
    },
    /// Incremental coalesced live PTY output chunk.
    Data { seq: u64, data_b64: String },
    /// Underlying interactive harness exited.
    Exit { run_id: String },
}

#[derive(Debug, Default)]
struct FlowControl {
    /// Unacked `(seq, byte_len)` frames currently in flight to the frontend.
    in_flight: VecDeque<(u64, usize)>,
    in_flight_bytes: usize,
    /// When `true`, ACK flow control is enforced; callers that do not send ACKs
    /// can set `enforce_ack = false` if desired.
    enforce_ack: bool,
}

impl FlowControl {
    fn new(enforce_ack: bool) -> Self {
        Self {
            in_flight: VecDeque::new(),
            in_flight_bytes: 0,
            enforce_ack,
        }
    }

    fn has_credit(&self) -> bool {
        if !self.enforce_ack {
            return true;
        }
        self.in_flight.len() < MAX_PENDING_CHUNKS && self.in_flight_bytes < MAX_PENDING_BYTES
    }

    fn record_sent(&mut self, seq: u64, bytes: usize) {
        if !self.enforce_ack {
            return;
        }
        self.in_flight.push_back((seq, bytes));
        self.in_flight_bytes = self.in_flight_bytes.saturating_add(bytes);
    }

    fn ack(&mut self, seq: u64) {
        while let Some(&(front_seq, len)) = self.in_flight.front() {
            if front_seq <= seq {
                self.in_flight.pop_front();
                self.in_flight_bytes = self.in_flight_bytes.saturating_sub(len);
            } else {
                break;
            }
        }
    }
}

/// Active streaming bridge for one interactive run's PTY.
pub struct TerminalPump {
    /// Emptied by `stop`, which detaches from the session at once even
    /// while a caller still holds this pump.
    attachment: Mutex<Option<Arc<StreamAttachment>>>,
    stop: Arc<AtomicBool>,
    flow: Arc<(Mutex<FlowControl>, Condvar)>,
    worker: Mutex<Option<JoinHandle<()>>>,
}

impl TerminalPump {
    /// Attaches exclusively to `session`, sizes it to the viewer's grid, and
    /// spawns a 2 ms coalescing pump forwarding [`TerminalFrame`]s to `emit`.
    pub fn start<F>(
        run_id: String,
        session: &InteractiveSession,
        (cols, rows): (u16, u16),
        cancel: Arc<AtomicBool>,
        initial_history: Option<Vec<u8>>,
        enforce_ack: bool,
        mut emit: F,
    ) -> Result<Self>
    where
        F: FnMut(TerminalFrame) -> bool + Send + 'static,
    {
        let attachment = Arc::new(session.attach_stream(cancel)?);
        // Before the pump starts: a session already running (adopted, or
        // attached before) keeps its old size until told, and a resize after
        // the first snapshot would reset the history it just replayed.
        attachment.resize(cols, rows);
        let stop = Arc::new(AtomicBool::new(false));
        let flow = Arc::new((Mutex::new(FlowControl::new(enforce_ack)), Condvar::new()));

        let pump_att = Arc::clone(&attachment);
        let pump_stop = Arc::clone(&stop);
        let pump_flow = Arc::clone(&flow);

        let handle = thread::Builder::new()
            .name(format!("mr-pty-pump-{run_id}"))
            .spawn(move || {
                let mut seq: u64 = 0;
                let mut raw = Vec::with_capacity(8192);
                let mut coalesce = Vec::with_capacity(16 * 1024);
                let mut coalesce_started: Option<Instant> = None;
                let mut history_once = initial_history;
                let mut overflowed = false;
                // Queries the harness sent before a redraw, already taken from
                // the session: kept until a snapshot goes out, so waiting for
                // credit cannot lose them.
                let mut held_queries: Vec<u8> = Vec::new();

                while !pump_stop.load(Ordering::Relaxed) {
                    let wait = match coalesce_started {
                        Some(started) => COALESCE_WINDOW.saturating_sub(started.elapsed()),
                        None => Duration::from_millis(50),
                    };
                    if wait > Duration::ZERO {
                        let _ = pump_att.wait_readable(wait);
                    }
                    if pump_stop.load(Ordering::Relaxed) {
                        break;
                    }

                    let state = pump_att.take_output(&mut raw);
                    if state.was_redraw {
                        // A redraw supersedes any buffered incremental bytes.
                        coalesce.clear();
                        coalesce_started = None;
                        overflowed = false;
                        let split = state.queries_from.min(raw.len());
                        if held_queries.len() + raw.len() - split <= MAX_OVERFLOW_BYTES {
                            held_queries.extend_from_slice(&raw[split..]);
                        }
                        raw.truncate(split);

                        if !wait_for_credit(&pump_flow, &pump_stop, Duration::from_millis(200)) {
                            if pump_stop.load(Ordering::Relaxed) {
                                break;
                            }
                            // Still backed up: re-request redraw next cycle.
                            pump_att.request_redraw();
                            continue;
                        }
                        seq += 1;
                        let (cols, rows) = pump_att.size();
                        let frame = TerminalFrame::Snapshot {
                            seq,
                            cols,
                            rows,
                            data_b64: BASE64.encode(&raw),
                            history_b64: history_once.take().map(|h| BASE64.encode(h)),
                        };
                        record_sent(&pump_flow, seq, raw.len());
                        if !emit(frame) {
                            break;
                        }
                        // Queries follow the snapshot as live data: a replayed
                        // snapshot answers none.
                        if !held_queries.is_empty() {
                            seq += 1;
                            record_sent(&pump_flow, seq, held_queries.len());
                            let data_b64 = BASE64.encode(&held_queries);
                            held_queries.clear();
                            if !emit(TerminalFrame::Data { seq, data_b64 }) {
                                break;
                            }
                        }
                    } else if !raw.is_empty() {
                        if coalesce.len() + raw.len() > MAX_OVERFLOW_BYTES {
                            coalesce.clear();
                            coalesce_started = None;
                            overflowed = true;
                            pump_att.request_redraw();
                        } else {
                            if coalesce.is_empty() {
                                coalesce_started = Some(Instant::now());
                            }
                            coalesce.extend_from_slice(&raw);
                        }
                    }

                    let should_flush = !coalesce.is_empty()
                        && (coalesce.len() >= MAX_CHUNK_BYTES
                            || state.finished
                            || coalesce_started
                                .is_some_and(|started| started.elapsed() >= COALESCE_WINDOW));

                    if should_flush && !overflowed {
                        while !coalesce.is_empty() && !pump_stop.load(Ordering::Relaxed) {
                            if !wait_for_credit(&pump_flow, &pump_stop, Duration::from_millis(50)) {
                                // Keep coalescing while waiting for ACKs; overflow cap
                                // above will cleanly switch to resync if needed.
                                break;
                            }
                            let take = coalesce.len().min(MAX_CHUNK_BYTES);
                            let chunk: Vec<u8> = coalesce.drain(..take).collect();
                            seq += 1;
                            let len = chunk.len();
                            record_sent(&pump_flow, seq, len);
                            if !emit(TerminalFrame::Data {
                                seq,
                                data_b64: BASE64.encode(&chunk),
                            }) {
                                pump_stop.store(true, Ordering::Relaxed);
                                break;
                            }
                        }
                        if coalesce.is_empty() {
                            coalesce_started = None;
                        }
                    }

                    // Exit only once the last output went out; until then the
                    // flush above keeps draining as the frontend acks.
                    if state.finished && coalesce.is_empty() {
                        let _ = emit(TerminalFrame::Exit { run_id });
                        break;
                    }
                }
            })?;

        Ok(Self {
            attachment: Mutex::new(Some(attachment)),
            stop,
            flow,
            worker: Mutex::new(Some(handle)),
        })
    }

    /// Writes raw input bytes to the interactive harness PTY.
    pub fn write_input(&self, bytes: &[u8]) -> usize {
        self.attached().as_ref().map_or(0, |a| a.write_input(bytes))
    }

    /// Resizes the PTY grid.
    pub fn resize(&self, cols: u16, rows: u16) -> bool {
        self.attached()
            .as_ref()
            .is_some_and(|a| a.resize(cols, rows))
    }

    /// Acknowledges frames up through `seq` to advance the sliding credit window.
    pub fn ack(&self, seq: u64) {
        let (lock, cvar) = &*self.flow;
        let mut fc = lock.lock().unwrap_or_else(|e| e.into_inner());
        fc.ack(seq);
        cvar.notify_all();
    }

    /// Stops the pump and detaches cleanly without killing the harness.
    pub fn stop(&self) {
        self.stop.store(true, Ordering::Relaxed);
        let (lock, cvar) = &*self.flow;
        // Under the lock, so a waiter between its stop check and its wait
        // cannot miss this wakeup.
        drop(lock.lock().unwrap_or_else(|e| e.into_inner()));
        cvar.notify_all();
        // Wake attachment poll immediately.
        if let Some(attachment) = self.attachment() {
            attachment.request_redraw();
        }
        if let Some(handle) = self.worker.lock().unwrap_or_else(|e| e.into_inner()).take() {
            let _ = handle.join();
        }
        // The worker's clone went with it, and writes run under this lock:
        // dropping it here releases the session for the next attachment.
        self.attached().take();
    }

    fn attached(&self) -> std::sync::MutexGuard<'_, Option<Arc<StreamAttachment>>> {
        self.attachment.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn attachment(&self) -> Option<Arc<StreamAttachment>> {
        self.attached().clone()
    }

    /// Whether `stop` ran.
    pub fn stopped(&self) -> bool {
        self.attached().is_none()
    }
}

impl Drop for TerminalPump {
    fn drop(&mut self) {
        self.stop();
    }
}

fn wait_for_credit(
    flow: &Arc<(Mutex<FlowControl>, Condvar)>,
    stop: &Arc<AtomicBool>,
    timeout: Duration,
) -> bool {
    let (lock, cvar) = &**flow;
    let deadline = Instant::now() + timeout;
    let mut fc = lock.lock().unwrap_or_else(|e| e.into_inner());
    while !fc.has_credit() && !stop.load(Ordering::Relaxed) {
        let Some(rem) = deadline.checked_duration_since(Instant::now()) else {
            return false;
        };
        let (guard, res) = cvar
            .wait_timeout(fc, rem)
            .unwrap_or_else(|e| e.into_inner());
        fc = guard;
        if res.timed_out() {
            return fc.has_credit();
        }
    }
    !stop.load(Ordering::Relaxed) && fc.has_credit()
}

fn record_sent(flow: &Arc<(Mutex<FlowControl>, Condvar)>, seq: u64, bytes: usize) {
    let (lock, _) = &**flow;
    lock.lock()
        .unwrap_or_else(|e| e.into_inner())
        .record_sent(seq, bytes);
}

/// The tail of a terminal log to replay before live output; see
/// [`slice_terminal_history_tail`]. `file` is the opened log.
pub fn read_history(file: fs::File) -> Option<Vec<u8>> {
    read_history_tail(file, DEFAULT_HISTORY_BYTES)
}

fn read_history_tail(mut file: fs::File, max_bytes: usize) -> Option<Vec<u8>> {
    let len = file.metadata().ok()?.len() as usize;
    if len == 0 {
        return None;
    }
    // Read slightly more than max_bytes so we can advance past any partial
    // leading UTF-8 codepoint or incomplete escape sequence without losing
    // the full budget.
    let read_len = len.min(max_bytes.saturating_add(4096));
    if len > read_len {
        file.seek(SeekFrom::End(-(read_len as i64))).ok()?;
    }
    let mut buf = Vec::with_capacity(read_len);
    // The log may still grow while it is read.
    file.take(read_len as u64).read_to_end(&mut buf).ok()?;
    let sliced = slice_terminal_history_tail(&buf, max_bytes);
    if sliced.is_empty() {
        None
    } else {
        Some(sliced.to_vec())
    }
}

/// Slices up to `max_bytes` from the tail of `raw` without starting inside a
/// multi-byte UTF-8 sequence or a split VT escape/CSI/OSC/DCS sequence.
pub fn slice_terminal_history_tail(raw: &[u8], max_bytes: usize) -> &[u8] {
    if raw.len() <= max_bytes {
        return raw;
    }
    let target = raw.len() - max_bytes;
    // Track VT parser ground positions across the buffer so we pick the first
    // ground byte at or after `target` that is also a valid UTF-8 boundary.
    #[derive(Clone, Copy, PartialEq, Eq)]
    enum State {
        Ground,
        Esc,
        Csi,
        Osc,
        OscEsc,
        StringSeq, // DCS / APC / PM / SOS
        StringEsc,
    }

    let mut state = State::Ground;
    let mut best_start = None;

    for (i, &b) in raw.iter().enumerate() {
        if i >= target && state == State::Ground && is_utf8_char_start(b) {
            best_start = Some(i);
            break;
        }
        state = match state {
            State::Ground => {
                if b == 0x1b {
                    State::Esc
                } else {
                    State::Ground
                }
            }
            State::Esc => match b {
                b'[' => State::Csi,
                b']' => State::Osc,
                b'P' | b'_' | b'^' | b'X' => State::StringSeq,
                0x20..=0x2f => State::Esc, // intermediate bytes
                _ => State::Ground,
            },
            State::Csi => match b {
                0x40..=0x7e => State::Ground, // final byte
                0x1b => State::Esc,
                _ => State::Csi,
            },
            State::Osc => match b {
                0x07 => State::Ground, // BEL terminator
                0x1b => State::OscEsc,
                _ => State::Osc,
            },
            State::OscEsc => {
                if b == b'\\' {
                    State::Ground // ST terminator
                } else if b == 0x1b {
                    State::OscEsc
                } else {
                    State::Osc
                }
            }
            State::StringSeq => match b {
                0x1b => State::StringEsc,
                _ => State::StringSeq,
            },
            State::StringEsc => {
                if b == b'\\' {
                    State::Ground
                } else if b == 0x1b {
                    State::StringEsc
                } else {
                    State::StringSeq
                }
            }
        };
    }

    match best_start {
        Some(idx) => &raw[idx..],
        None => &raw[raw.len()..],
    }
}

fn is_utf8_char_start(b: u8) -> bool {
    // Not a UTF-8 continuation byte (10xxxxxx).
    (b & 0b1100_0000) != 0b1000_0000
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;

    #[test]
    fn tail_slicer_skips_split_utf8_and_escape_sequences() {
        // Multi-byte UTF-8: "🦀" is 4 bytes.
        let text = "abc🦀def".as_bytes();
        // Taking last 5 bytes would land inside 🦀; must skip forward to "def".
        assert_eq!(slice_terminal_history_tail(text, 5), b"def");

        // Split CSI color sequence: "\x1b[38;5;196mRED"
        let ansi = b"prefix\x1b[38;5;196mRED";
        // Taking last 10 bytes lands inside "5;196mRED"; must start cleanly at "RED".
        assert_eq!(slice_terminal_history_tail(ansi, 10), b"RED");

        // Split OSC hyperlink terminated by ST (\x1b\\).
        let osc = b"hi\x1b]8;;https://example.com\x1b\\link";
        assert_eq!(slice_terminal_history_tail(osc, 12), b"link");
    }

    #[test]
    fn pump_coalesces_streams_and_honors_ack_window() {
        let session = InteractiveSession::new(80, 24);
        let cancel = Arc::new(AtomicBool::new(false));
        let (tx, rx) = mpsc::channel();

        let pump = TerminalPump::start(
            "run-1".into(),
            &session,
            (80, 24),
            cancel,
            None,
            true,
            move |frame| tx.send(frame).is_ok(),
        )
        .unwrap();

        // First frame must be initial Snapshot.
        let first = rx.recv_timeout(Duration::from_secs(1)).unwrap();
        let first_seq = match first {
            TerminalFrame::Snapshot {
                seq, cols, rows, ..
            } => {
                assert_eq!((cols, rows), (80, 24));
                seq
            }
            other => panic!("expected Snapshot, got {other:?}"),
        };
        pump.ack(first_seq);

        // Write input and verify accepted.
        assert_eq!(pump.write_input(b"hi\r"), 3);

        // Resize triggers a fresh Snapshot.
        assert!(pump.resize(100, 32));
        let second = rx.recv_timeout(Duration::from_secs(1)).unwrap();
        match second {
            TerminalFrame::Snapshot {
                seq, cols, rows, ..
            } => {
                assert_eq!((cols, rows), (100, 32));
                pump.ack(seq);
            }
            other => panic!("expected Snapshot after resize, got {other:?}"),
        }

        // Finishing session emits Exit cleanly.
        session.finish();
        let exit = rx.recv_timeout(Duration::from_secs(1)).unwrap();
        assert!(matches!(exit, TerminalFrame::Exit { run_id } if run_id == "run-1"));
        pump.stop();
    }
}
