//! The observe verbs of the `control` surface ([PRD 13], the 0.2.3 plan).
//!
//! Every document carries the schema string and a field set that a script may
//! come to depend on, so each verb's field set is pinned here. The trust gate
//! is asserted the same way as for the Git-compatible verbs: a Git that leaves
//! a marker when executed must never run for an untrusted repository.

use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

const SCHEMA: &str = "\"schema\": \"minicon-srcmgr.control/1\"";

fn git_executable() -> PathBuf {
    env::var_os("SRCMGR_TEST_GIT").map_or_else(|| PathBuf::from("git"), PathBuf::from)
}

fn git(directory: &Path, arguments: &[&str]) -> Output {
    Command::new(git_executable())
        .current_dir(directory)
        .args(["-c", "core.hooksPath=/dev/null", "-c", "user.name=Fixture", "-c", "user.email=fixture@example.invalid"])
        .args(arguments)
        .output()
        .expect("run fixture git")
}

fn product(profile: &Path, arguments: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_minicon-srcmgr"))
        .args(["--profile", profile.to_str().expect("utf-8 profile"), "--git", git_executable().to_str().expect("utf-8 git")])
        .args(arguments)
        .output()
        .expect("run minicon-srcmgr")
}

/// The keys of the document's top-level object, in order.
///
/// The product writes with `to_vec_pretty`, which indents by two spaces per
/// level, so a top-level key is a line that begins with exactly two spaces and
/// a quote. A nested key begins with four. `minicon-core` has no general JSON
/// parser and a test-only dependency is not worth one; this depends on that
/// indentation, and would fail loudly (by finding no keys) if it changed.
fn top_level_keys(stdout: &[u8]) -> Vec<String> {
    String::from_utf8_lossy(stdout)
        .lines()
        .filter_map(|line| {
            let line = line.strip_prefix("  \"")?;
            let end = line.find("\": ")?;
            Some(line[..end].to_owned())
        })
        .collect()
}

/// The value of a top-level key, as written, without its quotes. Top-level
/// only: a nested object may hold the same key name (`head.name` beside
/// nothing else, but `entries[].path` beside `worktree`), and the first match
/// in the text would be the nested one.
fn value_of<'a>(stdout: &'a str, key: &str) -> Option<&'a str> {
    let prefix = format!("  \"{key}\": ");
    stdout.lines().find_map(|line| {
        let rest = line.strip_prefix(prefix.as_str())?;
        Some(rest.trim().trim_matches(',').trim().trim_matches('"'))
    })
}

struct Scratch(PathBuf);

