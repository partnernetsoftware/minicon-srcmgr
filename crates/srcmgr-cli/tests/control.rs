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
fn the_unbuilt_write_verbs_are_refused_by_name_and_not_as_typos() {
    let scratch = Scratch::new("write-refused");
    // `cancel-job` is a verb PRD 13 names and this build does not answer: it
    // is named as not-in-this-build, not guessed at as a typo.
    let output = product(&scratch.0, &["control", "cancel-job", "abc"]);
    assert_eq!(output.status.code(), Some(129));
    assert!(String::from_utf8_lossy(&output.stderr).contains("not in this build"));
    // `merge`, `rebase` and `checkout` are plan-action verbs PRD 13 names;
    // they arrive with the history-move half and are named, not guessed at.
    let output = product(&scratch.0, &["control", "plan-action", "merge", "main"]);
    assert_eq!(output.status.code(), Some(129));
    assert!(String::from_utf8_lossy(&output.stderr).contains("not in this build"));
    let output = product(&scratch.0, &["control", "no-such-verb"]);
    assert_eq!(output.status.code(), Some(129));
    assert!(String::from_utf8_lossy(&output.stderr).contains("not a control verb"));
}

/// Everything a plan/execute/wait round needs: a trusted repository with one
/// modified file, and the paths to drive it.
struct Planned {
    scratch: Scratch,
    repo: PathBuf,
    profile: PathBuf,
}

fn trusted(name: &str) -> Planned {
    let scratch = Scratch::new(name);
    let repo = scratch.repository();
    let profile = scratch.0.join("profile");
    let output = product(&profile, &["-C", repo.to_str().expect("utf-8"), "trust", "grant"]);
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    Planned { scratch, repo, profile }
}

impl Planned {
    fn at(&self, arguments: &[&str]) -> Output {
        let mut all = vec!["-C", self.repo.to_str().expect("utf-8")];
        all.extend(arguments);
        product(&self.profile, &all)
    }

    /// HEAD, the index and the working file, as bytes: what "byte-identical"
    /// is asserted on.
    fn state_bytes(&self) -> Vec<u8> {
        let mut all = git(&self.repo, &["rev-parse", "HEAD"]).stdout;
        all.extend(fs::read(self.repo.join(".git/index")).expect("index"));
        all.extend(fs::read(self.repo.join("a.txt")).expect("worktree"));
        all
    }

    fn plan_id(&self, output: &Output) -> String {
        assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
        value_of(&String::from_utf8_lossy(&output.stdout), "id").expect("a plan id").to_owned()
    }
}

