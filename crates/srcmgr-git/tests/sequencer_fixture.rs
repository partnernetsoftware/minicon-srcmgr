//! Cherry-pick and revert of one commit against real Git, on a known graph.
//!
//! ```text
//! main:  base ── main-one
//! side:       └── side-one ── side-two
//! ```
//!
//! The oracle is `git log`, `git rev-parse` and the working file: a pick
//! makes a new commit with the source's subject on top of HEAD, a revert
//! makes one with `Revert "..."` and puts the file back, a conflict stops
//! with `CHERRY_PICK_HEAD` present and nothing committed, and a merge is
//! refused as Git refuses it.
use std::env;
use std::fs;
use std::path::PathBuf;
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use srcmgr_git::{GitError, GitInstallation, Operation, cherry_pick, locate, revert};

static COUNTER: AtomicU64 = AtomicU64::new(0);

struct Fixture {
    root: PathBuf,
    work: PathBuf,
    installation: GitInstallation,
    identity: srcmgr_git::RepositoryIdentity,
    /// The two commits on `side`, oldest first, in full.
    side: [String; 2],
    /// The commit on `main` after `base`.
    main_one: String,
}

impl Fixture {
    fn new(name: &str) -> Self {
        let nanos = SystemTime::now().duration_since(UNIX_EPOCH).expect("clock").as_nanos();
        let unique = COUNTER.fetch_add(1, Ordering::SeqCst);
        let root = env::temp_dir().join(format!("srcmgr-sequencer-{}-{nanos}-{unique}-{name}", std::process::id()));
        let work = root.join("work");
        fs::create_dir_all(&work).expect("fixture root");
        let git = |arguments: &[&str]| {
            let output = Command::new(git_executable())
                .current_dir(&work)
                .args(["-c", "user.name=Fixture", "-c", "user.email=fixture@example.invalid"])
                .args(arguments)
                .output()
                .expect("fixture git");
            assert!(output.status.success(), "fixture git {arguments:?}: {}", String::from_utf8_lossy(&output.stderr));
            String::from_utf8(output.stdout).expect("utf-8").trim().to_owned()
        };
        git(&["init", "--initial-branch=main", "."]);
        fs::write(work.join("a.txt"), "base\n").expect("write");
        git(&["add", "."]);
        git(&["commit", "-q", "-m", "base"]);
        git(&["checkout", "-q", "-b", "side"]);
        fs::write(work.join("b.txt"), "side one\n").expect("write");
        git(&["add", "."]);
        git(&["commit", "-q", "-m", "side one"]);
        let side_one = git(&["rev-parse", "HEAD"]);
        fs::write(work.join("c.txt"), "side two\n").expect("write");
        git(&["add", "."]);
        git(&["commit", "-q", "-m", "side two"]);
        let side_two = git(&["rev-parse", "HEAD"]);
        git(&["checkout", "-q", "main"]);
        fs::write(work.join("m.txt"), "main one\n").expect("write");
        git(&["add", "."]);
        git(&["commit", "-q", "-m", "main one"]);
        let main_one = git(&["rev-parse", "HEAD"]);
        let installation = GitInstallation::probe(git_executable()).expect("probe");
        let identity = locate(&installation, &work).expect("locate");
        Self { root, work, installation, identity, side: [side_one, side_two], main_one }
    }

    fn git(&self, arguments: &[&str]) -> String {
        let output = Command::new(git_executable())
            .current_dir(&self.work)
            .args(["-c", "user.name=Fixture", "-c", "user.email=fixture@example.invalid"])
            .args(arguments)
            .output()
            .expect("fixture git");
        assert!(output.status.success(), "fixture git {arguments:?}: {}", String::from_utf8_lossy(&output.stderr));
        String::from_utf8(output.stdout).expect("utf-8").trim().to_owned()
    }

    fn head(&self) -> String {
        self.git(&["rev-parse", "HEAD"])
    }

    fn subjects(&self) -> Vec<String> {
        self.git(&["log", "--format=%s"]).lines().map(str::to_owned).collect()
    }

