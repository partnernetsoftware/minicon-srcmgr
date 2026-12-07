//! `tag` through the CLI, in Git's spelling, against real Git. The oracle is
//! `git for-each-ref`: the product's list must equal Git's, and every create
//! and delete is checked by reading the ref back through Git itself. The
//! refusals measured on 2.47 are asserted as named outcomes with the
//! repository left as it was.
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
        let root = env::temp_dir().join(format!("srcmgr-tags-cli-{}-{nanos}-{unique}-{name}", std::process::id()));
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

fn oracle(directory: &Path) -> String {
    let output = git(directory, &["for-each-ref", "--format=%(refname:short) %(objectname) %(objecttype)", "refs/tags/"]);
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    String::from_utf8(output.stdout).expect("utf-8")
}

struct Fixture {
    scratch: Scratch,
    repo: PathBuf,
    profile: PathBuf,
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

    fn out(&self, output: &Output) -> String {
        assert!(output.status.success(), "exit {:?}: {}", output.status.code(), String::from_utf8_lossy(&output.stderr));
        String::from_utf8_lossy(&output.stdout).to_string()
    }

    fn head(&self) -> String {
        String::from_utf8_lossy(&git(&self.repo, &["rev-parse", "HEAD"]).stdout).trim().to_owned()
    }
}

/// A trusted repository with two commits on `main` and no tags.
fn trusted(name: &str) -> Fixture {
    let scratch = Scratch::new(name);
    let repo = scratch.root.join("repo");
    fs::create_dir_all(&repo).expect("repo");
    assert!(git(&repo, &["init", "-q", "-b", "main"]).status.success());
    fs::write(repo.join("a.txt"), "one\n").expect("write");
    assert!(git(&repo, &["add", "."]).status.success());
    assert!(git(&repo, &["commit", "-q", "-m", "one"]).status.success());
    fs::write(repo.join("a.txt"), "two\n").expect("write");
    assert!(git(&repo, &["add", "."]).status.success());
    assert!(git(&repo, &["commit", "-q", "-m", "two"]).status.success());
    let profile = scratch.root.join("profile");
    let fixture = Fixture { scratch, repo, profile };
    assert!(fixture.at(&["trust", "grant"]).status.success());
    fixture
}

#[test]
fn the_list_is_one_name_per_line_and_matches_git() {
    let fixture = trusted("list");
    assert_eq!(fixture.out(&fixture.at(&["tag"])), "", "no tags, no output, exit 0");
    assert!(fixture.at(&["tag", "v1"]).status.success());
    assert!(fixture.at(&["tag", "-a", "v2", "-m", "second"]).status.success());
    assert!(fixture.at(&["tag", "v0", "HEAD~1"]).status.success());
    // Git's own order, which is lexical by ref name.
    let expected = String::from_utf8_lossy(&git(&fixture.repo, &["tag"]).stdout).to_string();
    assert_eq!(fixture.out(&fixture.at(&["tag"])), expected);
    assert_eq!(fixture.out(&fixture.at(&["tag", "--list"])), expected);
    assert_eq!(fixture.out(&fixture.at(&["tag", "-l"])), expected);
    assert!(expected.lines().eq(["v0", "v1", "v2"]), "{expected}");
}

#[test]
fn a_lightweight_tag_points_at_head_and_reports_the_commit() {
    let fixture = trusted("lightweight");
    let head = fixture.head();
    let text = fixture.out(&fixture.at(&["tag", "v1"]));
    assert!(text.contains(&head[..12]), "the outcome names the object: {text}");
    assert_eq!(oracle(&fixture.repo), format!("v1 {head} commit\n"));
    // At a named commit.
    let older = String::from_utf8_lossy(&git(&fixture.repo, &["rev-parse", "HEAD~1"]).stdout).trim().to_owned();
    assert!(fixture.at(&["tag", "v0", &older]).status.success());
    assert!(oracle(&fixture.repo).contains(&format!("v0 {older} commit")));
}

#[test]
fn an_annotated_tag_is_a_tag_object_in_any_option_order() {
    let fixture = trusted("annotated");
    let head = fixture.head();
    for arguments in [
        vec!["tag", "-a", "a1", "-m", "one"],
        vec!["tag", "-m", "two", "-a", "a2"],
        // Measured on 2.47: `-m` alone makes an annotated tag.
        vec!["tag", "-m", "three", "a3"],
        vec!["tag", "-a", "a4", "-m", "four", "HEAD"],
    ] {
        assert!(fixture.at(&arguments).status.success(), "{arguments:?}");
    }
    for line in oracle(&fixture.repo).lines() {
        let mut fields = line.split(' ');
        let (name, target, kind) = (fields.next().unwrap(), fields.next().unwrap(), fields.next().unwrap());
        assert_eq!(kind, "tag", "{name} is annotated");
        assert_ne!(target, head, "{name} points at a tag object, not the commit");
    }
}