#[test]
fn planaction_lists_the_effects_and_writes_nothing() {
    let planned = trusted("plan-stage");
    let before = planned.state_bytes();
    let output = planned.at(&["control", "plan-action", "stage", "--", "a.txt"]);
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    let text = String::from_utf8_lossy(&output.stdout);
    assert!(text.contains(SCHEMA), "{text}");
    assert_eq!(
        top_level_keys(&output.stdout),
        ["schema", "id", "verb", "worktree", "trust_fingerprint", "generation", "effects", "risk", "created", "expires"],
        "{text}"
    );
    assert!(value_of(&text, "verb") == Some("stage"), "{text}");
    assert!(value_of(&text, "risk") == Some("ordinary"), "{text}");
    let id = value_of(&text, "id").expect("id");
    assert_eq!(id.len(), 32, "128 bits of entropy as hex: {id}");
    assert!(id.bytes().all(|byte| byte.is_ascii_hexdigit()), "{id}");
    assert!(text.contains(r#""effects": ["#), "the effects are an array: {text}");
    assert!(text.contains(r#""kind": "stage""#) && text.contains(r#""target": "a.txt""#), "{text}");
    let created = value_of(&text, "created").and_then(|value| value.parse::<u64>().ok()).expect("created");
    let expires = value_of(&text, "expires").and_then(|value| value.parse::<u64>().ok()).expect("expires");
    assert_eq!(expires - created, 60, "sixty seconds, as the window's previews");
    assert!(!text.contains("one\ntwo"), "a plan carries no file content: {text}");
    // Two plans for the same request get different ids, or a replayed id
    // could never be told from a fresh plan.
    let again = planned.at(&["control", "plan-action", "stage", "--", "a.txt"]);
    assert_ne!(planned.plan_id(&again), id);
    assert_eq!(planned.state_bytes(), before, "plan-action writes nothing");
}

#[test]
fn planaction_refuses_a_path_the_status_does_not_know() {
    let planned = trusted("plan-unknown-path");
    let output = planned.at(&["control", "plan-action", "stage", "--", "no-such.txt"]);
    assert!(!output.status.success());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("not a changed path"), "{stderr}");
    let output = planned.at(&["control", "plan-action", "create-branch", "bad..name"]);
    assert!(!output.status.success(), "a name Git refuses is refused at plan time");
}

#[test]
fn planaction_refuses_an_untrusted_repository_before_git_runs() {
    let scratch = Scratch::new("plan-untrusted");
    let repo = scratch.repository();
    let profile = scratch.0.join("profile");
    // A Git that leaves a marker when executed. The repository is not
    // trusted, so it must never run.
    let marker = scratch.0.join("git-ran");
    let fake = scratch.0.join("fake-git");
    #[cfg(windows)]
    fs::write(&fake, format!("@echo ran>\"{}\"\r\nexit /b 1\r\n", marker.display())).expect("fake git");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::write(&fake, format!("#!/bin/sh\ntouch '{}'\nexit 1\n", marker.display())).expect("fake git");
        fs::set_permissions(&fake, fs::Permissions::from_mode(0o755)).expect("mode");
    }
    let output = Command::new(env!("CARGO_BIN_EXE_minicon-srcmgr"))
        .args(["--profile", profile.to_str().expect("utf-8"), "--git", fake.to_str().expect("utf-8"), "-C", repo.to_str().expect("utf-8")])
        .args(["control", "plan-action", "stage", "--", "a.txt"])
        .output()
        .expect("run minicon-srcmgr");
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("trust grant"), "{}", String::from_utf8_lossy(&output.stderr));
    assert!(!marker.exists(), "Git ran for an untrusted repository");
}

#[test]
fn executeplan_stages_and_waitjob_reads_the_observed_outcome() {
    let planned = trusted("execute-stage");
    let id = planned.plan_id(&planned.at(&["control", "plan-action", "stage", "--", "a.txt"]));
    let output = planned.at(&["control", "execute-plan", &id]);
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    let text = String::from_utf8_lossy(&output.stdout);
    assert!(text.contains(SCHEMA), "{text}");
    assert_eq!(top_level_keys(&output.stdout), ["schema", "job", "state", "label", "outcome"], "{text}");
    assert!(value_of(&text, "job") == Some(id.as_str()), "{text}");
    assert!(value_of(&text, "state") == Some("observed"), "{text}");
    // Observed, not assumed: the index now holds the change.
    let staged = git(&planned.repo, &["diff", "--cached", "--name-only"]);
    assert!(String::from_utf8_lossy(&staged.stdout).contains("a.txt"), "the file is staged");

    let output = planned.at(&["control", "wait-job", &id, "--timeout", "2"]);
    assert!(output.status.success());
    let text = String::from_utf8_lossy(&output.stdout);
    assert!(value_of(&text, "state") == Some("observed"), "{text}");

    // `jobs` lists it, newest first, with the same state.
    let output = product(&planned.profile, &["control", "jobs"]);
    let text = String::from_utf8_lossy(&output.stdout);
    assert!(text.contains(&format!("\"job\": \"{id}\"")), "{text}");
    assert!(text.contains("\"state\": \"observed\""), "{text}");
}

#[test]
fn executeplan_branches_are_read_back_from_git() {
    let planned = trusted("execute-branch");
    let id = planned.plan_id(&planned.at(&["control", "plan-action", "create-branch", "feature/x"]));
    let output = planned.at(&["control", "execute-plan", &id]);
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    let text = String::from_utf8_lossy(&output.stdout);
    assert!(value_of(&text, "state") == Some("observed"), "{text}");
    let oid = String::from_utf8_lossy(&git(&planned.repo, &["rev-parse", "refs/heads/feature/x"]).stdout).trim().to_owned();
    assert!(!oid.is_empty(), "the branch exists");
    assert!(text.contains(&format!("branch feature/x at {}", &oid[..12])), "the outcome names the object id Git reports: {text}");
    // HEAD moved to the new branch, which `create-branch` does through
    // `switch -c`.
    assert!(String::from_utf8_lossy(&git(&planned.repo, &["branch", "--show-current"]).stdout).trim() == "feature/x");

    // Switching back: the state the plan was bound to is the one after the
    // branch was created, so this plan is made after, not before.
    let id = planned.plan_id(&planned.at(&["control", "plan-action", "switch-branch", "main"]));
    let output = planned.at(&["control", "execute-plan", &id]);
    assert!(value_of(&String::from_utf8_lossy(&output.stdout), "state") == Some("observed"));
    assert!(String::from_utf8_lossy(&git(&planned.repo, &["branch", "--show-current"]).stdout).trim() == "main");
}

#[test]
fn a_plan_is_used_once_and_a_replay_writes_nothing() {
    let planned = trusted("replay");
    let id = planned.plan_id(&planned.at(&["control", "plan-action", "stage", "--", "a.txt"]));
    assert!(planned.at(&["control", "execute-plan", &id]).status.success());
    let after = planned.state_bytes();
    // Unstage behind the plan's back, so a second run would have something
    // to do if it were allowed to.
    assert!(git(&planned.repo, &["reset", "-q", "HEAD", "a.txt"]).status.success());
    let reset = planned.state_bytes();
    let output = planned.at(&["control", "execute-plan", &id]);
    assert_eq!(output.status.code(), Some(1), "a replayed id fails: {:?}", output.status.code());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("no plan"), "{stderr}");
    assert_eq!(planned.state_bytes(), reset, "the replay wrote nothing");
    assert_ne!(reset, after, "the fixture really did change the repository between the two runs");
}

