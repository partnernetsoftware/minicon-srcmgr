//! Local tags: list, create and delete, each read back from Git.
//!
//! Measured on Git 2.47, which is what the floor promises and what the
//! fixtures assert:
//!
//! | command | exit |
//! |---|---|
//! | `tag` with no tags | 0, no output |
//! | `tag v1` | 0 |
//! | `tag v1` when `v1` exists | 128 |
//! | `tag -a` with no committer identity | 128 |
//! | `tag -d nope` | 1 |
//! | `tag bad..name` | 128 |
//! | `tag -x` | 129 |
//!
//! A tag is a ref that points at a commit or, when annotated, at a tag object
//! that points at one. Listing reports which, because the two are not
//! interchangeable: only an annotated tag carries a message and a tagger.
//! Deletion names the object that was pointed at, so a reader knows what the
//! name used to resolve to.

use std::ffi::OsString;

use crate::error::GitError;
use crate::runner::{self, Limits};
use crate::{GitInstallation, RepositoryIdentity, reference_target};

/// One local tag as Git reports it.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct TagSummary {
    /// The short name, without `refs/tags/`.
    pub name: String,
    /// The object the ref points at: a commit for a lightweight tag, a tag
    /// object for an annotated one.
    pub target: String,
    /// True when the ref points at a tag object rather than a commit.
    pub annotated: bool,
}

/// Lists local tags in Git's own order. No tags is an empty list, not an
/// error.
pub fn list_tags(git: &GitInstallation, repo: &RepositoryIdentity) -> Result<Vec<TagSummary>, GitError> {
    git.require_supported()?;
    let output = runner::run(
        git.executable(),
        Some(&repo.worktree_root),
        &["for-each-ref", "--format=%(refname)%00%(objectname)%00%(objecttype)", "refs/tags/"],
        None,
        Limits::METADATA,
    )?;
    let text = std::str::from_utf8(&output.stdout).map_err(|_| GitError::MalformedOutput { record: 0 })?;
    let mut tags = Vec::new();
    for (index, line) in text.lines().enumerate() {
        let mut fields = line.split('\0');
        let reference = fields.next().ok_or(GitError::MalformedOutput { record: index })?;
        let target = fields.next().ok_or(GitError::MalformedOutput { record: index })?;
        let kind = fields.next().ok_or(GitError::MalformedOutput { record: index })?;
        let name = reference.strip_prefix("refs/tags/").ok_or(GitError::MalformedOutput { record: index })?;
        if name.is_empty() || fields.next().is_some() || !matches!(kind, "commit" | "tag") {
            return Err(GitError::MalformedOutput { record: index });
        }
        crate::status::revision(target.as_bytes())?;
        tags.push(TagSummary { name: name.to_owned(), target: target.to_owned(), annotated: kind == "tag" });
    }
    Ok(tags)
}

/// What creating a tag found, read back from Git.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct TagReport {
    /// The object the new name points at: the commit for a lightweight tag,
    /// the tag object for an annotated one.
    pub target: String,
    pub annotated: bool,
}

/// Creates one local tag at `target`, or at HEAD when `target` is `None`.
/// An annotated tag needs a committer identity, as it does in Git, and that
/// is checked here so the refusal names the cause.
pub fn create_tag(
    git: &GitInstallation,
    repo: &RepositoryIdentity,
    name: &str,
    message: Option<&str>,
    target: Option<&str>,
) -> Result<TagReport, GitError> {
    let name = checked_tag_name(git, repo, name)?;
    if let Some(message) = message {
        if message.trim().is_empty() {
            return Err(GitError::InvalidTagName);
        }
        let identity = crate::identity_config::IdentityConfig::read(git, repo)?;
        if identity.committer.is_none() {
            return Err(GitError::TagIdentity);
        }
    }
    // Git refuses a name that exists; asking first gives the refusal before
    // the job record, with the existing value in it.
    if reference_target(git, repo, &format!("refs/tags/{name}")).is_ok() {
        return Err(GitError::TagExists);
    }
    let mut arguments: Vec<OsString> = vec!["tag".into()];
    if let Some(message) = message {
        arguments.extend(["-a".into(), name.as_str().into(), "-m".into(), message.into()]);
    } else {
        arguments.push(name.as_str().into());
    }
    if let Some(target) = target {
        arguments.push(target.into());
    }
    crate::journal::begin(git, repo, "tag-create")?;
    let outcome = crate::repository::run_mutation(git, repo, &arguments, None);
    match outcome {
        Ok(_) => {
            crate::journal::finish(git, repo)?;
            let reference = format!("refs/tags/{name}");
            let created = reference_target(git, repo, &reference)?;
            let annotated = peel_to_tag(git, repo, &reference)?;
            Ok(TagReport { target: created, annotated })
        }
        Err(error) => {
            let _ = crate::journal::finish(git, repo);
            Err(error)
        }
    }
}

/// What deleting a tag found, read back before the deletion.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct TagDeletion {
    /// The object the name pointed at, so a reader knows what it resolved to.
    pub target: String,
    pub annotated: bool,
}

/// Deletes one local tag. A tag that exists only on a remote is not this
/// tag and is not touched: deletion is refused when the local ref is absent.
pub fn delete_tag(git: &GitInstallation, repo: &RepositoryIdentity, name: &str) -> Result<TagDeletion, GitError> {
    let name = checked_tag_name(git, repo, name)?;
    let reference = format!("refs/tags/{name}");
    let target = reference_target(git, repo, &reference).map_err(|_| GitError::TagNotFound)?;
    let annotated = peel_to_tag(git, repo, &reference)?;
    crate::journal::begin(git, repo, "tag-delete")?;
    let outcome = crate::repository::run_mutation(git, repo, &["tag".into(), "-d".into(), name.as_str().into()], None);
    match outcome {
        Ok(_) => {
            crate::journal::finish(git, repo)?;
            // Read back: the ref is gone.
            if reference_target(git, repo, &reference).is_ok() {
                return Err(GitError::TagStillPresent);
            }
            Ok(TagDeletion { target, annotated })
        }
        Err(error) => {
            let _ = crate::journal::finish(git, repo);
            Err(error)
        }
    }
}

/// Whether the ref points at a tag object. `for-each-ref` answers for one
/// ref with the same format the list uses.
fn peel_to_tag(git: &GitInstallation, repo: &RepositoryIdentity, reference: &str) -> Result<bool, GitError> {
    let output = runner::run(
        git.executable(),
        Some(&repo.worktree_root),
        &["for-each-ref", "--format=%(objecttype)", reference],
        None,
        Limits::METADATA,
    )?;
    Ok(output.stdout.as_slice() == b"tag\n")
}

/// The name is validated as the full ref Git will create, not with
/// `--branch`: a branch name admits forms a tag does not.
fn checked_tag_name(git: &GitInstallation, repo: &RepositoryIdentity, name: &str) -> Result<String, GitError> {
    if name.is_empty() || name.starts_with('-') || name.chars().any(char::is_control) {
        return Err(GitError::InvalidTagName);
    }
    let reference = format!("refs/tags/{name}");
    runner::run(git.executable(), Some(&repo.worktree_root), &["check-ref-format", &reference], None, Limits::METADATA)
        .map_err(|_| GitError::InvalidTagName)?;
    Ok(name.to_owned())
}
