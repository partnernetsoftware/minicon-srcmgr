//! The write half of `control`: `plan-action`, `execute-plan`, `wait-job`
//! ([PRD 13]).
//!
//! The window reviews an action in memory and runs it in the same process.
//! Here the review and the run are two processes, so the review is made
//! durable and bound to what it saw. Everything the window's confirmation
//! checks, this checks, in the same order, with the same functions:
//!
//! | the window (`confirmation`, `window_backend`) | here |
//! |---|---|
//! | `open_trusted` before anything touches the repository | the same, in both verbs |
//! | `state()`: a hash of HEAD, the entries and the index | the plan's `generation` |
//! | a 128-bit one-use ticket, sixty seconds | the plan id and its `created` |
//! | `authorize`: re-read, compare, refuse on any difference | `execute_plan`, before the job record |
//! | `is_risky`, and a confirmation the user types | the `destructive` class, `control.destructive` and `--confirm-destructive` |
//! | the job record in `.git/srcmgr-job`, via `run_mutation` | the same, because the same apply runs |
//!
//! What is added here is the profile-side journal. A job is written `running`
//! in the transaction that consumes the plan, so a spent plan always has a
//! record. Its final state is then **observed**, not inferred: after the apply,
//! the repository's state hash is taken again and compared with the plan's.
//! Equal means Git changed nothing, whatever it printed, and the job is
//! `refused`. Different after an error means something moved that this
//! process did not see the end of, and the job is `unknown`, which no caller
//! may read as success.

use std::ffi::OsString;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use minicon_core::json::JsonValue;
use sha2::{Digest, Sha256};
use srcmgr_domain::Generation;
use srcmgr_git::GitError;

use crate::args::PlanAction;
use crate::control::envelope;
use crate::plan::{self, Action, Plan, Risk};
use crate::{Options, Session, open_profile_store, open_trusted, repository_key, worktree_argument};

/// The profile setting that lets a destructive plan run at all. Absent or
/// anything but `allow` refuses; `allow` is a deliberate `config set`.
const DESTRUCTIVE_SETTING: &str = crate::CONTROL_DESTRUCTIVE_KEY;

/// Job states as a record spells them. A record is one of the first four for
/// its whole life; `timeout` is what `wait-job` answers, never a stored state.
const RUNNING: &str = "running";
const OBSERVED: &str = "observed";
const REFUSED: &str = "refused";
const UNKNOWN: &str = "unknown";
const EXPIRED: &str = "expired";

pub(super) fn plan_action(options: &Options, action: PlanAction) -> Result<JsonValue, String> {
    let worktree = worktree_argument(options)?;
    // Trust, the executable and the operation check come before anything is
    // planned, exactly as before the window would draw a review.
    let session = open_trusted(options, &worktree)?;
    refuse_unfinished_operation(&session, "planning a write")?;
    let checked = checked_action(options, &worktree, &session, action)?;
    let binding = plan::Binding {
        worktree: srcmgr_domain::NativePath::new(worktree.as_os_str().to_owned()).display_label(),
        fingerprint: trust_fingerprint(&worktree)?,
        state: hex(&crate::confirmation::state(&session, false)?),
        instance: instance(options)?,
        subject: checked.subject,
    };
    let record = Plan { id: crate::confirmation::ticket()?, created: plan::now(), binding, action: checked.action };
    let mut store = open_profile_store(options)?;
    store.put_plan(&record.id, &plan::encode(&record)).map_err(|error| error.to_string())?;
    // A commit's message is the repository's draft, as it is for the window:
    // PRD 13 requires the exact submitted text to be durable before Git is
    // launched, and a refused commit keeps it.
    if let Some(message) = checked.draft {
        store.put_draft(crate::BACKEND_GIT, &repository_key(&worktree)?, &message).map_err(|error| error.to_string())?;
    }
    if let Some(message) = checked.tag_message {
        store.put_draft(TAG_DRAFTS, &tag_draft_key(&record.id), &message).map_err(|error| error.to_string())?;
    }
    Ok(envelope(record.fields()))
}