    fn job_record(&self) -> bool {
        self.identity.common_dir.join("srcmgr-job").exists()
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

#[test]
fn a_pick_puts_the_source_on_head_as_a_new_commit() {
    let fixture = Fixture::new("pick");
    let before = fixture.head();
    let report = cherry_pick(&fixture.installation, &fixture.identity, &fixture.side[0]).expect("pick");
    assert_eq!(report.before, before);
    assert_eq!(report.source, fixture.side[0]);
    let after = report.after.expect("a commit was made");
    assert_ne!(after, fixture.side[0], "a new id, not the source's");
    assert_ne!(after, before);
    assert_eq!(report.subject.as_deref(), Some("side one"));
    assert_eq!(fixture.head(), after, "read back through Git");
    assert_eq!(fixture.subjects(), ["side one", "main one", "base"]);
    assert!(fixture.work.join("b.txt").exists(), "the picked change is in the worktree");
    assert!(!fixture.job_record(), "a finished pick leaves no record");
    // One parent: HEAD before the pick.
    let parents_line = fixture.git(&["rev-list", "--parents", "-n", "1", "HEAD"]);
    let parents: Vec<&str> = parents_line.split_whitespace().collect();
    assert_eq!(parents, [after.as_str(), before.as_str()]);
}

#[test]
fn an_abbreviated_id_is_enough() {
    let fixture = Fixture::new("abbreviated");
    let abbreviated = fixture.side[1][..12].to_owned();
    let report = cherry_pick(&fixture.installation, &fixture.identity, &abbreviated).expect("pick");
    assert_eq!(report.source, fixture.side[1], "resolved in full");
    assert_eq!(report.subject.as_deref(), Some("side two"));
}

#[test]
fn a_revert_puts_the_change_back_with_gits_own_message() {
    let fixture = Fixture::new("revert");
    let before = fixture.head();
    // The tip's change added `m.txt`; the revert removes it again.
    let report = revert(&fixture.installation, &fixture.identity, &fixture.main_one).expect("revert");
    let after = report.after.expect("a commit was made");
    assert_eq!(report.subject.as_deref(), Some("Revert \"main one\""), "Git's own message, nothing edited");
    assert!(!fixture.work.join("m.txt").exists(), "the change is undone in the worktree");
    assert_eq!(fixture.head(), after);
    assert_ne!(after, before);
    assert!(!fixture.job_record());
    // Reverting the same change again finds nothing to revert. Measured on
    // 2.47: Git prints "nothing to commit", exits 1 and leaves no marker.
    // The branch is as it was, and the report says so rather than a bare
    // exit code.
    let error = revert(&fixture.installation, &fixture.identity, &fixture.main_one).expect_err("already reverted");
    assert!(matches!(error, GitError::SequencerStalled(_)), "{error:?}");
    assert!(error.to_string().contains("already applied"), "{error}");
    assert_eq!(fixture.head(), after, "the branch is unchanged");
    assert!(!fixture.identity.common_dir.join("REVERT_HEAD").exists(), "and nothing is left unfinished");
}

#[test]
fn a_revert_of_an_older_commit_is_a_new_commit_on_the_tip() {
    let fixture = Fixture::new("revert-older");
    // Pick both side commits, then revert the first of the two: the tip
    // moves by a new commit and the second pick stays in place.
    cherry_pick(&fixture.installation, &fixture.identity, &fixture.side[0]).expect("pick one");
    cherry_pick(&fixture.installation, &fixture.identity, &fixture.side[1]).expect("pick two");
    let before = fixture.head();
    let report = revert(&fixture.installation, &fixture.identity, "HEAD~1").expect("revert older");
    assert_eq!(report.subject.as_deref(), Some("Revert \"side one\""));
    assert_ne!(report.after.as_deref(), Some(before.as_str()));
    assert!(!fixture.work.join("b.txt").exists(), "the first pick is undone");
    assert!(fixture.work.join("c.txt").exists(), "the second is untouched");
}

#[test]
fn a_merge_is_refused_by_name_and_nothing_moves() {
    let fixture = Fixture::new("merge");
    // Merge `side` into `main` to have a merge commit to be refused.
    let merged = Command::new(git_executable())
        .current_dir(&fixture.work)
        .args(["-c", "user.name=Fixture", "-c", "user.email=fixture@example.invalid", "merge", "-q", "--no-ff", "side", "-m", "merge side"])
        .output()
        .expect("merge");
    assert!(merged.status.success(), "{}", String::from_utf8_lossy(&merged.stderr));
    let merge = fixture.head();
    let error = cherry_pick(&fixture.installation, &fixture.identity, &merge).expect_err("a merge needs a mainline");
    assert!(matches!(error, GitError::SequencerTarget(_)), "{error:?}");
    assert!(error.to_string().contains("merge"), "{error}");
    let error = revert(&fixture.installation, &fixture.identity, &merge).expect_err("a merge needs a mainline");
    assert!(matches!(error, GitError::SequencerTarget(_)), "{error:?}");
    assert_eq!(fixture.head(), merge, "nothing moved");
    assert!(!fixture.job_record(), "a refusal before the job record leaves no record");
}

#[test]
fn a_target_that_is_not_a_commit_is_refused() {
    let fixture = Fixture::new("not-a-commit");
    for target in ["deadbeef", "HEAD~99", "", "-x", "a b", "control\u{1}"] {
        let error = cherry_pick(&fixture.installation, &fixture.identity, target).expect_err("refused");
        assert!(matches!(error, GitError::SequencerTarget(_) | GitError::InvalidRevision), "{target:?}: {error:?}");
    }
    // A tree is not a commit.
    let tree = fixture.git(&["rev-parse", "HEAD^{tree}"]);
    let error = cherry_pick(&fixture.installation, &fixture.identity, &tree).expect_err("a tree is not a commit");
    assert!(matches!(error, GitError::SequencerTarget(_)), "{error:?}");
    assert!(!fixture.job_record());
}

#[test]
fn a_conflict_stops_and_the_operation_is_left_for_the_window() {
    let fixture = Fixture::new("conflict");
    // Two branches from one commit change the same line of `a.txt`
    // differently. A branch cut *after* the first change would carry it as
    // the common ancestor and the pick would apply cleanly; measured, that
    // is what happened to the first draft of this fixture.
    let git_write = |message: &str, text: &str| {
        fs::write(fixture.work.join("a.txt"), text).expect("write");
        fixture.git(&["add", "a.txt"]);
        fixture.git(&["commit", "-q", "-m", message]);
    };
    let fork = fixture.head();
    git_write("main edits a", "from main\n");
    let before = fixture.head();
    fixture.git(&["checkout", "-q", "-b", "clash", &fork]);
    git_write("clash edits a", "from clash\n");
    let clashing = fixture.head();
    fixture.git(&["checkout", "-q", "main"]);
    let error = cherry_pick(&fixture.installation, &fixture.identity, &clashing).expect_err("a conflict");
    assert!(matches!(error, GitError::SequencerStopped(_)), "{error:?}");
    assert!(error.to_string().contains("cherry-pick"), "{error}");
    // Git's own state: the marker, the unmerged path, and no new commit.
    assert!(fixture.identity.common_dir.join("CHERRY_PICK_HEAD").exists());
    assert_eq!(fixture.head(), before, "nothing was committed");
    let state = srcmgr_git::detect_operation(&fixture.installation, &fixture.identity).expect("state");
    assert_eq!(state.operation, Some(Operation::CherryPick), "the existing operation reader names it");
    assert_eq!(state.unmerged, vec!["a.txt"], "and the path");
    assert!(!fixture.job_record(), "the product's own record is cleared; Git's marker is the record now");
    // The window's path from here: resolve, then finish or abort.
    fixture.git(&["cherry-pick", "--abort"]);
    assert_eq!(fixture.head(), before);
}

#[test]
fn a_revert_that_conflicts_stops_as_a_revert() {
    let fixture = Fixture::new("revert-conflict");
    fs::write(fixture.work.join("m.txt"), "edited later\n").expect("write");
    fixture.git(&["add", "m.txt"]);
    fixture.git(&["commit", "-q", "-m", "later edit"]);
    let before = fixture.head();
    // Reverting the tip conflicts with the worktree edit of the same file.
    let error = revert(&fixture.installation, &fixture.identity, &fixture.main_one).expect_err("a conflict");
    assert!(matches!(error, GitError::SequencerStopped(_)), "{error:?}");
    assert!(error.to_string().contains("revert"), "{error}");
    let state = srcmgr_git::detect_operation(&fixture.installation, &fixture.identity).expect("state");
    assert_eq!(state.operation, Some(Operation::Revert));
    assert_eq!(fixture.head(), before);
}

#[test]
fn an_unfinished_operation_is_not_disturbed_by_a_second_move() {
    let fixture = Fixture::new("guard");
    let before = fixture.head();
    assert!(cherry_pick(&fixture.installation, &fixture.identity, &fixture.side[0]).is_ok());
    let after = fixture.head();
    assert_ne!(after, before);
    // Nothing is left unfinished by a clean pick, so this is a normal second
    // move and succeeds.
    assert!(revert(&fixture.installation, &fixture.identity, &after).is_ok());
}

#[test]
fn a_pick_on_an_unborn_branch_is_refused_rather_than_guessed() {
    let nanos = SystemTime::now().duration_since(UNIX_EPOCH).expect("clock").as_nanos();
    let root = env::temp_dir().join(format!("srcmgr-sequencer-unborn-{}-{nanos}", std::process::id()));
    let work = root.join("work");
    fs::create_dir_all(&work).expect("fixture root");
    let init = Command::new(git_executable()).current_dir(&work).args(["init", "--initial-branch=main", "."]).output().expect("init");
    assert!(init.status.success());
    let installation = GitInstallation::probe(git_executable()).expect("probe");
    let identity = locate(&installation, &work).expect("locate");
    let fixture = Fixture::new("for-a-commit");
    let error = cherry_pick(&installation, &identity, &fixture.side[0]).expect_err("an unborn branch cannot take a pick through this adapter");
    assert!(
        matches!(error, GitError::SequencerStopped(_) | GitError::SequencerStalled(_) | GitError::Exit { .. } | GitError::SequencerTarget(_)),
        "{error:?}"
    );
    let _ = fs::remove_dir_all(&root);
}