#[test]
fn a_plan_made_before_a_repository_change_is_stale() {
    let planned = trusted("stale");
    let id = planned.plan_id(&planned.at(&["control", "plan-action", "stage", "--", "a.txt"]));
    // Anything that changes HEAD, the entries or the index.
    fs::write(planned.repo.join("b.txt"), "other\n").expect("write");
    let before = planned.state_bytes();
    let output = planned.at(&["control", "execute-plan", &id]);
    assert_eq!(output.status.code(), Some(1));
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("stale") && stderr.contains("repository changed"), "{stderr}");
    assert_eq!(planned.state_bytes(), before, "a stale plan writes nothing");
    // And it is still there to be refused again, or to expire: a stale plan
    // is not consumed, because it was never launched.
    let output = planned.at(&["control", "execute-plan", &id]);
    assert!(String::from_utf8_lossy(&output.stderr).contains("stale"), "refused the same way twice");
}

#[test]
fn a_plan_from_another_profile_is_refused() {
    let planned = trusted("other-profile");
    let id = planned.plan_id(&planned.at(&["control", "plan-action", "stage", "--", "a.txt"]));
    let other = planned.scratch.0.join("other-profile");
    let output = Command::new(env!("CARGO_BIN_EXE_minicon-srcmgr"))
        .args(["--profile", other.to_str().expect("utf-8"), "--git", git_executable().to_str().expect("utf-8"), "control", "execute-plan", &id])
        .output()
        .expect("run minicon-srcmgr");
    assert_eq!(output.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&output.stderr).contains("no plan"), "{}", String::from_utf8_lossy(&output.stderr));
    // The plan is intact under its own profile.
    assert!(planned.at(&["control", "execute-plan", &id]).status.success());
}

#[test]
fn a_plan_whose_trust_was_revoked_is_stale() {
    let planned = trusted("revoked");
    let id = planned.plan_id(&planned.at(&["control", "plan-action", "stage", "--", "a.txt"]));
    assert!(planned.at(&["trust", "revoke"]).status.success());
    let before = planned.state_bytes();
    let output = planned.at(&["control", "execute-plan", &id]);
    assert!(!output.status.success(), "the trust gate refuses before the plan is read");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("trust grant"), "{stderr}");
    assert_eq!(planned.state_bytes(), before);
}