/// What planning an action found: the action as it will be recorded, the
/// digest the plan is bound to beyond the repository state, and the message
/// that must become the draft.
struct Checked {
    action: Action,
    /// A digest of what the plan acts on that the repository state hash does
    /// not cover: a commit's or an annotated tag's message, or the object a
    /// tag to be deleted points at. Empty when there is nothing of the kind.
    subject: String,
    /// The text to store as the repository's draft. A commit only.
    draft: Option<String>,
    /// The message of an annotated tag, kept under the tag draft namespace
    /// until the plan is executed. It has no other durable home.
    tag_message: Option<String>,
}

/// The plan names paths the status knows, a branch or tag name Git would
/// accept, a tag that does or does not exist as the verb needs, and a commit
/// only an index that could be committed. Nothing is written to the
/// repository here: these are the reads the window does before it enables
/// the button.
fn checked_action(
    options: &Options,
    worktree: &std::path::Path,
    session: &Session,
    action: PlanAction,
) -> Result<Checked, String> {
    let plain = |action: Action| Ok(Checked { action, subject: String::new(), draft: None, tag_message: None });
    let paths_of = |paths: &[String], verb: &str| -> Result<Vec<String>, String> {
        let status = srcmgr_git::read_status(&session.installation, &session.identity, Generation(1))
            .map_err(|error| error.to_string())?;
        paths.iter().map(|path| {
            status.entries.iter().find(|entry| entry.path.display_label() == *path)
                .map(|entry| entry.path.display_label())
                .ok_or_else(|| format!("not a changed path: {path}"))
        }).collect::<Result<Vec<_>, _>>().map_err(|error| format!("{verb}: {error}"))
    };
    let tag_reference = |name: &str| -> Result<String, String> {
        if name.is_empty() || name.starts_with('-') || name.chars().any(char::is_control) {
            return Err(format!("'{name}' is not a tag name"));
        }
        let reference = format!("refs/tags/{name}");
        srcmgr_git::run_raw(&session.installation, &session.identity, &["check-ref-format", &reference])
            .map_err(|_| format!("'{name}' is not a tag name Git accepts"))?;
        Ok(reference)
    };
    match action {
        PlanAction::Stage { paths } => plain(Action::Stage { paths: paths_of(&paths, "stage")? }),
        PlanAction::Unstage { paths } => plain(Action::Unstage { paths: paths_of(&paths, "unstage")? }),
        PlanAction::CreateBranch { name } => {
            checked_branch_name(session, &name)?;
            plain(Action::CreateBranch { name })
        }
        PlanAction::SwitchBranch { name } => {
            checked_branch_name(session, &name)?;
            plain(Action::SwitchBranch { name })
        }
        PlanAction::Commit { text } => {
            if text.trim().is_empty() {
                return Err("the commit message is empty".to_owned());
            }
            // The same three refusals the window's review has: a pending
            // intent from an interrupted attempt, an unresolved conflict or
            // an empty index.
            let key = repository_key(worktree)?;
            if open_profile_store(options)?.git_commit_intent(&key).map_err(|error| error.to_string())?.is_some() {
                return Err("a previous commit attempt needs reconciliation; refresh the repository before planning another".to_owned());
            }
            let review = srcmgr_git::StagedReview::read(&session.installation, &session.identity).map_err(|error| error.to_string())?;
            if let Some(reason) = &review.blocked {
                return Err(reason.clone());
            }
            Ok(Checked {
                action: Action::Commit { files: review.files.iter().map(|file| file.path.display_label()).collect() },
                subject: hex(&Sha256::digest(text.as_bytes())),
                draft: Some(text),
                tag_message: None,
            })
        }
        PlanAction::CreateTag { name, message } => {
            // Everything `create_tag` would refuse, asked now and read-only:
            // the name, an existing tag of it, and the identity an annotated
            // tag needs.
            let reference = tag_reference(&name)?;
            if srcmgr_git::reference_target(&session.installation, &session.identity, &reference).is_ok() {
                return Err(format!("a tag named {name} already exists"));
            }
            match message {
                None => plain(Action::CreateTag { name, annotated: false }),
                Some(message) => {
                    if message.trim().is_empty() {
                        return Err("the tag message is empty".to_owned());
                    }
                    let identity = srcmgr_git::IdentityConfig::read(&session.installation, &session.identity).map_err(|error| error.to_string())?;
                    if identity.committer.is_none() {
                        return Err("an annotated tag needs a committer identity; set user.name and user.email".to_owned());
                    }
                    Ok(Checked {
                        action: Action::CreateTag { name, annotated: true },
                        subject: hex(&Sha256::digest(message.as_bytes())),
                        draft: None,
                        tag_message: Some(message),
                    })                }
            }
        }
        PlanAction::DeleteTag { name } => {
            let reference = tag_reference(&name)?;
            // The object the name points at now is what the plan is bound
            // to: a tag moved under the plan is a different deletion.
            let target = srcmgr_git::reference_target(&session.installation, &session.identity, &reference)
                .map_err(|_| format!("no local tag named {name}"))?;
            Ok(Checked { action: Action::DeleteTag { name }, subject: target, draft: None, tag_message: None })
        }
        // Everything the Git layer would refuse, asked now and read-only: the
        // target resolves to a commit and is not a merge. The plan records the
        // full id, so what is executed is exactly what was planned and not
        // whatever an abbreviation resolves to later.
        PlanAction::CherryPick { target } => {
            let source = srcmgr_git::resolve_commit(&session.installation, &session.identity, &target).map_err(|error| error.to_string())?;
            Ok(Checked { action: Action::CherryPick { source }, subject: String::new(), draft: None, tag_message: None })
        }
        PlanAction::Revert { target } => {
            let source = srcmgr_git::resolve_commit(&session.installation, &session.identity, &target).map_err(|error| error.to_string())?;
            Ok(Checked { action: Action::Revert { source }, subject: String::new(), draft: None, tag_message: None })
        }
    }
}

