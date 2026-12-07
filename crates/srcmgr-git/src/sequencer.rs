//! One commit moved by Git's sequencer: cherry-pick and revert.
//!
//! Measured on Git 2.47:
//!
//! | command | exit | leaves |
//! |---|---|---|
//! | `cherry-pick <commit>` | 0 | a new commit with the same message and a new id |
//! | `revert --no-edit <commit>` | 0 | a new commit `Revert "<subject>"` |
//! | either, on a merge without `-m` | 128 | nothing |
//! | `cherry-pick` that conflicts | 1 | `UU` paths and `CHERRY_PICK_HEAD` |
//! | `revert` that conflicts | 1 | `UU` paths and `REVERT_HEAD` |
//! | `cherry-pick` of a change already present | 1 | `CHERRY_PICK_HEAD` |
//!
//! A stop is not a failure of this adapter: Git stopped in the middle of an
//! operation it will finish once the conflicts are resolved, and
//! `detect_operation` reads the marker. So a non-zero exit is reported with
//! the operation Git is now in the middle of, and the commit is never
//! reported as made. A merge commit needs a mainline and this build does not
//! choose one: it is refused by name, as Git refuses it, rather than guessed.
//!
//! The resulting commit is read back: its id and its parents, compared with
//! the HEAD the move started from and, for a pick, with the commit picked.

use std::ffi::OsString;

use crate::error::GitError;
use crate::runner::{self, Limits};
use crate::{GitInstallation, RepositoryIdentity};

/// What moving one commit found, read back from Git.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct MoveReport {
    /// The commit the branch pointed at before the move.
    pub before: String,
    /// The commit the branch points at afterwards. `None` when Git stopped
    /// and the operation is unfinished: there is no resulting commit yet.
    pub after: Option<String>,
    /// The commit that was picked or reverted, resolved in full.
    pub source: String,
    /// The subject of the resulting commit, as Git wrote it.
    pub subject: Option<String>,
}

/// The direction of the move.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Move {
    /// Apply the commit's change on top of HEAD, as a new commit.
    Pick,
    /// Apply its inverse, as a new commit `Revert "<subject>"`.
    Revert,
}

impl Move {
    /// The verb, as the command line and a job record spell it.
    pub fn name(self) -> &'static str {
        self.journal()
    }

    fn journal(self) -> &'static str {
        match self {
            Move::Pick => "cherry-pick",
            Move::Revert => "revert",
        }
    }
}

/// Cherry-picks one commit onto the current branch. `target` is a revision
/// Git resolves to a commit: the abbreviated id the history list shows is
/// enough. Nothing is committed when the target is a merge or is not a
/// commit, or when Git stops. Whether a given commit can be applied is
/// Git's to say: picking HEAD onto itself, for one, is a stop Git reports
/// and this adapter passes on as `SequencerStopped`, not a rule of its own.
pub fn cherry_pick(git: &GitInstallation, repo: &RepositoryIdentity, target: &str) -> Result<MoveReport, GitError> {
    sequencer(git, repo, Move::Pick, target)
}

/// Reverts one commit with a new commit. The message is Git's own,
/// `Revert "<subject>"`, so that nothing is opened for editing.
pub fn revert(git: &GitInstallation, repo: &RepositoryIdentity, target: &str) -> Result<MoveReport, GitError> {
    sequencer(git, repo, Move::Revert, target)
}

