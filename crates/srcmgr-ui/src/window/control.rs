//! The window's side of `control ui-snapshot`: a listener thread that hands
//! each accepted connection to the UI thread, which answers it.
//!
//! Nothing here reads the `Workspace`. The listener only accepts a connection
//! and wakes the window; the answer is rendered on the UI thread from the
//! frame that is on screen, so a snapshot is never a tree assembled from state
//! shared across threads.
//!
//! The endpoint is the platform's current-user IPC ([PRD 13]): a named pipe
//! with a current-user DACL and `PIPE_REJECT_REMOTE_CLIENTS` on Windows, an
//! owner-only socket elsewhere. One verb, one request per connection, no
//! write.

use std::{
    io::{Read, Write},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

use minicon_platform::contract::ipc_transport::{IpcTransportError, IpcTransportErrorCode};
use minicon_platform::ipc::{IpcEndpoint, NativeListener, NativeStream};
use minicon_platform::window_host::WindowWaker;

use super::snapshot::{ENDPOINT_NAME, MAX_REQUEST_BYTES, frame, read_request, refusal};

/// How long one `accept` waits before the loop looks at the stop flag again.
const ACCEPT_TIMEOUT: Duration = Duration::from_millis(200);

/// How long a caller that arrived behind another one waits for its turn
/// before its connection is closed. The client's own answer timeout is five
/// seconds, so it gives up first and reports a timeout, not a broken pipe.
const WAIT_FOR_TURN: Duration = Duration::from_secs(6);

/// The listener's handle: the queue the UI thread drains, and the stop flag
/// its `Drop` raises. The pipe exists only while this lives.
pub(super) struct Requests {
    waiting: Arc<Mutex<Option<NativeStream>>>,
    stop: Arc<AtomicBool>,
    listener: Option<JoinHandle<()>>,
}

/// Starts listening. `Err` carries the reason the window could not open the
/// endpoint; the window then runs without one and says so.
pub(super) fn listen(waker: WindowWaker) -> Result<Requests, String> {
    let endpoint = IpcEndpoint::NamedPipe(format!(r"\\.\pipe\{ENDPOINT_NAME}"));
    let mut listener = NativeListener::bind(&endpoint).map_err(|error| describe(&endpoint, &error))?;
    let waiting = Arc::new(Mutex::new(None));
    let slot = Arc::clone(&waiting);
    let stop = Arc::new(AtomicBool::new(false));
    let flag = Arc::clone(&stop);
    let listener = thread::Builder::new()
        .name("srcmgr-control".to_owned())
        .spawn(move || {
            while !flag.load(Ordering::Acquire) {
                match listener.accept(ACCEPT_TIMEOUT) {
                    Ok(stream) => {
                        // One in flight at a time. A caller that arrives
                        // while another is being answered keeps its
                        // connection and waits here for its turn, so it is
                        // answered too and never silently dropped.
                        let deadline = Instant::now() + WAIT_FOR_TURN;
                        loop {
                            let mut slot = slot.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
                            if slot.is_none() {
                                *slot = Some(stream);
                                drop(slot);
                                let _ = waker.wake();
                                break;
                            }
                            drop(slot);
                            if flag.load(Ordering::Acquire) || Instant::now() >= deadline {
                                // Stopping, or the window has not come back
                                // for this caller: closing the stream is the
                                // honest answer, and the client sees a
                                // broken pipe rather than a stale tree.
                                drop(stream);
                                break;
                            }
                            thread::sleep(ACCEPT_TIMEOUT);
                        }
                    }
                    Err(error) if error.code == IpcTransportErrorCode::AcceptTimeout => {}
                    Err(_) => {}
                }
            }
        })
        .map_err(|error| error.to_string())?;
    Ok(Requests { waiting, stop, listener: Some(listener) })
}

/// Answers every waiting request from the frame on screen. Called on the UI
/// thread from `Wake`.
pub(super) fn answer<F>(requests: &mut Requests, render: F) -> Result<(), String>
where
    F: FnOnce() -> minicon_core::json::JsonValue,
{
    let Some(mut stream) = requests.waiting.lock().unwrap_or_else(|poisoned| poisoned.into_inner()).take() else {
        return Ok(());
    };
    let answer = match read_frame(&mut stream) {
        Ok(bytes) => match read_request(&bytes) {
            Ok(()) => render(),
            Err(document) => document,
        },
        Err(reason) => refusal(&reason),
    };
    let framed = frame(&answer);
    if framed.len() > super::snapshot::MAX_ANSWER_BYTES {
        let framed = frame(&refusal("answer too large"));
        return write_all(&mut stream, &framed);
    }
    write_all(&mut stream, &framed)
}

/// Reads the length prefix and then exactly that many bytes. A length over the
/// cap is refused without reading the body.
fn read_frame(stream: &mut NativeStream) -> Result<Vec<u8>, String> {
    let mut prefix = [0u8; 4];
    stream.read_exact(&mut prefix).map_err(|error| error.to_string())?;
    let length = u32::from_le_bytes(prefix) as usize;
    if length > MAX_REQUEST_BYTES {
        return Err("request too large".to_owned());
    }
    if length == 0 {
        return Ok(Vec::new());
    }
    body(stream, length)
}

fn body(stream: &mut NativeStream, length: usize) -> Result<Vec<u8>, String> {
    let mut bytes = vec![0u8; length];
    stream.read_exact(&mut bytes).map_err(|error| error.to_string())?;
    Ok(bytes)
}

fn write_all(stream: &mut NativeStream, bytes: &[u8]) -> Result<(), String> {
    stream.write_all(bytes).map_err(|error| error.to_string())?;
    // Windows discards buffered reply bytes when the server handle closes
    // first; the platform's completion call is what keeps them.
    stream.finish_server_response().map_err(|error| error.to_string())
}

fn describe(endpoint: &IpcEndpoint, error: &IpcTransportError) -> String {
    format!("{} on {}", match error.code {
        IpcTransportErrorCode::UnsupportedEndpoint | IpcTransportErrorCode::InvalidEndpoint => "the control endpoint name is not valid",
        IpcTransportErrorCode::EndpointInUse => "a window with --control is already listening",
        IpcTransportErrorCode::UnsafeEndpoint => "the control endpoint is not a local one",
        IpcTransportErrorCode::ConnectTimeout | IpcTransportErrorCode::AcceptTimeout => "the control endpoint timed out",
        IpcTransportErrorCode::Io => "the control endpoint could not be opened",
    }, endpoint)
}

impl Drop for Requests {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        if let Some(listener) = self.listener.take() {
            let _ = listener.join();
        }
    }
}
