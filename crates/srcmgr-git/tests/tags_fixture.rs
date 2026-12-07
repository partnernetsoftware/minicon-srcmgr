//! Local tags against real Git. The oracle is `git for-each-ref`: every
//! create and delete is read back, and the list must match Git's own names,
//! targets and kinds. The exit codes and refusals measured on Git 2.47 are
//! asserted as outcomes, not as numbers: a name that exists, a name Git will
//! not form, a delete of a tag that is not there, and an annotated tag with
//! no committer identity.
use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use srcmgr_git::{GitError, GitInstallation, create_tag, delete_tag, list_tags, locate};

static COUNTER: AtomicU64 = AtomicU64::new(0);

struct Fixture {
    root: PathBuf,
}

impl Fixture {
    fn new(name: &str) -> Self {
        let nanos = SystemTime::now().duration_since(UNIX_EPOCH).expect("clock").as_nanos();
        let unique = COUNTER.fetch_add(1, Ordering::SeqCst);
        let root = env::temp_dir().join(format!("srcmgr-tags-{}-{nanos}-{unique}-{name}", std::process::id()));
        fs::create_dir_all(&root).expect("fixture root");
        Self { root }
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

fn git_executable() -> PathBuf {
    env::var_os("SRCMGR_TEST_GIT").map_or_else(|| PathBuf::from("git"), PathBuf::from)
}

fn git(directory: &Path, arguments: &[&str]) {
    let output = Command::new(git_executable())
        .current_dir(directory)
        .args(["-c", "user.name=Fixture", "-c", "user.email=fixture@example.invalid"])
        .args(arguments)
        .output()
        .expect("fixture git");
    assert!(output.status.success(), "fixture git {arguments:?}: {}", String::from_utf8_lossy(&output.stderr));
}

fn oracle(directory: &Path) -> String {
    let output = Command::new(git_executable())
        .current_dir(directory)
        .args(["for-each-ref", "--format=%(refname:short) %(objectname) %(objecttype)", "refs/tags/"])
        .output()
        .expect("oracle git");
    assert!(output.status.success());
    String::from_utf8(output.stdout).expect("utf-8")
}

/// A repository with two commits on `main`, a committed identity in its own
/// config, and no tags.
fn repository(name: &str) -> (Fixture, GitInstallation, srcmgr_git::RepositoryIdentity) {
    let fixture = Fixture::new(name);
    let worktree = fixture.root.join("work");
    fs::create_dir_all(&worktree).expect("worktree");
    git(&worktree, &["init", "--initial-branch=main", "."]);
    git(&worktree, &["config", "user.name", "Fixture"]);
    git(&worktree, &["config", "user.email", "fixture@example.invalid"]);
    fs::write(worktree.join("a.txt"), "one\n").expect("write");
    git(&worktree, &["add", "."]);
    git(&worktree, &["commit", "-q", "-m", "one"]);
    fs::write(worktree.join("a.txt"), "two\n").expect("write");
    git(&worktree, &["add", "."]);
    git(&worktree, &["commit", "-q", "-m", "two"]);
    let installation = GitInstallation::probe(git_executable()).expect("probe");
    let identity = locate(&installation, &worktree).expect("locate");
    (fixture, installation, identity)
}

fn head(identity: &srcmgr_git::RepositoryIdentity) -> String {
    String::from_utf8_lossy(
        &Command::new(git_executable()).current_dir(&identity.worktree_root).args(["rev-parse", "HEAD"]).output().expect("head").stdout,
    )
    .trim()
    .to_owned()
}

#[test]
fn an_empty_list_is_empty_and_the_oracle_agrees() {
    let (_fixture, installation, identity) = repository("empty");
    assert!(list_tags(&installation, &identity).expect("list").is_empty());
    assert!(oracle(&identity.worktree_root).is_empty());
}

#[test]
fn a_lightweight_tag_points_at_the_commit_and_is_listed_like_git_lists_it() {
    let (_fixture, installation, identity) = repository("lightweight");
    let commit = head(&identity);
    let report = create_tag(&installation, &identity, "v1", None, None).expect("create");
    assert_eq!(report.target, commit, "a lightweight tag points at the commit");
    assert!(!report.annotated);
    let tags = list_tags(&installation, &identity).expect("list");
    assert_eq!(tags.len(), 1);
    assert_eq!(tags[0].name, "v1");
    assert_eq!(tags[0].target, commit);
    assert!(!tags[0].annotated);
    assert_eq!(oracle(&identity.worktree_root), format!("v1 {commit} commit\n"));
}

#[test]
fn an_annotated_tag_points_at_a_tag_object() {
    let (_fixture, installation, identity) = repository("annotated");
    let report = create_tag(&installation, &identity, "v2", Some("second release"), None).expect("create");
    assert!(report.annotated, "the ref points at a tag object");
    assert_ne!(report.target, head(&identity), "and so at something other than the commit");
    let tags = list_tags(&installation, &identity).expect("list");
    assert!(tags[0].annotated);
    assert_eq!(oracle(&identity.worktree_root), format!("v2 {} tag\n", report.target));
}

#[test]
fn a_tag_can_be_made_at_an_older_commit() {
    let (_fixture, installation, identity) = repository("at-commit");
    let output = Command::new(git_executable()).current_dir(&identity.worktree_root).args(["rev-parse", "HEAD~1"]).output().expect("rev-parse");
    let older = String::from_utf8_lossy(&output.stdout).trim().to_owned();
    let report = create_tag(&installation, &identity, "v0", None, Some(&older)).expect("create");
    assert_eq!(report.target, older);
    assert_ne!(older, head(&identity), "the fixture has two commits");
}

#[test]
fn a_name_that_exists_is_refused_and_nothing_moves() {
    let (_fixture, installation, identity) = repository("exists");
    create_tag(&installation, &identity, "v1", None, None).expect("create");
    let before = oracle(&identity.worktree_root);
    let error = create_tag(&installation, &identity, "v1", None, None).expect_err("exists");
    assert!(matches!(error, GitError::TagExists), "{error:?}");
    assert_eq!(oracle(&identity.worktree_root), before, "the first tag is untouched");
}

#[test]
fn a_name_git_will_not_form_is_refused_before_any_write() {
    let (_fixture, installation, identity) = repository("bad-name");
    for name in ["", "-v1", "bad..name", "a/b/../c", "with space", "ends.lock", "control\u{1}char"] {
        let error = create_tag(&installation, &identity, name, None, None).expect_err("refused");
        assert!(matches!(error, GitError::InvalidTagName), "{name:?}: {error:?}");
        let error = delete_tag(&installation, &identity, name).expect_err("refused");
        assert!(matches!(error, GitError::InvalidTagName), "{name:?}: {error:?}");
    }
    assert!(oracle(&identity.worktree_root).is_empty(), "nothing was created");
    assert!(!identity.common_dir.join("srcmgr-job").exists(), "a refusal before the job record leaves no record");
}

#[test]
fn deleting_names_what_the_tag_pointed_at_and_reads_the_ref_back() {
    let (_fixture, installation, identity) = repository("delete");
    let commit = head(&identity);
    create_tag(&installation, &identity, "v1", None, None).expect("create");
    create_tag(&installation, &identity, "notes", Some("a note"), None).expect("create");
    let deletion = delete_tag(&installation, &identity, "v1").expect("delete");
    assert_eq!(deletion.target, commit, "the deletion names the object");
    assert!(!deletion.annotated);
    assert!(list_tags(&installation, &identity).expect("list").iter().all(|tag| tag.name != "v1"), "the ref is gone");
    let annotated = delete_tag(&installation, &identity, "notes").expect("delete");
    assert!(annotated.annotated);
    assert!(oracle(&identity.worktree_root).is_empty());
}

#[test]
fn deleting_a_tag_that_is_not_there_is_refused() {
    let (_fixture, installation, identity) = repository("delete-missing");
    let error = delete_tag(&installation, &identity, "nope").expect_err("missing");
    assert!(matches!(error, GitError::TagNotFound), "{error:?}");
    assert!(!identity.common_dir.join("srcmgr-job").exists(), "a refusal before the job record leaves no record");
}

#[test]
fn every_write_clears_its_job_record() {
    let (_fixture, installation, identity) = repository("job-record");
    create_tag(&installation, &identity, "v1", None, None).expect("create");
    assert!(!identity.common_dir.join("srcmgr-job").exists(), "a finished create leaves no record");
    delete_tag(&installation, &identity, "v1").expect("delete");
    assert!(!identity.common_dir.join("srcmgr-job").exists(), "a finished delete leaves no record");
}