#[test]
fn an_annotated_tag_needs_a_committer_identity() {
    let fixture = trusted("identity");
    // The product's runner removes `GIT_CONFIG`, `_PARAMETERS` and `_COUNT`
    // from Git's environment, because a repository could inject through them.
    // It does not remove `GIT_CONFIG_GLOBAL` or `GIT_CONFIG_SYSTEM`, which
    // only name files: pointing both at an empty file hides the developer's
    // own identity from this child, as `git var GIT_COMMITTER_IDENT` exiting
    // 128 confirms (measured on 2.47).
    let empty = fixture.scratch.root.join("empty-gitconfig");
    fs::write(&empty, "").expect("empty config");
    let output = Command::new(env!("CARGO_BIN_EXE_minicon-srcmgr"))
        .args(["--profile", fixture.profile.to_str().expect("utf-8"), "--git", git_executable().to_str().expect("utf-8"), "-C", fixture.repo.to_str().expect("utf-8")])
        .args(["tag", "-a", "v9", "-m", "needs an identity"])
        .env("GIT_CONFIG_GLOBAL", &empty)
        .env("GIT_CONFIG_SYSTEM", &empty)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .output()
        .expect("run minicon-srcmgr");
    assert!(!output.status.success());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("committer identity"), "{stderr}");
    assert!(oracle(&fixture.repo).is_empty(), "no tag was made");
    // The same environment, a lightweight tag: no identity needed.
    let output = Command::new(env!("CARGO_BIN_EXE_minicon-srcmgr"))
        .args(["--profile", fixture.profile.to_str().expect("utf-8"), "--git", git_executable().to_str().expect("utf-8"), "-C", fixture.repo.to_str().expect("utf-8")])
        .args(["tag", "v9"])
        .env("GIT_CONFIG_GLOBAL", &empty)
        .env("GIT_CONFIG_SYSTEM", &empty)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .output()
        .expect("run minicon-srcmgr");
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
}

#[test]
fn a_duplicate_a_bad_name_and_a_missing_delete_are_refused_with_the_repository_unchanged() {
    let fixture = trusted("refusals");
    assert!(fixture.at(&["tag", "v1"]).status.success());
    let before = oracle(&fixture.repo);
    let duplicate = fixture.at(&["tag", "v1"]);
    assert!(!duplicate.status.success());
    assert!(String::from_utf8_lossy(&duplicate.stderr).contains("already exists"));
    assert_eq!(oracle(&fixture.repo), before);

    for name in ["bad..name", "-x", "ends.lock"] {
        let output = fixture.at(&["tag", name]);
        assert!(!output.status.success(), "{name}");
    }
    assert_eq!(oracle(&fixture.repo), before, "a refused name creates nothing");

    let missing = fixture.at(&["tag", "-d", "nope"]);
    assert_eq!(missing.status.code(), Some(1), "as `git tag -d nope` exits 1");
    assert!(String::from_utf8_lossy(&missing.stderr).contains("no local tag"));
    assert_eq!(oracle(&fixture.repo), before);

    // An unknown option is a usage error, as it is for Git (129).
    let unknown = fixture.at(&["tag", "--frobnicate"]);
    assert_eq!(unknown.status.code(), Some(129));
    // `-a` without `-m` would open an editor in Git; the product has none.
    let editor = fixture.at(&["tag", "-a", "v2"]);
    assert_eq!(editor.status.code(), Some(129));
    // `git tag -d` with no name deletes nothing and exits 0; the product
    // calls it what it is, a delete that names nothing.
    let nameless = fixture.at(&["tag", "-d"]);
    assert_eq!(nameless.status.code(), Some(129));
}

#[test]
fn a_delete_names_what_the_tag_pointed_at_and_the_ref_is_gone() {
    let fixture = trusted("delete");
    let head = fixture.head();
    assert!(fixture.at(&["tag", "v1"]).status.success());
    let text = fixture.out(&fixture.at(&["tag", "-d", "v1"]));
    assert!(text.contains("v1") && text.contains(&head[..12]), "{text}");
    assert!(oracle(&fixture.repo).is_empty(), "read back through Git");
    assert!(fixture.at(&["tag", "--delete", "v1"]).status.code() == Some(1), "already gone");
}

#[test]
fn an_untrusted_repository_refuses_before_git_runs() {
    let scratch = Scratch::new("untrusted");
    let repo = scratch.root.join("repo");
    fs::create_dir_all(&repo).expect("repo");
    assert!(git(&repo, &["init", "-q", "-b", "main"]).status.success());
    let profile = scratch.root.join("profile");
    let fixture = Fixture { scratch, repo, profile };
    let output = fixture.at(&["tag", "v1"]);
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("trust grant"));
    assert!(oracle(&fixture.repo).is_empty());
}
