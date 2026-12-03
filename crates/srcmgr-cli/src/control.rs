//! The `control` surface: observe the product and its repositories, then act
//! through the same gate the window uses ([PRD 13]).
//!
//! Each verb prints one JSON document on stdout with
//! `"schema": "minicon-srcmgr.control/1"`, or an error document and a non-zero
//! exit. The observe verbs open the profile, do their work and exit.
//! `ui-snapshot` is the exception: it asks a running `gui --control` window
//! over the local endpoint and prints what the window answers.
//!
//! Field names are `&'static str` because the schema is fixed and pinned by a
//! fixture per verb; a field that varies carries a varying *value*, never a
//! varying key.

use std::{io::{Read, Write}, time::Duration};

use minicon_core::json::{self, JsonValue};
use minicon_platform::ipc::{IpcEndpoint, NativeStream};
use srcmgr_domain::{Capability, CapabilityState, Generation, HeadState, VcsBackend};
use srcmgr_git::MINIMUM_GIT;

use crate::Options;

/// The schema string every control document carries.
pub const SCHEMA: &str = "minicon-srcmgr.control/1";

/// The observe verbs, parsed by `args`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Observe {
    Version,
    Capabilities,
    ListRepositories,
    RepoSnapshot,
    Jobs,
    UiSnapshot,
}

/// One control verb, run to completion.
pub fn run(options: &Options, observe: Observe) -> Result<(), String> {
    if observe == Observe::UiSnapshot {
        // Printed by the window, framed and forwarded; not built here.
        return ui_snapshot();
    }
    let document = match observe {
        Observe::Version => version(),
        Observe::Capabilities => capabilities(options)?,
        Observe::ListRepositories => list_repositories(options)?,
        Observe::RepoSnapshot => repo_snapshot(options)?,
        Observe::Jobs => jobs(options)?,
        Observe::UiSnapshot => unreachable!("answered above"),
    };
    print(document)
}