/// The same check `create_branch` and `switch_branch` run, asked now so a bad
/// name is refused at plan time, not at execution.
fn checked_branch_name(session: &Session, name: &str) -> Result<(), String> {
    if name.is_empty() || name.starts_with('-') || name.chars().any(char::is_control) {
        return Err(format!("'{name}' is not a branch name"));
    }
    srcmgr_git::run_raw(&session.installation, &session.identity, &["check-ref-format", "--branch", name])
        .map(|_| ())
        .map_err(|_| format!("'{name}' is not a branch name Git accepts"))
}

pub(super) fn execute_plan(options: &Options, id: &OsString, confirm_destructive: bool) -> Result<JsonValue, String> {
    let id = id.to_str().filter(|id| plan::is_id(id))
        .ok_or("a plan id is 32 hex digits, as plan-action printed")?.to_owned();
    let mut store = open_profile_store(options)?;
    let Some(body) = store.plan(&id).map_err(|error| error.to_string())? else {
        return Err(format!("no plan {id}: it was never made, it was already used, or it belongs to another profile"));
    };
    let record = plan::decode(&id, &body).ok_or_else(|| format!("plan {id} is malformed; make a new plan"))?;
    if !record.is_live(plan::now()) {
        // An expired plan is spent too: it is removed, and the record says
        // why. Whatever it kept beside the plan goes with it.
        store.consume_plan_as_job(&id, &job_body(record.created, &record.action.label(), EXPIRED, "expired before execution")).map_err(|error| error.to_string())?;
        let _ = store.delete_draft(TAG_DRAFTS, &tag_draft_key(&id));
        return Err(format!("plan {id} expired; make a new plan"));
    }
    if record.binding.instance != instance(options)? {
        return Err(format!("plan {id} was made under another profile; make a new plan under this one"));
    }
    if record.risk() == Risk::Destructive {
        let allowed = store.get_setting(DESTRUCTIVE_SETTING).map_err(|error| error.to_string())?.as_deref() == Some("allow");
        if !allowed {
            return Err(format!("plan {id} is destructive and {DESTRUCTIVE_SETTING} is not 'allow'; set it with: minicon-srcmgr config set {DESTRUCTIVE_SETTING} allow"));
        }
        if !confirm_destructive {
            return Err(format!("plan {id} is destructive; pass --confirm-destructive"));
        }
    } else if confirm_destructive {
        return Err(format!("plan {id} is not destructive; --confirm-destructive belongs to a destructive plan"));
    }
    drop(store);

    // The stale checks. Each re-reads the repository the way `authorize` does,
    // and any difference refuses the plan before a job record exists.
    let worktree = PathBuf::from(record.binding.worktree.clone());
    let session = open_trusted(options, &worktree)?;
    if trust_fingerprint(&worktree)? != record.binding.fingerprint {
        return Err(format!("plan {id} is stale: the repository's trust changed; make a new plan"));
    }
    if hex(&crate::confirmation::state(&session, false)?) != record.binding.state {
        return Err(format!("plan {id} is stale: the repository changed since the plan was made; make a new plan"));
    }
    refuse_unfinished_operation(&session, "executing a plan")?;

    // From here the plan is spent. Consuming it and recording the job is one
    // transaction, so a crash leaves either both or neither.
    let mut store = open_profile_store(options)?;
    let launched = store
        .consume_plan_as_job(&id, &job_body(plan::now(), &record.action.label(), RUNNING, ""))
        .map_err(|error| error.to_string())?;
    store.trim_jobs(srcmgr_state::JOB_RING).map_err(|error| error.to_string())?;
    drop(store);
    if !launched {
        return Err(format!("plan {id} was already used; a plan is used once"));
    }

    let outcome = match &record.action {
        Action::Commit { .. } => commit(options, &worktree, &session, &record),
        Action::CreateTag { .. } | Action::DeleteTag { .. } => tag(options, &session, &record),
        Action::CherryPick { .. } | Action::Revert { .. } => sequenced(&session, &record),
        _ => observe(&session, &record),
    };
    let mut store = open_profile_store(options)?;
    store.put_job(&id, &job_body(plan::now(), &record.action.label(), outcome.state, &outcome.text))
        .map_err(|error| error.to_string())?;
    Ok(job_document(&id, outcome.state, &record.action.label(), &outcome.text))
}

