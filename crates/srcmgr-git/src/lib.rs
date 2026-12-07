//! Git adapter for MiniCon SrcMgr (PRD 02 Git adapter, PRD 15 Git backend).
//!
//! Git is the semantic engine: this crate runs the installed `git` as an
//! argument vector inside MiniCon's owned containment, reads machine formats
//! only, and reports what the product can do with it.
//!
//! Callers must reach [`repository::locate`] only after the repository's trust
//! decision (PRD 11), enforced by the application's durable trust boundary.
//! Initialization separately consumes an explicitly reviewed target, without
//! discovering or reinitializing an existing repository.

mod error;
mod hunks;
mod installation;
mod initialization;
mod identity_config;
mod ignore_edit;
pub use ignore_edit::{IgnoreEdit, ignore_effect};
mod commit_review;
mod index_summary;
mod conflicts;
mod journal;
mod tags;
mod sequencer;
mod integrate;
mod checkout;
mod clone;
mod remote_edit;
mod durability;
mod remotes;
mod operation_state;
mod repository;
mod runner;
mod status;
mod stash;
mod stash_removal;
mod commit_files;
mod push;
mod sync;

use srcmgr_domain::{BackendKind, Capability, CapabilityState, VcsBackend};

pub use error::GitError;
pub use installation::{GitInstallation, MINIMUM_GIT, parse_version};
pub use initialization::InitializationTarget;
pub use identity_config::{IdentityConfig, IdentityValue};
pub use commit_review::{IndexBinding, StagedFile, StagedReview, ReviewedCommit, index_binding};
pub use index_summary::{IndexSummary, index_summary};
pub use clone::{ClonePreview, CloneRequest, clone as clone_repository, preview as preview_clone};
pub use checkout::{CheckoutPreview, apply as checkout_worktree, pending_checkout, preview as preview_checkout};
pub use journal::{PendingJob, acknowledge as acknowledge_journal, begin as begin_journal, finish as finish_journal, pending as pending_job};
pub use conflicts::{ConflictClass, ConflictEntry, ConflictSide, ResolutionPreview, ResolutionSide, StagedResolution, apply_resolution, preview_resolution, read_conflicts, side_text, stage_resolution};
pub use integrate::{AbortPreview, AbortReport, ContinueReport, SkipPreview, SkipReport, apply_skip, preview_skip, MergeOutcome, MergePreview, MergeReport, RebasePreview, RebaseReport, apply_abort, apply_merge, apply_rebase, continue_operation, preview_abort, preview_merge, preview_rebase};
pub use remote_edit::{RemoteChange, RemotePreview, apply as apply_remote_change, preview as preview_remote_change, target as remote_change_target};
pub use remotes::{FetchReport, FetchUpdate, RemoteSummary, TrackingState, fetch, list as list_remotes, progress_line, redact_url, tracking};
pub use runner::ProgressSink;
pub use operation_state::{Operation, OperationState, detect as detect_operation};
pub use repository::{reference_target, retain_recovery_ref};
pub use repository::ReviewedDiff;
pub use tags::{TagDeletion, TagReport, TagSummary, create_tag, delete_tag, list_tags};
pub use sequencer::{Move, MoveReport, cherry_pick, resolve_commit, revert};
pub use repository::{
    BranchSummary, CommitSummary, RenameReport, RepositoryIdentity, apply_hunk, apply_lines, checkout_detached, commit,
    commit_detail, create_branch, delete_branch, diff, discard_file, discard_hunk, hunks, ignore_match, local_branches,
    locate, log, read_status, rename_branch, run_raw, stage, stage_all, stash_apply, stash_push, switch_branch, unstage,
    unstage_all,
};
pub use status::parse_status;
pub use stash::{StashEntry, check_stash_selection, stash_list, stash_selected, stash_diff};
pub use commit_files::{CommitFile, CommitFiles, commit_files, commit_file_diff};
pub use push::{PushReport, PushState, push_current};
pub use sync::{PullReport, clear_upstream, pull_ff, set_upstream};

/// Capability routing for an installed Git.
#[derive(Clone, Debug)]
pub struct GitBackend {
    installation: GitInstallation,
}

impl GitBackend {
    #[must_use]
    pub const fn new(installation: GitInstallation) -> Self {
        Self { installation }
    }

    #[must_use]
    pub const fn installation(&self) -> &GitInstallation {
        &self.installation
    }
}

impl VcsBackend for GitBackend {
    fn kind(&self) -> BackendKind {
        BackendKind::Git
    }

    fn capability(&self, _capability: Capability) -> CapabilityState {
        // Every capability the product offers depends on the same thing: a Git
        // at or above the floor. `push` was marked unsupported here after it
        // had shipped (0.0.9); no product code read that state, and the first
        // consumer, `control capabilities`, reported it as fact.
        match self.installation.require_supported() {
            Ok(()) => CapabilityState::Available,
            Err(_) => CapabilityState::Unavailable {
                reason: "installed Git is older than the 2.43 product floor",
            },
        }
    }
}