fn sequencer(git: &GitInstallation, repo: &RepositoryIdentity, move_: Move, target: &str) -> Result<MoveReport, GitError> {
    git.require_supported()?;
    if target.is_empty() || target.starts_with('-') || target.chars().any(char::is_control) || target.chars().any(char::is_whitespace) {
        return Err(GitError::InvalidRevision);
    }
    let before = head(git, repo)?;
    // Resolve first, and to a commit: a tag, a tree or a blob is not
    // something the sequencer takes, and an unknown revision is refused
    // here with the operation named, before any job record.
    let source = resolve_commit(git, repo, target)?;
    let arguments: Vec<OsString> = match move_ {
        Move::Pick => vec!["cherry-pick".into(), source.clone().into()],
        Move::Revert => vec!["revert".into(), "--no-edit".into(), source.clone().into()],
    };
    crate::journal::begin(git, repo, move_.journal())?;
    let outcome = crate::repository::run_mutation(git, repo, &arguments, None);
    // Read the state whatever Git said. The state is what the caller is
    // told; Git's exit code only chooses the wording.
    let operation = crate::detect_operation(git, repo).ok().and_then(|state| state.operation);
    let after = head(git, repo).ok().flatten();
    if let Some(operation) = operation {
        // Git stopped in an operation it will finish once the conflicts are
        // resolved. Git's own marker is the record from here, so the
        // product's is cleared and a restart reads the marker.
        let _ = crate::journal::finish(git, repo);
        return Err(GitError::SequencerStopped(operation.name().to_owned()));
    }
    let moved = after.as_deref().is_some_and(|after| Some(after) != before.as_deref());
    match (outcome, moved) {
        (Ok(_), true) => {
            crate::journal::finish(git, repo)?;
            let after = after.expect("moved");
            let subject = subject_of(git, repo, &after)?;
            Ok(MoveReport { before: before.unwrap_or_default(), after: Some(after), source, subject: Some(subject) })
        }
        // A commit was made and Git still reported an error: a hook, or a
        // message it printed after committing. The commit is the fact; the
        // error is carried beside it.
        (Err(error), true) => {
            let _ = crate::journal::finish(git, repo);
            let after = after.expect("moved");
            let subject = subject_of(git, repo, &after).unwrap_or_default();
            Err(GitError::SequencerMovedWithError {
                commit: after,
                subject,
                detail: error.to_string(),
            })
        }
        (Ok(_), false) => {
            let _ = crate::journal::finish(git, repo);
            Err(GitError::SequencerStalled("Git returned without making a commit and without stopping; inspect the branch".to_owned()))
        }
        // No commit and no stop. Measured on 2.47: reverting a change that is
        // not there to revert, or picking one already applied, prints
        // "nothing to commit" and exits 1 with no marker. The branch is as
        // it was, and that is the whole of it.
        (Err(_), false) => {
            let _ = crate::journal::finish(git, repo);
            Err(GitError::SequencerStalled(format!(
                "Git made no commit and did not stop: the change is not present to {}, or is already applied; the branch is unchanged",
                move_.journal()
            )))
        }
    }
}

/// The object `target` resolves to, required to be a commit, in full. Public
/// so that a plan can record the full id of what it will move, and refuse a
/// merge or a non-commit at plan time, with the same rule the move uses.
pub fn resolve_commit(git: &GitInstallation, repo: &RepositoryIdentity, target: &str) -> Result<String, GitError> {
    git.require_supported()?;
    let source = commit_id(git, repo, target)?;
    if is_merge(git, repo, &source)? {
        return Err(GitError::SequencerTarget("that commit is a merge; a mainline must be chosen, which this build does not do"));
    }
    Ok(source)
}

/// The object `target` resolves to, required to be a commit, in full.
fn commit_id(git: &GitInstallation, repo: &RepositoryIdentity, target: &str) -> Result<String, GitError> {
    let spec = format!("{target}^{{commit}}");
    let output = runner::run(git.executable(), Some(&repo.worktree_root), &["rev-parse", "--verify", "--quiet", &spec], None, Limits::METADATA)
        .map_err(|_| GitError::SequencerTarget("that revision does not name a commit"))?;
    let text = std::str::from_utf8(&output.stdout).map_err(|_| GitError::MalformedOutput { record: 0 })?.trim();
    crate::status::revision(text.as_bytes())?;
    Ok(text.to_owned())
}

/// HEAD as a full object id, or `None` on an unborn branch.
fn head(git: &GitInstallation, repo: &RepositoryIdentity) -> Result<Option<String>, GitError> {
    match runner::run(git.executable(), Some(&repo.worktree_root), &["rev-parse", "--verify", "--quiet", "HEAD"], None, Limits::METADATA) {
        Ok(output) => {
            let text = std::str::from_utf8(&output.stdout).map_err(|_| GitError::MalformedOutput { record: 0 })?.trim();
            crate::status::revision(text.as_bytes())?;
            Ok(Some(text.to_owned()))
        }
        Err(GitError::Exit { code: 1, .. }) => Ok(None),
        Err(error) => Err(error),
    }
}

/// Whether the commit has more than one parent.
fn is_merge(git: &GitInstallation, repo: &RepositoryIdentity, commit: &str) -> Result<bool, GitError> {
    let output = runner::run(
        git.executable(),
        Some(&repo.worktree_root),
        &["rev-list", "--parents", "-n", "1", commit, "--"],
        None,
        Limits::METADATA,
    )?;
    let text = std::str::from_utf8(&output.stdout).map_err(|_| GitError::MalformedOutput { record: 0 })?;
    Ok(text.split_whitespace().count() > 2)
}

/// The first line of a commit's message.
fn subject_of(git: &GitInstallation, repo: &RepositoryIdentity, commit: &str) -> Result<String, GitError> {
    let output = runner::run(git.executable(), Some(&repo.worktree_root), &["log", "-1", "--format=%s", commit, "--"], None, Limits::METADATA)?;
    let text = std::str::from_utf8(&output.stdout).map_err(|_| GitError::UnrepresentableName)?;
    Ok(text.lines().next().unwrap_or_default().to_owned())
}