#[test]
fn waitjob_names_a_job_it_does_not_know() {
    let planned = trusted("wait-unknown");
    let output = planned.at(&["control", "wait-job", &"0".repeat(32)]);
    assert_eq!(output.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&output.stderr).contains("no job"));
    // An id that is not 32 hex digits is a usage error, not a missing job.
    let output = planned.at(&["control", "execute-plan", "not-an-id"]);
    assert_eq!(output.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&output.stderr).contains("32 hex digits"));
}

#[test]
fn a_commit_through_a_plan_is_journalled_observed_and_clears_the_draft() {
    let planned = trusted("commit-plan");
    let repo = &planned.repo;
    assert!(git(repo, &["add", "a.txt"]).status.success(), "stage the change first");
    let before = String::from_utf8_lossy(&git(repo, &["rev-parse", "HEAD"]).stdout).trim().to_owned();

    let id = planned.plan_id(&planned.at(&["control", "plan-action", "commit", "-m", "through a plan"]));
    let plan_text = String::from_utf8_lossy(&planned.at(&["control", "wait-job", &id, "--timeout", "1"]).stdout).to_string();
    assert!(!plan_text.contains("through a plan"), "no job exists before execution: {plan_text}");
    // Plan time: HEAD is untouched, and the message is the draft.
    assert_eq!(String::from_utf8_lossy(&git(repo, &["rev-parse", "HEAD"]).stdout).trim(), before);
    let draft = planned.at(&["draft", "show"]);
    assert!(String::from_utf8_lossy(&draft.stdout).contains("through a plan"), "the exact message is durable before Git runs");

    let output = planned.at(&["control", "execute-plan", &id]);
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    let text = String::from_utf8_lossy(&output.stdout);
    assert!(value_of(&text, "state") == Some("observed"), "{text}");
    let after = String::from_utf8_lossy(&git(repo, &["rev-parse", "HEAD"]).stdout).trim().to_owned();
    assert_ne!(after, before, "a commit was made");
    assert!(text.contains(&after[..12]), "the outcome names the object id Git reports: {text}");
    assert!(String::from_utf8_lossy(&git(repo, &["log", "-1", "--format=%s"]).stdout).trim() == "through a plan");
    // The draft is cleared after an observed commit, and no intent is left.
    assert!(!String::from_utf8_lossy(&planned.at(&["draft", "show"]).stdout).contains("through a plan"));
    let snapshot = product(&planned.profile, &["-C", repo.to_str().expect("utf-8"), "control", "repo-snapshot"]);
    assert!(value_of(&String::from_utf8_lossy(&snapshot.stdout), "pending_job") == Some("null"), "{}", String::from_utf8_lossy(&snapshot.stdout));
}

#[test]
fn a_commit_plan_is_refused_when_nothing_could_be_committed() {
    let planned = trusted("commit-refused");
    let repo = &planned.repo;
    // Nothing staged: the review is blocked, and no plan is made.
    let output = planned.at(&["control", "plan-action", "commit", "-m", "nothing to commit"]);
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("Nothing is staged"), "{}", String::from_utf8_lossy(&output.stderr));
    assert!(git(repo, &["add", "a.txt"]).status.success());
    // An empty message is refused before the review is read.
    let output = planned.at(&["control", "plan-action", "commit", "-m", "   "]);
    assert!(String::from_utf8_lossy(&output.stderr).contains("empty"), "{}", String::from_utf8_lossy(&output.stderr));
}

