use std::fmt;
use std::io;

use minicon_core::version::Version;

/// A typed Git adapter failure. Messages never carry raw stderr, credential
/// bearing URLs or private path text (PRD 11 diagnostics); callers get the
/// category and, where useful, the exit code.
#[derive(Debug)]
pub enum GitError {
    /// The executable could not be started.
    Spawn(io::Error),
    /// Supervision of the started child failed (pipes or containment).
    Io(io::Error),
    /// The owned child did not expose its output streams for capture.
    Supervision,
    /// The command exceeded its deadline and its tree was terminated.
    Timeout,
    /// The user cancelled the running command; its owned tree was terminated.
    Cancelled,
    /// The remote name is empty, option-like or contains a control character.
    InvalidRemote,
    /// The requested remote is not configured in this repository.
    UnknownRemote,
    /// The remote's effective configuration would widen the reviewed effect.
    RemotePolicy(&'static str),
    /// The remote URL uses an unsupported or insecure transport.
    InvalidRemoteUrl,
    /// A checkout would write nothing, or its target is not acceptable.
    CheckoutTarget(&'static str),
    /// A merge target or merge base cannot be used as reviewed.
    IntegrationTarget(&'static str),
    /// The repository moved after the merge was reviewed.
    StaleMergePreview,
    /// Git already has an unfinished operation that a merge would disturb.
    OperationInProgress,
    /// No merge, rebase or other sequencer operation is in progress.
    NoOperationInProgress,
    /// A conflict path cannot be resolved by the requested side.
    ConflictResolution(&'static str),
    /// The durable job record could not be written, read or cleared.
    Journal(&'static str),
    /// The operation changed after its abort or continue was reviewed.
    StaleOperationPreview,
    /// The clone destination or option is not acceptable.
    CloneTarget(&'static str),
    /// The current branch has no configured upstream.
    NoUpstream,
    /// The repository is on a detached HEAD, so there is no current branch.
    DetachedHead,
    /// A captured stream exceeded its byte bound and was terminated.
    OutputLimit,
    /// Git exited unsuccessfully. `detail` is the first error line Git printed,
    /// empty when it printed none.
    Exit { code: i32, detail: String },
    /// Git ended by a signal or without a reportable status.
    Terminated,
    /// The installed Git is older than the product floor (PRD 02).
    UnsupportedVersion { found: Version, minimum: Version },
    /// The version text did not start with a recognizable `X.Y.Z`.
    UnrecognizedVersion,
    /// Plumbing output did not match the documented format. The offending
    /// record index is reported; its contents are not.
    MalformedOutput { record: usize },
    /// The status report omitted the `# branch.oid` or `# branch.head` header
    /// that `--branch` guarantees.
    MissingBranchHeader,
    /// A path or branch name cannot be represented on this platform.
    UnrepresentableName,
    /// The name is not a valid branch name under Git's rules.
    InvalidName,
    InitializationTarget(&'static str),
    InvalidIdentity,
    IdentityConfigChanged,
    IgnoreEdit(&'static str),
    StaleDiff,
    UnreviewableDiff,
    StaleCommitReview,
    /// The revision is not a hexadecimal object id.
    InvalidRevision,
    /// The diff has no text hunks (for example a binary change or no change).
    NoHunks,
    /// The requested hunk index is outside the diff's hunks.
    HunkOutOfRange,
    /// The selection holds no changed line, so there is nothing to stage.
    NoChangedLines,
    /// The worktree has no `.git` entry that this slice can read directly.
    NotARepository,
    StaleSelection,
    UnsupportedStashStorage,
    StashPublicationIncomplete,
    /// The tag name is not a valid ref under Git's rules.
    InvalidTagName,
    /// A local tag of that name already exists.
    TagExists,
    /// No local tag of that name exists; one only on a remote is not deleted.
    TagNotFound,
    /// An annotated tag needs a committer identity and none is configured.
    TagIdentity,
    /// The deletion reported success but the ref is still there.
    TagStillPresent,
    /// The commit to pick or revert cannot be taken as given: a merge
    /// without a mainline, not a commit, or HEAD itself.
    SequencerTarget(&'static str),
    /// Git stopped in the middle of a cherry-pick or revert; the operation
    /// is unfinished and its conflicts are named by `detect_operation`.
    SequencerStopped(String),
    /// Git returned without a commit and without stopping on anything.
    SequencerStalled(String),
    /// A commit was made and Git still reported an error after it. The
    /// commit is the fact and is named; the error is carried beside it.
    SequencerMovedWithError { commit: String, subject: String, detail: String },
}

impl fmt::Display for GitError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::IgnoreEdit(reason)=>formatter.write_str(reason),
            Self::StaleDiff=>formatter.write_str("Diff changed since it was displayed; no partial patch was applied. Refresh and select again"),
            Self::UnreviewableDiff=>formatter.write_str("Diff is not valid UTF-8; partial operations are unavailable. Whole-file actions preserve raw bytes"),
            Self::UnsupportedStashStorage => formatter.write_str("stash removal requires bounded ordinary files storage with an unpacked direct stash ref and an external recovery profile"),
            Self::StashPublicationIncomplete => formatter.write_str("stash removal publication is incomplete; original ref/reflog are retained in this profile's recovery transaction; refresh and inspect before manual repair; do not replay apply"),
            Self::StaleSelection => formatter.write_str("stash list changed, is ambiguous, or reached the 200-entry bound; refresh and select again"),
            Self::Spawn(_) => formatter.write_str("the configured Git executable could not be started"),
            Self::Io(_) => formatter.write_str("supervising the Git process failed"),
            Self::Supervision => formatter.write_str("the Git process did not expose captured output"),
            Self::Timeout => formatter.write_str("Git did not finish before the deadline; it was terminated"),
            Self::Cancelled => formatter.write_str("the operation was cancelled; the Git process tree was terminated"),
            Self::InvalidRemote => formatter.write_str("the remote name is not valid"),
            Self::UnknownRemote => formatter.write_str("the selected remote is not configured in this repository"),
            Self::RemotePolicy(reason) => formatter.write_str(reason),
            Self::InvalidRemoteUrl => formatter.write_str("the remote URL must be HTTPS, SSH, git+ssh, file or a local path without spaces or control characters"),
            Self::CloneTarget(reason) => formatter.write_str(reason),
            Self::CheckoutTarget(reason) => formatter.write_str(reason),
            Self::IntegrationTarget(reason) => formatter.write_str(reason),
            Self::StaleMergePreview => formatter.write_str("the repository moved after the merge was reviewed; review it again"),
            Self::OperationInProgress => formatter.write_str("Git already has an unfinished operation; finish or abort it before merging"),
            Self::NoOperationInProgress => formatter.write_str("Git reports no unfinished operation to continue or abort"),
            Self::ConflictResolution(reason) => formatter.write_str(reason),
            Self::Journal(reason) => formatter.write_str(reason),
            Self::StaleOperationPreview => formatter.write_str("the unfinished operation changed since it was reviewed; review it again"),
            Self::NoUpstream => formatter.write_str("the current branch has no upstream; set one before pulling or pushing"),
            Self::DetachedHead => formatter.write_str("HEAD is detached; switch to a branch before pulling or pushing"),
            Self::OutputLimit => formatter.write_str("Git produced more output than allowed; it was terminated"),
            Self::Exit { code, detail } if detail.is_empty() => write!(formatter, "Git exited with status {code}"),
            Self::Exit { code, detail } => write!(formatter, "{detail} (Git exited with status {code})"),
            Self::Terminated => formatter.write_str("Git ended without a success status"),
            Self::UnsupportedVersion { found, minimum } => write!(
                formatter,
                "installed Git {found} is older than the required {minimum}"
            ),
            Self::UnrecognizedVersion => formatter.write_str("the Git version report was not recognized"),
            Self::MissingBranchHeader => formatter.write_str("the Git status report had no branch header"),
            Self::MalformedOutput { record } => {
                write!(formatter, "Git status output record {record} did not match the expected format")
            }
            Self::InvalidName => formatter.write_str("the branch name is not valid"),
            Self::InvalidTagName => formatter.write_str("the tag name is not valid"),
            Self::SequencerTarget(reason) => formatter.write_str(reason),
            Self::SequencerStopped(operation) => write!(formatter, "Git stopped in the middle of a {operation}; resolve the conflicts, then continue or abort"),
            Self::SequencerStalled(reason) => formatter.write_str(reason),
            Self::SequencerMovedWithError { commit, subject, detail } => write!(formatter, "a commit was made ({commit}, \"{subject}\") but Git then reported: {detail}; inspect it"),
            Self::TagExists => formatter.write_str("a tag with that name already exists"),
            Self::TagNotFound => formatter.write_str("no local tag with that name"),
            Self::TagIdentity => formatter.write_str("an annotated tag needs a committer identity; set user.name and user.email"),
            Self::TagStillPresent => formatter.write_str("the tag is still present after its deletion was reported; inspect refs/tags"),
            Self::InitializationTarget(reason) => formatter.write_str(reason),
            Self::InvalidIdentity => formatter.write_str("name and email must be nonempty, at most 1024 UTF-8 bytes, with no controls, angle brackets or surrounding whitespace; email cannot contain whitespace"),
            Self::IdentityConfigChanged => formatter.write_str("repository config changed, is not a plain bounded file, or no longer matches this identity preview; reload and review again"),
            Self::StaleCommitReview => formatter.write_str("full-index review is empty, blocked or changed; refresh the staged review before committing"),
            Self::InvalidRevision => formatter.write_str("the commit id is not valid"),
            Self::NoHunks => formatter.write_str("this change has no text hunks to stage"),
            Self::HunkOutOfRange => formatter.write_str("no hunk has that number"),
            Self::NoChangedLines => formatter.write_str("select at least one changed line"),
            Self::UnrepresentableName => {
                formatter.write_str("a path or branch name cannot be represented on this platform")
            }
            Self::NotARepository => formatter.write_str("no readable .git directory was found at this path"),
        }
    }
}

impl std::error::Error for GitError {}