/// A commit through a plan, which is the window's commit with the plan in
/// place of the in-memory review: the message is the draft, the intent is
/// journalled before Git runs, and the outcome is what the Git layer read
/// back, not what this function infers.
fn commit(options: &Options, worktree: &std::path::Path, session: &Session, record: &Plan) -> Outcome {
    let key = match repository_key(worktree) {
        Ok(key) => key,
        Err(error) => return Outcome { state: UNKNOWN, text: format!("{error}; nothing was committed") },
    };
    let mut store = match open_profile_store(options) {
        Ok(store) => store,
        Err(error) => return Outcome { state: UNKNOWN, text: format!("{error}; nothing was committed") },
    };
    let message = match store.get_draft(crate::BACKEND_GIT, &key) {
        Ok(Some(message)) => message,
        Ok(None) => return Outcome { state: REFUSED, text: "the commit message is no longer in the draft; make a new plan".to_owned() },
        Err(error) => return Outcome { state: UNKNOWN, text: format!("{error}; nothing was committed") },
    };
    // The plan was made for one message. A draft edited since is a different
    // commit, and is refused as stale rather than committed by surprise.
    if hex(&Sha256::digest(message.as_bytes())) != record.binding.subject {
        return Outcome { state: REFUSED, text: "the commit message changed since the plan was made; make a new plan".to_owned() };
    }
    let review = match srcmgr_git::StagedReview::read(&session.installation, &session.identity) {
        Ok(review) => review,
        Err(error) => return Outcome { state: REFUSED, text: error.to_string() },
    };
    if let Some(reason) = &review.blocked {
        return Outcome { state: REFUSED, text: format!("{reason}; the draft is kept") };
    }
    if let Err(error) = store.begin_git_commit(&key, &message, review.binding.head.as_deref()) {
        return Outcome { state: UNKNOWN, text: format!("{error}; nothing was committed") };
    }
    let result = review.commit(&session.installation, &session.identity, &message);
    drop(store);
    match result {
        Ok(srcmgr_git::ReviewedCommit::Observed { oid, warning }) => {
            let cleanup = finish_commit(options, &key, warning.is_none());
            let mut notes: Vec<String> = warning.into_iter().collect();
            if let Err(error) = cleanup {
                notes.push(format!("draft/attempt cleanup unavailable: {error}; the draft may remain"));
            }
            Outcome { state: OBSERVED, text: format!("commit {}", crate::short(&oid)) }
                .with_notes(notes)
        }
        Ok(srcmgr_git::ReviewedCommit::Unknown(reason)) => {
            // The intent stays: a restart must find it and reconcile, never
            // assume (PRD 13).
            Outcome { state: UNKNOWN, text: format!("{reason}; the attempt is recorded and the draft is kept") }
        }
        Err(error) => {
            let cleanup = finish_commit(options, &key, false);
            let mut text = format!("{error}; the draft is kept. Hooks may have changed the index or worktree; review again before retrying");
            if let Err(cleanup_error) = cleanup {
                text.push_str(&format!("; attempt reconciliation remains pending: {cleanup_error}"));
            }
            Outcome { state: REFUSED, text }
        }
    }
}