#[test]
fn a_commit_plan_whose_message_changed_is_refused_and_the_draft_is_kept() {
    let planned = trusted("commit-message-changed");
    let repo = &planned.repo;
    assert!(git(repo, &["add", "a.txt"]).status.success());
    let id = planned.plan_id(&planned.at(&["control", "plan-action", "commit", "-m", "the planned message"]));
    let before = String::from_utf8_lossy(&git(repo, &["rev-parse", "HEAD"]).stdout).trim().to_owned();
    // The draft is edited after the plan: the window lets the user keep
    // typing, so this is a real sequence.
    assert!(planned.at(&["draft", "save", "-m", "a different message"]).status.success());
    let output = planned.at(&["control", "execute-plan", &id]);
    // The plan itself launched and was spent, so the verb succeeds; that the
    // commit was refused is the job's state, in the document. A non-zero
    // exit is reserved for a plan that could not be launched at all.
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    let text = String::from_utf8_lossy(&output.stdout);
    assert!(value_of(&text, "state") == Some("refused"), "{text}");
    assert!(text.contains("message changed since the plan"), "{text}");
    assert_eq!(String::from_utf8_lossy(&git(repo, &["rev-parse", "HEAD"]).stdout).trim(), before, "nothing was committed");
    assert!(String::from_utf8_lossy(&planned.at(&["draft", "show"]).stdout).contains("a different message"), "the edited draft is kept");
    // And the plan is spent: a refused launch is still a launch.
    let replay = planned.at(&["control", "execute-plan", &id]);
    assert_eq!(replay.status.code(), Some(1), "a plan is used once even when its job was refused");
}

#[test]
fn a_commit_plan_is_stale_when_the_index_changed() {
    let planned = trusted("commit-stale-index");
    let repo = &planned.repo;
    assert!(git(repo, &["add", "a.txt"]).status.success());
    let id = planned.plan_id(&planned.at(&["control", "plan-action", "commit", "-m", "stale"]));
    // Another path is staged behind the plan's back: the commit would now
    // carry more than the plan named.
    fs::write(repo.join("b.txt"), "later\n").expect("write");
    assert!(git(repo, &["add", "b.txt"]).status.success());
    let output = planned.at(&["control", "execute-plan", &id]);
    assert!(!output.status.success());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("stale"), "{stderr}");
    assert!(String::from_utf8_lossy(&git(repo, &["log", "-1", "--format=%s"]).stdout).trim() == "initial", "nothing was committed");
}

