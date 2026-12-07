//! `cherry-pick` and `revert` through the CLI, in Git's spelling, against real
//! Git. The oracle is `git log` and `git rev-parse`. Measured on 2.47 and
//! asserted as outcomes: a pick makes a new commit with the source's subject,
//! a revert makes `Revert "..."` and puts the file back, a merge is refused
//! as Git refuses it, a conflict stops with the operation left in progress.
use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

static COUNTER: AtomicU64 = AtomicU64::new(0);

struct Scratch {
    root: PathBuf,
}

impl Scratch {
    fn new(name: &str) -> Self {
        let nanos = SystemTime::now().duration_since(UNIX_EPOCH).expect("clock").as_nanos();
        let unique = COUNTER.fetch_add(1, Ordering::SeqCst);
        let root = env::temp_dir().join(format!("srcmgr-sequencer-cli-{}-{nanos}-{unique}-{name}", std::process::id()));
        fs::create_dir_all(&root).expect("create scratch");
        Self { root }
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

fn git_executable() -> PathBuf {
    env::var_os("SRCMGR_TEST_GIT").map_or_else(|| PathBuf::from("git"), PathBuf::from)
}

fn git(directory: &Path, arguments: &[&str]) -> Output {
    Command::new(git_executable())
        .current_dir(directory)
        .args(["-c", "user.name=Fixture", "-c", "user.email=fixture@example.invalid"])
        .args(arguments)
        .output()
        .expect("run fixture git")
}

fn text(output: &Output) -> String {
    String::from_utf8_lossy(&output.stdout).to_string()
}

struct Fixture {
    // Held so the scratch directory lives as long as the fixture.
    _scratch: Scratch,
    repo: PathBuf,
    profile: PathBuf,
    /// The two commits on `side`, oldest first, in full.
    side: [String; 2],
}

impl Fixture {
    fn at(&self, arguments: &[&str]) -> Output {
        let mut all = vec!["-C", self.repo.to_str().expect("utf-8")];
        all.extend(arguments);
        self.with(&all)
    }

    fn with(&self, arguments: &[&str]) -> Output {
        Command::new(env!("CARGO_BIN_EXE_minicon-srcmgr"))
            .args(["--profile", self.profile.to_str().expect("utf-8"), "--git", git_executable().to_str().expect("utf-8")])
            .args(arguments)
            .output()
            .expect("run minicon-srcmgr")
    }

    fn git(&self, arguments: &[&str]) -> String {
        let output = git(&self.repo, arguments);
        assert!(output.status.success(), "git {arguments:?}: {}", String::from_utf8_lossy(&output.stderr));
        text(&output).trim().to_owned()
    }

    fn out(&self, output: &Output) -> String {
        assert!(output.status.success(), "exit {:?}: {}", output.status.code(), String::from_utf8_lossy(&output.stderr));
        text(output)
    }

    fn head(&self) -> String {
        self.git(&["rev-parse", "HEAD"])
    }

    fn subjects(&self) -> Vec<String> {
        self.git(&["log", "--format=%s"]).lines().map(str::to_owned).collect()
    }
}

/// A trusted repository on `main` with one commit after `base`, and a `side`
/// branch with two more.
fn trusted(name: &str) -> Fixture {
    let scratch = Scratch::new(name);
    let repo = scratch.root.join("repo");
    fs::create_dir_all(&repo).expect("repo");
    assert!(git(&repo, &["init", "-q", "-b", "main"]).status.success());
    let commit = |message: &str, file: &str, content: &str| {
        fs::write(repo.join(file), content).expect("write");
        assert!(git(&repo, &["add", "."]).status.success());
        assert!(git(&repo, &["commit", "-q", "-m", message]).status.success());
    };
    commit("base", "a.txt", "base\n");
    assert!(git(&repo, &["checkout", "-q", "-b", "side"]).status.success());
    commit("side one", "b.txt", "side one\n");
    let side_one = String::from_utf8_lossy(&git(&repo, &["rev-parse", "HEAD"]).stdout).trim().to_owned();
    commit("side two", "c.txt", "side two\n");
    let side_two = String::from_utf8_lossy(&git(&repo, &["rev-parse", "HEAD"]).stdout).trim().to_owned();
    assert!(git(&repo, &["checkout", "-q", "main"]).status.success());
    commit("main one", "m.txt", "main one\n");
    let profile = scratch.root.join("profile");
    let fixture = Fixture { _scratch: scratch, repo, profile, side: [side_one, side_two] };
    assert!(fixture.at(&["trust", "grant"]).status.success());
    fixture
}

#[test]
fn cherry_pick_puts_the_commit_on_head_as_a_new_commit() {
    let fixture = trusted("pick");
    let before = fixture.head();
    let out = fixture.out(&fixture.at(&["cherry-pick", &fixture.side[0]]));
    assert!(out.contains("cherry-pick") && out.contains(&fixture.side[0][..12]), "{out}");
    let after = fixture.head();
    assert_ne!(after, before);
    assert_ne!(after, fixture.side[0], "a new id");
    assert!(out.contains(&after[..12]), "the new commit is named: {out}");
    assert_eq!(fixture.subjects(), ["side one", "main one", "base"]);
    assert!(fixture.repo.join("b.txt").exists());
    // An abbreviated id is enough, because that is what `log` prints.
    let out = fixture.out(&fixture.at(&["cherry-pick", &fixture.side[1][..12]]));
    assert!(out.contains("side two"), "{out}");
    assert_eq!(fixture.subjects()[..2], ["side two", "side one"]);
}

#[test]
fn revert_puts_the_change_back_with_gits_own_message() {
    let fixture = trusted("revert");
    let out = fixture.out(&fixture.at(&["revert", "HEAD"]));
    assert!(out.contains("Revert \"main one\""), "Git's own message: {out}");
    assert!(!fixture.repo.join("m.txt").exists(), "the change is undone");
    assert_eq!(fixture.subjects()[..2], ["Revert \"main one\"", "main one"]);
    // `--no-edit` is accepted and changes nothing: the product has no editor.
    // Measured on 2.47: reverting a revert is written `Reapply "..."`, which
    // is Git's wording and is passed on as it is.
    let out = fixture.out(&fixture.at(&["revert", "--no-edit", "HEAD"]));
    assert!(out.contains("Reapply \"main one\""), "{out}");
    assert!(fixture.repo.join("m.txt").exists(), "the revert is itself reverted");
}

#[test]
fn a_merge_is_refused_by_name_and_nothing_moves() {
    let fixture = trusted("merge");
    let merged = git(&fixture.repo, &["merge", "-q", "--no-ff", "side", "-m", "merge side"]);
    assert!(merged.status.success(), "{}", String::from_utf8_lossy(&merged.stderr));
    let merge = fixture.head();
    let output = fixture.at(&["cherry-pick", &merge]);
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("merge"), "{}", String::from_utf8_lossy(&output.stderr));
    let output = fixture.at(&["revert", &merge]);
    assert!(!output.status.success());
    assert_eq!(fixture.head(), merge, "nothing moved");
}

#[test]
fn a_target_that_is_not_a_commit_is_refused_before_anything_runs() {
    let fixture = trusted("not-a-commit");
    let before = fixture.head();
    for target in ["deadbeef", "HEAD~99", "-x", "a b"] {
        let output = fixture.at(&["cherry-pick", target]);
        assert!(!output.status.success(), "{target}");
    }
    assert_eq!(fixture.head(), before);
    // Usage: more than one commit, or none.
    assert_eq!(fixture.at(&["cherry-pick"]).status.code(), Some(129));
    assert_eq!(fixture.at(&["cherry-pick", "a", "b"]).status.code(), Some(129));
    // `git cherry-pick --continue` belongs to an operation in progress, which
    // the product finishes in its window; it is named, not guessed at.
    let continue_ = fixture.at(&["cherry-pick", "--continue"]);
    assert_eq!(continue_.status.code(), Some(129));
    assert!(String::from_utf8_lossy(&continue_.stderr).contains("window"), "{}", String::from_utf8_lossy(&continue_.stderr));
    assert_eq!(fixture.at(&["revert"]).status.code(), Some(129));
}

#[test]
fn a_conflict_stops_and_the_operation_is_left_in_progress() {
    let fixture = trusted("conflict");
    // Two branches from one commit change the same line differently.
    let fork = fixture.head();
    fs::write(fixture.repo.join("a.txt"), "from main\n").expect("write");
    assert!(git(&fixture.repo, &["commit", "-q", "-am", "main edits a"]).status.success());
    let before = fixture.head();
    assert!(git(&fixture.repo, &["checkout", "-q", "-b", "clash", &fork]).status.success());
    fs::write(fixture.repo.join("a.txt"), "from clash\n").expect("write");
    assert!(git(&fixture.repo, &["commit", "-q", "-am", "clash edits a"]).status.success());
    let clashing = fixture.head();
    assert!(git(&fixture.repo, &["checkout", "-q", "main"]).status.success());
    let output = fixture.at(&["cherry-pick", &clashing]);
    assert!(!output.status.success(), "a stop is not a success");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("stopped in the middle of a cherry-pick"), "{stderr}");
    assert!(stderr.contains("window"), "the way on is named: {stderr}");
    assert!(fixture.repo.join(".git/CHERRY_PICK_HEAD").exists(), "Git's marker is the record");
    assert_eq!(fixture.head(), before, "nothing was committed");
    // The snapshot the window and `control` read names the operation.
    let snapshot = fixture.out(&fixture.at(&["control", "repo-snapshot"]));
    assert!(snapshot.contains("\"operation\": \"cherry-pick\"") && snapshot.contains("\"blocks_writes\": true"), "{snapshot}");
    assert!(snapshot.contains("a.txt"), "the unmerged path is named: {snapshot}");
}

#[test]
fn an_untrusted_repository_refuses_before_git_runs() {
    let scratch = Scratch::new("untrusted");
    let repo = scratch.root.join("repo");
    fs::create_dir_all(&repo).expect("repo");
    assert!(git(&repo, &["init", "-q", "-b", "main"]).status.success());
    let profile = scratch.root.join("profile");
    let fixture = Fixture { _scratch: scratch, repo, profile, side: [String::new(), String::new()] };
    let output = fixture.at(&["revert", "HEAD"]);
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("trust grant"));
}