/// Closes the journalled intent after a known outcome, and clears the draft
/// only when the commit was observed without a warning, as the window does.
fn finish_commit(options: &Options, key: &str, clear_draft: bool) -> Result<(), String> {
    let mut store = open_profile_store(options)?;
    store.finish_git_commit(key).map_err(|error| error.to_string())?;
    if clear_draft {
        store.delete_draft(crate::BACKEND_GIT, key).map_err(|error| error.to_string())?;
    }
    Ok(())
}

pub(super) fn wait_job(options: &Options, id: &OsString, timeout: u64) -> Result<JsonValue, String> {
    let id = id.to_str().filter(|id| plan::is_id(id))
        .ok_or("a job id is 32 hex digits, as execute-plan printed")?.to_owned();
    let started = Instant::now();
    loop {
        let body = open_profile_store(options)?.job(&id).map_err(|error| error.to_string())?;
        match body {
            None => return Err(format!("no job {id}")),
            Some(body) => {
                let job = Job::decode(&body).ok_or_else(|| format!("job {id} is malformed"))?;
                if job.state != RUNNING {
                    return Ok(job_document(&id, job.state, &job.label, &job.outcome));
                }
            }
        }
        if started.elapsed() >= Duration::from_secs(timeout) {
            return Ok(job_document(&id, "timeout", "", ""));
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// The profile's job records for the `jobs` verb, newest first.
pub(super) fn jobs(options: &Options) -> Result<JsonValue, String> {
    let store = open_profile_store(options)?;
    let rows = store.jobs().map_err(|error| error.to_string())?.into_iter()
        .filter_map(|(id, body)| Job::decode(&body).map(|job| (id, job)))
        .map(|(id, job)| JsonValue::Object(vec![
            ("job", id.into()),
            ("state", job.state.to_owned().into()),
            ("label", job.label.into()),
            ("outcome", job.outcome.into()),
        ]))
        .collect();
    Ok(envelope(vec![("jobs", JsonValue::Array(rows))]))
}

struct Outcome {
    state: &'static str,
    text: String,
}

impl Outcome {
    /// Appends notes that do not change the state: a warning about the commit
    /// that was observed, or a cleanup that could not run.
    fn with_notes(mut self, notes: Vec<String>) -> Self {
        if !notes.is_empty() {
            self.text = format!("{}; {}", self.text, notes.join("; "));
        }
        self
    }
}

/// Runs the apply the window runs, then reads the repository to decide what
/// happened. The state hash is the arbiter, not the exit: Git may print an
/// error after moving a ref, and may exit zero having changed nothing.
fn observe(session: &Session, record: &Plan) -> Outcome {
    let before = record.binding.state.clone();
    let applied = apply(session, &record.action);
    let after = crate::confirmation::state(session, false).map(|hash| hex(&hash));
    match (applied, after) {
        (Ok(text), Ok(hash)) if hash != before => Outcome { state: OBSERVED, text },
        (Ok(text), Ok(_)) => Outcome {
            state: UNKNOWN,
            text: format!("Git reported success but the repository is unchanged: {text}"),
        },
        (Ok(text), Err(reason)) => Outcome {
            state: UNKNOWN,
            text: format!("{text}; the result cannot be read back ({reason}); inspect the repository"),
        },
        (Err(error), Ok(hash)) if hash == before => Outcome { state: REFUSED, text: error },
        (Err(error), maybe_hash) => Outcome {
            state: UNKNOWN,
            text: format!("{error}; {}", match maybe_hash {
                Ok(_) => "the repository changed while the command failed; inspect it before retrying".to_owned(),
                Err(_) => "the repository cannot be read back; inspect it before retrying".to_owned(),
            }),
        },
    }
}

/// The apply functions the window calls, with nothing in front of them that
/// the window does not also do. The text is what was read back from Git.
fn apply(session: &Session, action: &Action) -> Result<String, String> {
    match action {
        Action::Stage { paths } => {
            let paths: Vec<OsString> = paths.iter().map(OsString::from).collect();
            srcmgr_git::stage(&session.installation, &session.identity, &paths).map_err(classified)?;
            Ok(format!("{} path(s) staged", paths.len()))
        }
        Action::Unstage { paths } => {
            let paths: Vec<OsString> = paths.iter().map(OsString::from).collect();
            srcmgr_git::unstage(&session.installation, &session.identity, &paths).map_err(classified)?;
            Ok(format!("{} path(s) unstaged", paths.len()))
        }
        Action::CreateBranch { name } => {
            srcmgr_git::create_branch(&session.installation, &session.identity, name.as_ref()).map_err(classified)?;
            let oid = srcmgr_git::reference_target(&session.installation, &session.identity, &format!("refs/heads/{name}")).map_err(classified)?;
            Ok(format!("branch {name} at {}", crate::short(&oid)))
        }
        Action::SwitchBranch { name } => {
            srcmgr_git::switch_branch(&session.installation, &session.identity, name.as_ref()).map_err(classified)?;
            let status = srcmgr_git::read_status(&session.installation, &session.identity, Generation(1)).map_err(classified)?;
            Ok(match &status.head {
                srcmgr_domain::HeadState::Branch { name, revision } => format!("HEAD {} at {}", name, revision.as_ref().map_or("unborn", |value| crate::short(value.token()))),
                srcmgr_domain::HeadState::Detached { revision } => format!("HEAD detached at {}", crate::short(revision.token())),
            })
        }
        // A commit is journalled and read back by `commit`, never by the
        // state hash: its outcome has a type of its own in the Git layer.
        // A tag is read back by `tag`, and a sequencer move by `sequenced`:
        // their outcomes are typed where they happen.
        Action::Commit { .. } | Action::CreateTag { .. } | Action::DeleteTag { .. } | Action::CherryPick { .. } | Action::Revert { .. } => {
            Err("this plan is executed by its own function".to_owned())
        }
    }
}

/// A cherry-pick or revert through a plan. The Git layer has already read
/// the result back and typed it; this maps each type to a job state.
///
/// A stop on a conflict is `unknown`, not `refused`: Git refused nothing, it
/// stopped in an operation that is now in progress, and no caller may read
/// the job as either done or safely retryable. The outcome names the
/// operation so the caller knows the window's conflict centre is the way on.
fn sequenced(session: &Session, record: &Plan) -> Outcome {
    let git = &session.installation;
    let repo = &session.identity;
    let result = match &record.action {
        Action::CherryPick { source } => srcmgr_git::cherry_pick(git, repo, source),
        Action::Revert { source } => srcmgr_git::revert(git, repo, source),
        _ => return Outcome { state: UNKNOWN, text: "not a sequencer plan; nothing was written".to_owned() },
    };
    let verb = record.action.verb();
    match result {
        Ok(report) => match report.after {
            Some(after) => Outcome {
                state: OBSERVED,
                text: format!("{verb} {} as {}: {}", crate::short(&report.source), crate::short(&after), report.subject.as_deref().unwrap_or("")),
            },
            None => Outcome { state: UNKNOWN, text: format!("{verb} of {}: Git left no resulting commit; inspect the branch", crate::short(&report.source)) },
        },
        Err(GitError::SequencerStopped(operation)) => Outcome {
            state: UNKNOWN,
            text: format!("{verb}: Git stopped in the middle of a {operation}; resolve it in the window, then continue or abort. Nothing was committed"),
        },
        Err(GitError::SequencerMovedWithError { commit, subject, detail }) => Outcome {
            state: OBSERVED,
            text: format!("{verb} made {} (\"{subject}\") and Git then reported: {detail}; inspect it", crate::short(&commit)),
        },
        Err(GitError::SequencerStalled(reason)) => Outcome { state: REFUSED, text: format!("{verb}: {reason}") },
        Err(error) => Outcome { state: REFUSED, text: format!("{verb}: {error}") },
    }
}

/// A tag through a plan. The repository state hash does not cover tags, so
/// the plan is bound to what it acts on: the object a deleted tag pointed at,
/// or the message an annotated one carries. The Git layer reads the result
/// back; this reads the binding first. The plan is already spent when this
/// runs, so the draft it kept goes whichever way the tag goes.
fn tag(options: &Options, session: &Session, record: &Plan) -> Outcome {
    let outcome = tag_bound(options, session, record);
    let _ = open_profile_store(options).and_then(|mut store| store.delete_draft(TAG_DRAFTS, &tag_draft_key(&record.id)).map_err(|error| error.to_string()));
    outcome
}

fn tag_bound(options: &Options, session: &Session, record: &Plan) -> Outcome {
    let git = &session.installation;
    let repo = &session.identity;
    let refused = |text: String| Outcome { state: REFUSED, text };
    match &record.action {
        Action::CreateTag { name, annotated } => {
            let message = if *annotated {
                // The message is kept as a draft under the tag namespace: a
                // plan record holds no text, and the digest binds the two.
                let found = open_profile_store(options)
                    .and_then(|store| store.get_draft(TAG_DRAFTS, &tag_draft_key(&record.id)).map_err(|error| error.to_string()));
                match found {
                    Ok(Some(message)) if hex(&Sha256::digest(message.as_bytes())) == record.binding.subject => message,
                    Ok(Some(_)) => return refused("the tag message changed since the plan was made; make a new plan".to_owned()),
                    Ok(None) => return refused("the tag message is no longer available; make a new plan".to_owned()),
                    Err(error) => return Outcome { state: UNKNOWN, text: format!("{error}; nothing was written") },
                }
            } else {
                String::new()
            };
            let result = if *annotated {
                srcmgr_git::create_tag(git, repo, name, Some(&message), None)
            } else {
                srcmgr_git::create_tag(git, repo, name, None, None)
            };
            match result {
                Ok(report) => Outcome {
                    state: OBSERVED,
                    text: format!("tag {name} at {}{}", crate::short(&report.target), if report.annotated { " (annotated)" } else { "" }),
                },
                Err(error) => refused(error.to_string()),
            }
        }
        Action::DeleteTag { name } => {
            let reference = format!("refs/tags/{name}");
            match srcmgr_git::reference_target(git, repo, &reference) {
                Ok(target) if target != record.binding.subject => {
                    return refused(format!("tag {name} moved since the plan was made; make a new plan"));
                }
                Ok(_) => {}
                Err(_) => return refused(format!("no local tag named {name}; nothing was deleted")),
            }
            match srcmgr_git::delete_tag(git, repo, name) {
                Ok(deletion) => Outcome {
                    state: OBSERVED,
                    text: format!("deleted tag {name} (was {}{})", crate::short(&deletion.target), if deletion.annotated { ", annotated" } else { "" }),
                },
                Err(error) => refused(error.to_string()),
            }
        }
        _ => Outcome { state: UNKNOWN, text: "not a tag plan; nothing was written".to_owned() },
    }
}

/// The drafts-table namespace an annotated tag's message is kept under until
/// its plan is executed. Separate from the commit draft, which the window and
/// `commit` read for the same repository.
const TAG_DRAFTS: &str = "git-tag";

fn tag_draft_key(plan: &str) -> String {
    format!("plan-{plan}")
}

/// `GitError`'s own message: a category and, for an exit, Git's first error
/// line. Never raw stderr, a credential-bearing URL or a private path (PRD
/// 11), which is why it may go into a job record.
fn classified(error: GitError) -> String {
    error.to_string()
}

fn refuse_unfinished_operation(session: &Session, doing: &str) -> Result<(), String> {
    let operation = srcmgr_git::detect_operation(&session.installation, &session.identity).map_err(|error| error.to_string())?;
    if operation.blocks_writes() {
        return Err(format!("the repository is in the middle of {}; finish or abort it before {}", operation.operation.map_or("an operation".to_owned(), |operation| operation.name().to_owned()), doing));
    }
    Ok(())
}

/// A job record: `started \t state \t label \t outcome`, one line, no tab or
/// control character in a field.
struct Job {
    state: &'static str,
    label: String,
    outcome: String,
}

impl Job {
    fn decode(body: &str) -> Option<Self> {
        let mut fields = body.splitn(4, '\t');
        fields.next()?.parse::<u64>().ok()?;
        let state = match fields.next()? {
            RUNNING => RUNNING,
            OBSERVED => OBSERVED,
            REFUSED => REFUSED,
            UNKNOWN => UNKNOWN,
            EXPIRED => EXPIRED,
            _ => return None,
        };
        Some(Self { state, label: fields.next()?.to_owned(), outcome: fields.next()?.to_owned() })
    }
}

fn job_body(started: u64, label: &str, state: &str, outcome: &str) -> String {
    format!("{started}\t{state}\t{}\t{}", one_line(label), one_line(outcome))
}

fn job_document(id: &str, state: &str, label: &str, outcome: &str) -> JsonValue {
    envelope(vec![
        ("job", id.to_owned().into()),
        ("state", state.to_owned().into()),
        ("label", label.to_owned().into()),
        ("outcome", outcome.to_owned().into()),
    ])
}

fn one_line(text: &str) -> String {
    text.chars().take(2048).map(|character| if character.is_control() { ' ' } else { character }).collect()
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// The instance a plan is bound to: a digest of the canonical profile root's
/// native encoding, never the path. A plan made under one profile is refused
/// under another, which is what "a plan from another instance" means when
/// each verb is its own process (PRD 13).
fn instance(options: &Options) -> Result<String, String> {
    let root = std::fs::canonicalize(crate::profile_root(options)?).map_err(|error| error.to_string())?;
    let path = srcmgr_domain::NativePath::new(root.as_os_str().to_owned());
    let digest = match path.encoded() {
        srcmgr_domain::EncodedPath::WindowsUtf16(units) => Sha256::digest(units.iter().flat_map(|unit| unit.to_le_bytes()).collect::<Vec<u8>>()),
        srcmgr_domain::EncodedPath::UnixBytes(bytes) => Sha256::digest(bytes),
    };
    Ok(hex(&digest))
}

fn trust_fingerprint(worktree: &std::path::Path) -> Result<String, String> {
    let canonical = crate::canonical_worktree(worktree)?;
    let git_dir = crate::git_dir_of(&canonical)?;
    srcmgr_state::fingerprint(&git_dir, &canonical).map_err(|error| error.to_string())
}