/// Wraps a document body in the envelope every verb shares.
fn envelope(body: Vec<(&'static str, JsonValue)>) -> JsonValue {
    let mut fields = vec![("schema", SCHEMA.into())];
    fields.extend(body);
    JsonValue::Object(fields)
}

fn print(document: JsonValue) -> Result<(), String> {
    use std::io::Write;
    let mut stdout = std::io::stdout().lock();
    let mut bytes = json::to_vec_pretty(&document);
    bytes.push(b'\n');
    stdout.write_all(&bytes).map_err(|error| error.to_string())
}

fn version() -> JsonValue {
    envelope(vec![
        ("product", env!("CARGO_PKG_VERSION").into()),
        ("git_floor", format!("{}.{}.{}", MINIMUM_GIT.major, MINIMUM_GIT.minor, MINIMUM_GIT.patch).into()),
    ])
}

/// The capabilities the product knows, each with its state for the selected
/// Git. `git` is the only backend in this milestone, so the list says so
/// rather than implying more.
fn capabilities(options: &Options) -> Result<JsonValue, String> {
    // The same Git the other verbs would use: --git, the saved preference,
    // then PATH. Capability states are about that Git and no other.
    let installation = srcmgr_git::GitInstallation::probe(crate::selected_git(options)?).map_err(|error| error.to_string())?;
    let backend = srcmgr_git::GitBackend::new(installation.clone());
    let state = |capability: srcmgr_domain::Capability| {
        let label = match capability {
            Capability::ReadStatus => "read-status",
            Capability::ReadDiff => "read-diff",
            Capability::Stage => "stage",
            Capability::Commit => "commit",
            Capability::Push => "push",
        };
        let state = match backend.capability(capability) {
            CapabilityState::Available => "available".to_owned(),
            CapabilityState::Unsupported { reason } | CapabilityState::Unavailable { reason } => format!("unavailable: {reason}"),
            CapabilityState::Restricted { reason } => format!("restricted: {reason}"),
        };
        JsonValue::Object(vec![("name", label.into()), ("state", state.into())])
    };
    let version = installation.version();
    let git = JsonValue::Object(vec![
        ("kind", "git".into()),
        ("version", format!("{}.{}.{}", version.major, version.minor, version.patch).into()),
        ("meets_floor", installation.require_supported().is_ok().into()),
    ]);
    Ok(envelope(vec![
        ("backends", JsonValue::Array(vec![git])),
        ("capabilities", JsonValue::Array(vec![
            state(Capability::ReadStatus),
            state(Capability::ReadDiff),
            state(Capability::Stage),
            state(Capability::Commit),
            state(Capability::Push),
        ])),
    ]))
}

/// The profile's recent records. No path is probed: a record is a hint, not a
/// claim that the repository is still there, and listing must not touch disk
/// on the user's behalf.
fn list_repositories(options: &Options) -> Result<JsonValue, String> {
    let store = crate::open_profile_store(options)?;
    let recents = store.recent_repositories().map_err(|error| error.to_string())?;
    let rows = recents
        .iter()
        .map(|entry| {
            let label = entry.native_path().map_or_else(|_| format!("{} location; unavailable on this platform", entry.path.tag()), |path| path.display_label());
            JsonValue::Object(vec![("backend", entry.backend.clone().into()), ("path", label.into())])
        })
        .collect();
    Ok(envelope(vec![("repositories", JsonValue::Array(rows))]))
}

/// The status document plus what the window shows around it: the operation
/// Git is in the middle of, the unmerged paths, and a job record left behind.
/// Needs the repository's trust, exactly like `status`.
fn repo_snapshot(options: &Options) -> Result<JsonValue, String> {
    let worktree = crate::worktree_argument(options)?;
    let session = crate::open_trusted(options, &worktree)?;
    let snapshot = srcmgr_git::read_status(&session.installation, &session.identity, Generation(1))
        .map_err(|error| error.to_string())?;
    let operation = srcmgr_git::detect_operation(&session.installation, &session.identity)
        .map_err(|error| error.to_string())?;
    let pending = srcmgr_git::pending_job(&session.installation, &session.identity)
        .map_err(|error| error.to_string())?;
    let entries = snapshot
        .entries
        .iter()
        .map(|entry| {
            JsonValue::Object(vec![
                ("path", entry.path.display_label().into()),
                ("staged", crate::kind_name(entry.staged).into()),
                ("unstaged", crate::kind_name(entry.unstaged).into()),
            ])
        })
        .collect();
    let head = match &snapshot.head {
        HeadState::Branch { name, revision } => JsonValue::Object(vec![
            ("kind", "branch".into()),
            ("name", name.clone().into()),
            ("revision", json::nullable(revision.as_ref().map(|value| value.token().to_owned()))),
        ]),
        HeadState::Detached { revision } => {
            JsonValue::Object(vec![("kind", "detached".into()), ("revision", revision.token().into())])
        }
    };
    let job = pending.map_or_else(|| JsonValue::Null, |job| {
        JsonValue::Object(vec![
            ("action", job.action.into()),
            ("started", job.started.into()),
            ("needs_reconciliation", true.into()),
        ])
    });
    Ok(envelope(vec![
        ("worktree", crate::display_path(&session.identity.worktree_root).into()),
        ("head", head),
        ("entries", JsonValue::Array(entries)),
        ("operation", json::nullable(operation.operation.map(|operation| operation.name().to_owned()))),
        ("blocks_writes", operation.blocks_writes().into()),
        ("unmerged", JsonValue::Array(operation.unmerged.iter().map(|path| path.clone().into()).collect())),
        ("unreadable", json::nullable(operation.unreadable)),
        ("pending_job", job),
    ]))
}

/// Jobs recorded in the profile, newest first. S1 records none yet, so the
/// list is honest and empty until S3 writes one.
fn jobs(options: &Options) -> Result<JsonValue, String> {
    let _store = crate::open_profile_store(options)?;
    Ok(envelope(vec![("jobs", JsonValue::Array(Vec::new()))]))
}

/// The endpoint the window listens on. Must equal the window's own name; a
/// mismatch is a build defect, not a runtime state.
const ENDPOINT_NAME: &str = "minicon-srcmgr.ui-control";

/// The verb, as the window's endpoint expects it: bare, with no newline.
const SNAPSHOT_VERB: &str = "ui-snapshot";

/// The longest answer accepted. Matches the window's own cap; a longer frame
/// is a peer that is not the window.
const MAX_ANSWER_BYTES: usize = 1024 * 1024;

/// How long to wait for a window to answer once connected. The window builds
/// the tree on its UI thread; an idle window answers in milliseconds.
const ANSWER_TIMEOUT: Duration = Duration::from_secs(5);

/// Asks the running window for the tree of its last frame and prints what it
/// answers. The window owns the schema; this side only frames, forwards and
/// bounds. The refusal names the flag that opens the endpoint, so an agent
/// that forgot `--control` learns what to do rather than seeing an empty tree.
fn ui_snapshot() -> Result<(), String> {
    let endpoint = IpcEndpoint::NamedPipe(format!(r"\\.\pipe\{ENDPOINT_NAME}"));
    let mut stream = NativeStream::connect(&endpoint, Duration::from_millis(500)).map_err(|_| {
        "no window is answering ui-snapshot; start the window with: minicon-srcmgr gui --control".to_owned()
    })?;
    stream.set_io_timeout(ANSWER_TIMEOUT).map_err(|error| error.to_string())?;
    let verb = SNAPSHOT_VERB.as_bytes();
    stream.write_all(&(verb.len() as u32).to_le_bytes()).map_err(|error| error.to_string())?;
    stream.write_all(verb).map_err(|error| error.to_string())?;
    let mut prefix = [0u8; 4];
    stream.read_exact(&mut prefix).map_err(|error| error.to_string())?;
    let length = u32::from_le_bytes(prefix) as usize;
    if length > MAX_ANSWER_BYTES {
        return Err(format!("the window's answer is {length} bytes, over the {MAX_ANSWER_BYTES}-byte cap"));
    }
    let mut document = vec![0u8; length];
    stream.read_exact(&mut document).map_err(|error| error.to_string())?;
    let mut stdout = std::io::stdout().lock();
    stdout.write_all(&document).map_err(|error| error.to_string())
}