impl Scratch {
    fn new(name: &str) -> Self {
        let root = env::temp_dir().join(format!("srcmgr-control-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).expect("scratch");
        Self(root)
    }

    fn repository(&self) -> PathBuf {
        let repo = self.0.join("repo");
        fs::create_dir_all(&repo).expect("create repo");
        let output = git(&repo, &["init", "-q", "-b", "main"]);
        assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
        fs::write(repo.join("a.txt"), "one\n").expect("write");
        assert!(git(&repo, &["add", "."]).status.success());
        assert!(git(&repo, &["commit", "-q", "-m", "initial"]).status.success());
        fs::write(repo.join("a.txt"), "one\ntwo\n").expect("modify");
        repo
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn version_names_the_product_the_floor_and_the_schema() {
    let scratch = Scratch::new("version");
    let output = product(&scratch.0, &["control", "version"]);
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    let text = String::from_utf8_lossy(&output.stdout);
    assert!(text.contains(SCHEMA), "{text}");
    assert!(value_of(&text, "product") == Some(env!("CARGO_PKG_VERSION")), "{text}");
    assert!(value_of(&text, "git_floor") == Some("2.43.0"), "{text}");
    assert_eq!(top_level_keys(&output.stdout), ["schema", "product", "git_floor"]);
}

#[test]
fn capabilities_report_the_selected_git_and_every_capability() {
    let scratch = Scratch::new("capabilities");
    let output = product(&scratch.0, &["control", "capabilities"]);
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    let text = String::from_utf8_lossy(&output.stdout);
    assert!(text.contains(SCHEMA), "{text}");
    assert_eq!(top_level_keys(&output.stdout), ["schema", "backends", "capabilities"]);
    for name in ["read-status", "read-diff", "stage", "commit", "push"] {
        assert!(text.contains(&format!("\"name\": \"{name}\"")), "{name} missing: {text}");
    }
    // The fixture Git is at or above the floor, so every capability is
    // available. `push` was reported unsupported here after it had shipped.
    let available = text.matches("\"state\": \"available\"").count();
    assert_eq!(available, 5, "every capability is available on a supported Git: {text}");
    // `meets_floor` is nested inside `backends[]`, so it is asserted literally.
    assert!(text.contains("\"meets_floor\": true"), "{text}");
}

#[test]
fn listrepositories_reads_the_profile_and_probes_nothing() {
    let scratch = Scratch::new("list");
    // A record whose directory does not exist: listing must still show it,
    // because a recent record is a hint and listing must not touch the disk.
    let missing = scratch.0.join("gone");
    let mut store = srcmgr_state::ProfileStore::open(&scratch.0.join("profile")).expect("profile");
    store.remember_repository("git", &missing).expect("remember");
    drop(store);

    let output = product(&scratch.0.join("profile"), &["control", "list-repositories"]);
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    let text = String::from_utf8_lossy(&output.stdout);
    assert_eq!(top_level_keys(&output.stdout), ["schema", "repositories"]);
    assert!(text.contains("gone"), "{text}");
    assert!(!missing.exists(), "listing must not create the missing directory");
}

#[test]
fn reposnapshot_refuses_an_untrusted_repository_before_git_runs() {
    let scratch = Scratch::new("snapshot-gate");
    let repo = scratch.repository();
    let marker = scratch.0.join("git-ran");

    // A Git that records being executed: the negative is proven by absence.
    let canary_source = scratch.0.join("canary.rs");
    fs::write(&canary_source, format!(
        "fn main() {{ std::fs::write({:?}, b\"ran\").unwrap(); println!(\"git version 2.47.0\"); }}",
        marker.as_os_str()
    ))
    .expect("write canary");
    let canary = scratch.0.join(if cfg!(windows) { "git-canary.exe" } else { "git-canary" });
    let compiled = Command::new("rustc").arg(&canary_source).arg("-o").arg(&canary).output().expect("rustc");
    assert!(compiled.status.success(), "compile the canary: {}", String::from_utf8_lossy(&compiled.stderr));

    let output = Command::new(env!("CARGO_BIN_EXE_minicon-srcmgr"))
        .args(["--profile", scratch.0.join("profile").to_str().expect("utf-8"), "--git"])
        .arg(&canary)
        .arg("-C")
        .arg(&repo)
        .args(["control", "repo-snapshot"])
        .output()
        .expect("run");
    assert_eq!(output.status.code(), Some(1));
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("trust grant -C <path>"), "{stderr}");
    assert!(output.stdout.is_empty(), "a refusal prints no document: {:?}", String::from_utf8_lossy(&output.stdout));
    assert!(!marker.exists(), "an untrusted repository must not run Git through control");
}

#[test]
fn reposnapshot_reports_the_same_state_the_window_shows() {
    let scratch = Scratch::new("snapshot");
    let repo = scratch.repository();
    let profile = scratch.0.join("profile");
    let granted = product(&profile, &["-C", repo.to_str().expect("utf-8"), "trust", "grant"]);
    assert!(granted.status.success(), "{}", String::from_utf8_lossy(&granted.stderr));

    let output = product(&profile, &["-C", repo.to_str().expect("utf-8"), "control", "repo-snapshot"]);
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    let text = String::from_utf8_lossy(&output.stdout);
    assert_eq!(
        top_level_keys(&output.stdout),
        ["schema", "worktree", "head", "entries", "operation", "blocks_writes", "unmerged", "unreadable", "pending_job"],
        "{text}"
    );
    assert!(text.contains("\"name\": \"main\""), "{text}");
    assert!(text.contains("\"path\": \"a.txt\"") && text.contains("\"unstaged\": \"modified\""), "{text}");
    assert!(value_of(&text, "operation") == Some("null"), "{text}");
    assert!(value_of(&text, "blocks_writes") == Some("false"), "{text}");
    assert!(value_of(&text, "pending_job") == Some("null"), "{text}");
    // The head revision is Git's, read back rather than assumed.
    let head = String::from_utf8_lossy(&git(&repo, &["rev-parse", "HEAD"]).stdout).trim().to_owned();
    assert!(text.contains(&head), "{text}");

    // The worktree is shown without the Windows verbatim prefix.
    assert!(!text.contains("\\\\?\\"), "{text}");
}

#[test]
fn reposnapshot_shows_an_unfinished_operation_and_its_unmerged_paths() {
    let scratch = Scratch::new("snapshot-operation");
    let repo = scratch.repository();
    let profile = scratch.0.join("profile");
    assert!(product(&profile, &["-C", repo.to_str().expect("utf-8"), "trust", "grant"]).status.success());

    // Two branches that conflict on one file.
    assert!(git(&repo, &["checkout", "-q", "-b", "feature"]).status.success());
    fs::write(repo.join("a.txt"), "feature\n").expect("write");
    assert!(git(&repo, &["commit", "-q", "-am", "feature"]).status.success());
    assert!(git(&repo, &["checkout", "-q", "main"]).status.success());
    fs::write(repo.join("a.txt"), "main\n").expect("write");
    assert!(git(&repo, &["commit", "-q", "-am", "main"]).status.success());
    assert!(!git(&repo, &["merge", "feature"]).status.success(), "the fixture must conflict");

    let output = product(&profile, &["-C", repo.to_str().expect("utf-8"), "control", "repo-snapshot"]);
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    let text = String::from_utf8_lossy(&output.stdout);
    assert!(value_of(&text, "operation") == Some("merge"), "{text}");
    assert!(value_of(&text, "blocks_writes") == Some("true"), "{text}");
    assert!(text.contains("\"a.txt\""), "the unmerged path is named: {text}");
}

#[test]
fn jobs_is_honest_about_having_none_yet() {
    let scratch = Scratch::new("jobs");
    let output = product(&scratch.0, &["control", "jobs"]);
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    assert_eq!(top_level_keys(&output.stdout), ["schema", "jobs"]);
    assert!(String::from_utf8_lossy(&output.stdout).contains("\"jobs\": []"));
}

#[test]
fn the_write_verbs_are_refused_by_name_and_not_as_typos() {
    let scratch = Scratch::new("write-refused");
    for verb in ["plan-action", "execute-plan", "wait-job"] {
        let output = product(&scratch.0, &["control", verb]);
        assert_eq!(output.status.code(), Some(129), "{verb}");
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(stderr.contains("not in this build"), "{verb}: {stderr}");
    }
    let output = product(&scratch.0, &["control", "no-such-verb"]);
    assert_eq!(output.status.code(), Some(129));
    assert!(String::from_utf8_lossy(&output.stderr).contains("not a control verb"));
}