#[test]
fn a_destructive_plan_needs_the_setting_and_the_flag_and_neither_alone() {
    let planned = trusted("destructive-tag");
    let repo = &planned.repo;
    assert!(git(repo, &["tag", "v1"]).status.success());
    let id = planned.plan_id(&planned.at(&["control", "plan-action", "delete-tag", "v1"]));
    // The plan itself names its class.
    let plan_again = planned.at(&["control", "plan-action", "delete-tag", "v1"]);
    let text = String::from_utf8_lossy(&plan_again.stdout);
    assert!(value_of(&text, "risk") == Some("destructive"), "{text}");
    assert!(text.contains(r#""kind": "delete-tag""#), "{text}");

    // Default: the setting is unset. The flag alone does not open the gate,
    // and the plan is not consumed by the refusal.
    let refused = planned.at(&["control", "execute-plan", "--confirm-destructive", &id]);
    assert_eq!(refused.status.code(), Some(1), "{}", String::from_utf8_lossy(&refused.stdout));
    assert!(String::from_utf8_lossy(&refused.stderr).contains("control.destructive is not 'allow'"), "{}", String::from_utf8_lossy(&refused.stderr));
    assert!(git(repo, &["tag", "-l"]).stdout.starts_with(b"v1"), "the tag is still there");

    // With the setting but without the flag: still refused, still not spent.
    assert!(product(&planned.profile, &["config", "set", "control.destructive", "allow"]).status.success());
    let refused = planned.at(&["control", "execute-plan", &id]);
    assert_eq!(refused.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&refused.stderr).contains("pass --confirm-destructive"), "{}", String::from_utf8_lossy(&refused.stderr));
    assert!(git(repo, &["tag", "-l"]).stdout.starts_with(b"v1"), "the tag is still there");

    // Both: the plan launches, and the deletion is read back.
    let output = planned.at(&["control", "execute-plan", "--confirm-destructive", &id]);
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    let text = String::from_utf8_lossy(&output.stdout);
    assert!(value_of(&text, "state") == Some("observed"), "{text}");
    assert!(text.contains("deleted tag v1"), "{text}");
    assert!(git(repo, &["tag", "-l"]).stdout.is_empty(), "the tag is gone, as Git reports it");
}

#[test]
fn a_tag_plan_creates_lightweight_and_annotated_tags_at_head() {
    // The repository's own identity, written before trust is granted: a
    // config change afterwards moves the fingerprint and the gate refuses.
    let scratch = Scratch::new("tag-plan");
    let repo = scratch.repository();
    assert!(git(&repo, &["config", "user.name", "Fixture"]).status.success());
    assert!(git(&repo, &["config", "user.email", "fixture@example.invalid"]).status.success());
    let profile = scratch.0.join("profile");
    assert!(product(&profile, &["-C", repo.to_str().expect("utf-8"), "trust", "grant"]).status.success());
    let planned = Planned { scratch, repo, profile };
    let repo = &planned.repo;
    let head = String::from_utf8_lossy(&git(repo, &["rev-parse", "HEAD"]).stdout).trim().to_owned();

    let id = planned.plan_id(&planned.at(&["control", "plan-action", "create-tag", "v1"]));
    let output = planned.at(&["control", "execute-plan", &id]);
    let text = String::from_utf8_lossy(&output.stdout);
    assert!(value_of(&text, "state") == Some("observed"), "{text}");
    assert!(text.contains(&format!("tag v1 at {}", &head[..12])), "{text}");
    assert!(String::from_utf8_lossy(&git(repo, &["for-each-ref", "--format=%(objecttype)", "refs/tags/v1"]).stdout).trim() == "commit");

    let id = planned.plan_id(&planned.at(&["control", "plan-action", "create-tag", "-m", "a release", "v2"]));
    let output = planned.at(&["control", "execute-plan", &id]);
    let text = String::from_utf8_lossy(&output.stdout);
    assert!(value_of(&text, "state") == Some("observed"), "{text}");
    assert!(text.contains("(annotated)"), "{text}");
    assert!(String::from_utf8_lossy(&git(repo, &["for-each-ref", "--format=%(objecttype)", "refs/tags/v2"]).stdout).trim() == "tag");
    assert!(String::from_utf8_lossy(&git(repo, &["tag", "-n1", "-l", "v2"]).stdout).contains("a release"), "the message is in the tag");

    // A duplicate is refused at plan time.
    let duplicate = planned.at(&["control", "plan-action", "create-tag", "v1"]);
    assert!(String::from_utf8_lossy(&duplicate.stderr).contains("already exists"));
    // A missing tag cannot be planned for deletion.
    let missing = planned.at(&["control", "plan-action", "delete-tag", "nope"]);
    assert!(String::from_utf8_lossy(&missing.stderr).contains("no local tag"));
}

#[test]
fn a_tag_plan_is_stale_when_the_tag_moved_under_it() {
    let planned = trusted("tag-moved");
    let repo = &planned.repo;
    assert!(git(repo, &["tag", "v1"]).status.success());
    let id = planned.plan_id(&planned.at(&["control", "plan-action", "delete-tag", "v1"]));
    // The tag is deleted and recreated at another object behind the plan.
    // HEAD, the entries and the index do not move, so the repository state
    // hash still matches: only the tag's own binding can catch this. The
    // object is a blob, which a tag may point at.
    let blob = String::from_utf8_lossy(&git(repo, &["hash-object", "-w", "a.txt"]).stdout).trim().to_owned();
    assert!(git(repo, &["tag", "-d", "v1"]).status.success());
    assert!(git(repo, &["tag", "v1", &blob]).status.success());
    assert!(product(&planned.profile, &["config", "set", "control.destructive", "allow"]).status.success());
    let output = planned.at(&["control", "execute-plan", "--confirm-destructive", &id]);
    assert!(output.status.success(), "launched and spent; the refusal is the job's state: {}", String::from_utf8_lossy(&output.stderr));
    let text = String::from_utf8_lossy(&output.stdout);
    assert!(value_of(&text, "state") == Some("refused"), "{text}");
    assert!(text.contains("moved since the plan"), "{text}");
    assert_eq!(String::from_utf8_lossy(&git(repo, &["rev-parse", "v1"]).stdout).trim(), blob, "the recreated tag is untouched");
}

/// A trusted repository on `main` with a `side` branch carrying one commit
/// to pick, for the sequencer plans.
fn with_side(name: &str) -> (Planned, String) {
    let planned = trusted(name);
    let repo = &planned.repo;
    assert!(git(repo, &["stash", "-q"]).status.success(), "set the uncommitted change aside");
    assert!(git(repo, &["checkout", "-q", "-b", "side"]).status.success());
    fs::write(repo.join("b.txt"), "side\n").expect("write");
    assert!(git(repo, &["add", "b.txt"]).status.success());
    assert!(git(repo, &["commit", "-q", "-m", "side one"]).status.success());
    let side = String::from_utf8_lossy(&git(repo, &["rev-parse", "HEAD"]).stdout).trim().to_owned();
    assert!(git(repo, &["checkout", "-q", "main"]).status.success());
    (planned, side)
}

#[test]
fn a_cherry_pick_plan_moves_head_and_is_read_back() {
    let (planned, side) = with_side("plan-pick");
    let repo = &planned.repo;
    let before = String::from_utf8_lossy(&git(repo, &["rev-parse", "HEAD"]).stdout).trim().to_owned();
    let id = planned.plan_id(&planned.at(&["control", "plan-action", "cherry-pick", &side[..12]]));
    // The plan records the full id, whatever abbreviation was given.
    let again = String::from_utf8_lossy(&planned.at(&["control", "plan-action", "cherry-pick", &side[..12]]).stdout).to_string();
    assert!(again.contains(&format!(r#""target": "{side}""#)), "the effect names the resolved commit: {again}");
    assert_eq!(String::from_utf8_lossy(&git(repo, &["rev-parse", "HEAD"]).stdout).trim(), before, "plan time writes nothing");

    let output = planned.at(&["control", "execute-plan", &id]);
    let text = String::from_utf8_lossy(&output.stdout);
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    assert!(value_of(&text, "state") == Some("observed"), "{text}");
    let after = String::from_utf8_lossy(&git(repo, &["rev-parse", "HEAD"]).stdout).trim().to_owned();
    assert_ne!(after, before);
    assert!(text.contains(&after[..12]) && text.contains("side one"), "{text}");
    assert!(repo.join("b.txt").exists());

    // Revert it through a plan, of the abbreviated id the history list shows.
    let id = planned.plan_id(&planned.at(&["control", "plan-action", "revert", &after[..12]]));
    let output = planned.at(&["control", "execute-plan", &id]);
    let text = String::from_utf8_lossy(&output.stdout);
    assert!(value_of(&text, "state") == Some("observed"), "{text}");
    // In the JSON document Git's quotes are escaped.
    assert!(text.contains("Revert \\\"side one\\\""), "{text}");
    assert!(!repo.join("b.txt").exists(), "the pick is undone; status: {}", String::from_utf8_lossy(&git(repo, &["status", "--short"]).stdout));
}

#[test]
fn a_sequencer_plan_refuses_a_merge_and_an_unknown_revision_at_plan_time() {
    let (planned, _side) = with_side("plan-pick-refused");
    let repo = &planned.repo;
    assert!(git(repo, &["merge", "-q", "--no-ff", "side", "-m", "merge side"]).status.success());
    let merge = String::from_utf8_lossy(&git(repo, &["rev-parse", "HEAD"]).stdout).trim().to_owned();
    let output = planned.at(&["control", "plan-action", "cherry-pick", &merge]);
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("merge"), "{}", String::from_utf8_lossy(&output.stderr));
    let output = planned.at(&["control", "plan-action", "revert", "deadbeef"]);
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("does not name a commit"), "{}", String::from_utf8_lossy(&output.stderr));
}

#[test]
fn a_sequencer_plan_that_stops_on_a_conflict_is_unknown_not_refused() {
    let (planned, _side) = with_side("plan-conflict");
    let repo = &planned.repo;
    // Two branches from one commit change the same line differently.
    let fork = String::from_utf8_lossy(&git(repo, &["rev-parse", "HEAD"]).stdout).trim().to_owned();
    fs::write(repo.join("a.txt"), "from main\n").expect("write");
    assert!(git(repo, &["commit", "-q", "-am", "main edits a"]).status.success());
    let before = String::from_utf8_lossy(&git(repo, &["rev-parse", "HEAD"]).stdout).trim().to_owned();
    assert!(git(repo, &["checkout", "-q", "-b", "clash", &fork]).status.success());
    fs::write(repo.join("a.txt"), "from clash\n").expect("write");
    assert!(git(repo, &["commit", "-q", "-am", "clash edits a"]).status.success());
    let clashing = String::from_utf8_lossy(&git(repo, &["rev-parse", "HEAD"]).stdout).trim().to_owned();
    assert!(git(repo, &["checkout", "-q", "main"]).status.success());
    let id = planned.plan_id(&planned.at(&["control", "plan-action", "cherry-pick", &clashing]));

    let output = planned.at(&["control", "execute-plan", &id]);
    // The plan launched and was spent; what Git did is the job's state.
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    let text = String::from_utf8_lossy(&output.stdout);
    assert!(value_of(&text, "state") == Some("unknown"), "{text}");
    assert!(text.contains("stopped in the middle of a cherry-pick"), "{text}");
    assert!(text.contains("window"), "the way on is named: {text}");
    assert_eq!(String::from_utf8_lossy(&git(repo, &["rev-parse", "HEAD"]).stdout).trim(), before, "nothing was committed");
    assert!(repo.join(".git/CHERRY_PICK_HEAD").exists(), "the operation is in progress");
    // `wait-job` reads the same state, and `jobs` lists it.
    let waited = planned.at(&["control", "wait-job", &id, "--timeout", "1"]);
    assert!(value_of(&String::from_utf8_lossy(&waited.stdout), "state") == Some("unknown"));
    // The plan is spent: a stop is a launch.
    assert_eq!(planned.at(&["control", "execute-plan", &id]).status.code(), Some(1));
    // While the operation is in progress no further write can be planned.
    let blocked = planned.at(&["control", "plan-action", "cherry-pick", &_side]);
    assert!(String::from_utf8_lossy(&blocked.stderr).contains("in the middle of"), "{}", String::from_utf8_lossy(&blocked.stderr));
}

#[test]
fn confirm_destructive_is_refused_unless_the_profile_allows_it() {
    let planned = trusted("destructive");
    let id = planned.plan_id(&planned.at(&["control", "plan-action", "stage", "--", "a.txt"]));
    // The flag is for a destructive plan; on an ordinary one it is a mistake
    // and is refused, with the plan left intact.
    let output = planned.at(&["control", "execute-plan", "--confirm-destructive", &id]);
    assert_eq!(output.status.code(), Some(1), "{:?}", output.status.code());
    assert!(String::from_utf8_lossy(&output.stderr).contains("not destructive"), "{}", String::from_utf8_lossy(&output.stderr));
    // `control.destructive` is `refuse` unless set: nothing in the profile
    // says `allow`, and the flag alone never opens the gate.
    let setting = product(&planned.profile, &["config", "get", "control.destructive"]);
    assert!(String::from_utf8_lossy(&setting.stdout).trim() == "unset", "absent by default: {}", String::from_utf8_lossy(&setting.stdout));
    // The plan still runs without the flag, because it is ordinary.
    assert!(planned.at(&["control", "execute-plan", &id]).status.success());
    // Setting it is a deliberate act with two values; a typo is not permission.
    let typo = product(&planned.profile, &["config", "set", "control.destructive", "alow"]);
    assert!(!typo.status.success(), "a misspelt value is refused");
    let setting = product(&planned.profile, &["config", "get", "control.destructive"]);
    assert!(String::from_utf8_lossy(&setting.stdout).trim() == "unset", "the refusal wrote nothing: {}", String::from_utf8_lossy(&setting.stdout));
    assert!(product(&planned.profile, &["config", "set", "control.destructive", "allow"]).status.success());
    let setting = product(&planned.profile, &["config", "get", "control.destructive"]);
    assert!(String::from_utf8_lossy(&setting.stdout).trim() == "allow", "{}", String::from_utf8_lossy(&setting.stdout));
}
