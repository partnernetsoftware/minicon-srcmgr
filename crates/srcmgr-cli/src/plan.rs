//! The control plan: what `plan-action` writes and `execute-plan` consumes
//! ([PRD 13]).
//!
//! A plan is the window's reviewed confirmation, made durable so that another
//! process can present it. It carries the same bindings the window's
//! `Prepared` does (the repository's trust fingerprint and a hash of the state
//! it previewed), the same sixty-second life, the same one-use token, and the
//! risk class that decides whether it needs the destructive opt-in.
//!
//! It never carries file content, a credential, a patch body or raw helper
//! output: a plan names what will happen, it does not hold the means.

use std::time::{Duration, SystemTime, UNIX_EPOCH};

use minicon_core::json::JsonValue;

/// A plan is good for this long from creation, as the window's previews are.
pub const LIFETIME: Duration = Duration::from_secs(60);

/// Whether a plan's effect can be undone by ordinary Git history.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Risk {
    /// Refuses, or changes the index, a ref or the worktree in a way history
    /// or the reflog keeps.
    Ordinary,
    /// Loses commits, files or staged content that no ref retains.
    Destructive,
}

impl Risk {
    pub fn as_str(self) -> &'static str {
        match self {
            Risk::Ordinary => "ordinary",
            Risk::Destructive => "destructive",
        }
    }
}

/// One action the window already offers, spelled as `plan-action` takes it.
/// The arguments are the ones the window's own job carries; none is a raw
/// Git argument.
///
/// `Commit` carries no message. The message goes to the repository's draft,
/// which is where the window keeps it and where PRD 13 requires the exact
/// submitted text to be before Git is launched; a plan names what will
/// happen and holds no content.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Action {
    Stage { paths: Vec<String> },
    Unstage { paths: Vec<String> },
    CreateBranch { name: String },
    SwitchBranch { name: String },
    /// Commit the index. `files` are the paths the review found staged, so
    /// the plan's effects can name them; they are not re-checked at execution,
    /// where the index binding is.
    Commit { files: Vec<String> },
    /// Create a tag at HEAD. `annotated` says whether it carries a message,
    /// which is bound by digest as a commit's is.
    CreateTag { name: String, annotated: bool },
    /// Delete a local tag. Destructive: a tag has no reflog, so the name's
    /// reachability is the only thing keeping a tag object alive.
    DeleteTag { name: String },
    /// Move one commit with Git's sequencer. `source` is the full object id
    /// the target resolved to at plan time; a stop on a conflict leaves an
    /// operation in progress, which the job reports as `unknown`.
    CherryPick { source: String },
    Revert { source: String },
}

impl Action {
    pub fn verb(&self) -> &'static str {
        match self {
            Action::Stage { .. } => "stage",
            Action::Unstage { .. } => "unstage",
            Action::CreateBranch { .. } => "create-branch",
            Action::SwitchBranch { .. } => "switch-branch",
            Action::Commit { .. } => "commit",
            Action::CreateTag { .. } => "create-tag",
            Action::DeleteTag { .. } => "delete-tag",
            Action::CherryPick { .. } => "cherry-pick",
            Action::Revert { .. } => "revert",
        }
    }

    /// The risk class of this action under PRD 13. Stage, unstage, the
    /// branches and a commit move the index or a ref forward and lose
    /// nothing that history does not keep. Deleting a tag loses the only
    /// reference to a tag object, which has no reflog to come back from.
    pub fn risk(&self) -> Risk {
        match self {
            Action::DeleteTag { .. } => Risk::Destructive,
            _ => Risk::Ordinary,
        }
    }

    /// A short, redacted label for a job record: the verb and a count or name.
    pub fn label(&self) -> String {
        match self {
            Action::Stage { paths } | Action::Unstage { paths } => format!("{} {} path(s)", self.verb(), paths.len()),
            Action::CreateBranch { name } | Action::SwitchBranch { name } => format!("{} {name}", self.verb()),
            Action::Commit { files } => format!("commit {} file(s)", files.len()),
            Action::CreateTag { name, .. } | Action::DeleteTag { name } => format!("{} {name}", self.verb()),
            Action::CherryPick { source } | Action::Revert { source } => format!("{} {}", self.verb(), source.get(..12.min(source.len())).unwrap_or(source)),
        }
    }

    /// The `effects` array of the plan document: one line per thing that will
    /// happen, in the order it happens.
    pub fn effects(&self) -> Vec<JsonValue> {
        match self {
            Action::Stage { paths } => paths.iter().map(|path| effect("stage", path)).collect(),
            Action::Unstage { paths } => paths.iter().map(|path| effect("unstage", path)).collect(),
            Action::CreateBranch { name } => vec![effect("create-branch", name)],
            Action::SwitchBranch { name } => vec![effect("switch-branch", name)],
            Action::Commit { files } => files.iter().map(|path| effect("commit", path)).collect(),
            Action::CreateTag { name, annotated } => vec![effect(if *annotated { "create-annotated-tag" } else { "create-tag" }, name)],
            Action::DeleteTag { name } => vec![effect("delete-tag", name)],
            Action::CherryPick { source } => vec![effect("cherry-pick", source)],
            Action::Revert { source } => vec![effect("revert", source)],
        }
    }
}

fn effect(kind: &'static str, target: &str) -> JsonValue {
    JsonValue::Object(vec![("kind", kind.into()), ("target", target.into())])
}

/// What a plan is bound to. `state` is the `confirmation::state` hash of the
/// repository at plan time; `instance` is the profile's identity, so a plan
/// made under one profile is not found under another; `subject` binds what
/// the plan acts on that is not repository state, as a digest and never as
/// content: for a commit, the message, which lives in the draft and which the
/// execution compares by this digest so the commit made is the one planned.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Binding {
    pub worktree: String,
    pub fingerprint: String,
    pub state: String,
    pub instance: String,
    pub subject: String,
}

/// The stored plan. Encoded as tab-separated fields on one line, because the
/// store keeps text and every field here is a hex digest, a decimal number or
/// a path label with its controls escaped.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Plan {
    pub id: String,
    pub created: u64,
    pub binding: Binding,
    pub action: Action,
}

impl Plan {
    pub fn expires(&self) -> u64 {
        self.created + LIFETIME.as_secs()
    }

    pub fn risk(&self) -> Risk {
        self.action.risk()
    }

    /// Whether the plan may still be executed at `now`.
    pub fn is_live(&self, now: u64) -> bool {
        now >= self.created && now < self.expires()
    }

    /// The fields of the plan document after the schema string, in contract
    /// order. `control` adds the schema: every control document carries it.
    pub fn fields(&self) -> Vec<(&'static str, JsonValue)> {
        vec![
            ("id", self.id.clone().into()),
            ("verb", self.verb().into()),
            ("worktree", self.binding.worktree.clone().into()),
            ("trust_fingerprint", short_fingerprint(&self.binding.fingerprint).into()),
            ("generation", self.binding.state.clone().into()),
            ("effects", JsonValue::Array(self.action.effects())),
            ("risk", self.risk().as_str().into()),
            ("created", self.created.into()),
            ("expires", self.expires().into()),
        ]
    }

    fn verb(&self) -> &'static str {
        self.action.verb()
    }
}

/// The first twelve hex digits, which is what `trust grant` prints and what a
/// reader compares by.
fn short_fingerprint(fingerprint: &str) -> &str {
    fingerprint.get(..12.min(fingerprint.len())).unwrap_or(fingerprint)
}

/// Encodes a plan for the store. Fields never contain a tab or a newline: the
/// state and fingerprint are hex, the instance is hex, the worktree is a
/// display label (controls escaped) and an action's paths are too.
pub fn encode(plan: &Plan) -> String {
    let mut fields = vec![
        plan.created.to_string(),
        plan.binding.worktree.clone(),
        plan.binding.fingerprint.clone(),
        plan.binding.state.clone(),
        plan.binding.instance.clone(),
        plan.binding.subject.clone(),
    ];
    match &plan.action {
        Action::Stage { paths } | Action::Unstage { paths } => {
            fields.push(plan.verb().to_owned());
            fields.extend(paths.iter().cloned());
        }
        Action::CreateBranch { name } => {
            fields.push("create-branch".to_owned());
            fields.push(name.clone());
        }
        Action::SwitchBranch { name } => {
            fields.push("switch-branch".to_owned());
            fields.push(name.clone());
        }
        Action::Commit { files } => {
            fields.push("commit".to_owned());
            fields.extend(files.iter().cloned());
        }
        Action::CreateTag { name, annotated } => {
            fields.push("create-tag".to_owned());
            fields.push(if *annotated { "a".to_owned() } else { "l".to_owned() });
            fields.push(name.clone());
        }
        Action::DeleteTag { name } => {
            fields.push("delete-tag".to_owned());
            fields.push(name.clone());
        }
        Action::CherryPick { source } => {
            fields.push("cherry-pick".to_owned());
            fields.push(source.clone());
        }
        Action::Revert { source } => {
            fields.push("revert".to_owned());
            fields.push(source.clone());
        }
    }
    fields.join("\t")
}

/// Decodes a stored plan. `id` is the key it was found under; anything
/// malformed, with an unknown verb or with an empty path list is `None`, and
/// the caller refuses it rather than guessing.
pub fn decode(id: &str, body: &str) -> Option<Plan> {
    if body.contains('\n') || body.len() > 64 * 1024 {
        return None;
    }
    let fields: Vec<&str> = body.split('\t').collect();
    if fields.len() < 8 {
        return None;
    }
    let created = fields[0].parse::<u64>().ok()?;
    let (worktree, fingerprint, state, instance, subject) =
        (fields[1].to_owned(), fields[2].to_owned(), fields[3].to_owned(), fields[4].to_owned(), fields[5].to_owned());
    // The subject is a digest, an object id, or empty: an action with
    // nothing to bind says so with an empty field rather than by omitting it.
    // A digest is 64 hex digits; an object id is the 40 Git reports for SHA-1.
    if !is_hex(&fingerprint, 64) || !is_hex(&state, 64) || !is_hex(&instance, 64)
        || !(subject.is_empty() || is_hex(&subject, 64) || is_hex(&subject, 40))
        || id.len() != 32 || !is_hex(id, 32)
    {
        return None;
    }
    let arguments = &fields[7..];
    if arguments.iter().any(|argument| argument.is_empty()) || arguments.len() > 256 {
        return None;
    }
    let action = match fields[6] {
        "stage" if !arguments.is_empty() => Action::Stage { paths: arguments.iter().map(|p| (*p).to_owned()).collect() },
        "unstage" if !arguments.is_empty() => Action::Unstage { paths: arguments.iter().map(|p| (*p).to_owned()).collect() },
        "create-branch" if arguments.len() == 1 => Action::CreateBranch { name: arguments[0].to_owned() },
        "switch-branch" if arguments.len() == 1 => Action::SwitchBranch { name: arguments[0].to_owned() },
        "commit" if !arguments.is_empty() => Action::Commit { files: arguments.iter().map(|p| (*p).to_owned()).collect() },
        "create-tag" if matches!(arguments, ["a" | "l", _]) => {
            Action::CreateTag { annotated: arguments[0] == "a", name: arguments[1].to_owned() }
        }
        "delete-tag" if arguments.len() == 1 => Action::DeleteTag { name: arguments[0].to_owned() },
        "cherry-pick" if matches!(arguments, [source] if is_hex(source, 40)) => Action::CherryPick { source: arguments[0].to_owned() },
        "revert" if matches!(arguments, [source] if is_hex(source, 40)) => Action::Revert { source: arguments[0].to_owned() },
        _ => return None,
    };
    Some(Plan {
        id: id.to_owned(),
        created,
        binding: Binding { worktree, fingerprint, state, instance, subject },
        action,
    })
}

fn is_hex(text: &str, length: usize) -> bool {
    text.len() == length && text.bytes().all(|byte| byte.is_ascii_hexdigit())
}

/// Seconds since the epoch; the store and the clock are the authority on a
/// plan's life, never a monotonic counter, because two processes compare it.
pub fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |since| since.as_secs())
}

/// A plan id is 128 bits of platform entropy as 32 hex digits, the same shape
/// as a review ticket.
pub fn is_id(text: &str) -> bool {
    is_hex(text, 32)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn plan() -> Plan {
        Plan {
            id: "0123456789abcdef0123456789abcdef".into(),
            created: 1_700_000_000,
            binding: Binding {
                worktree: "D:\\work\\repo".into(),
                fingerprint: "ab".repeat(32),
                state: "cd".repeat(32),
                instance: "ef".repeat(32),
                subject: String::new(),
            },
            action: Action::Stage { paths: vec!["a.txt".into(), "src/b.rs".into()] },
        }
    }

    #[test]
    fn a_subject_digest_round_trips_and_a_malformed_one_is_refused() {
        let record = Plan { binding: Binding { subject: "12".repeat(32), ..plan().binding }, ..plan() };
        let (id, body) = (record.id.clone(), encode(&record));
        assert_eq!(decode(&id, &body), Some(record));
        let without = body.replacen(&format!("\t{}", "12".repeat(32)), "", 1);
        assert!(decode(&id, &without).is_none(), "a missing subject field shifts every field after it");
        let not_hex = body.replacen(&"12".repeat(32), "not-a-digest", 1);
        assert!(decode(&id, &not_hex).is_none(), "the subject is a digest or empty");
    }

    #[test]
    fn a_plan_round_trips_through_the_store_encoding() {
        let original = plan();
        let decoded = decode(&original.id, &encode(&original)).expect("decodes");
        assert_eq!(decoded, original);
    }

    #[test]
    fn every_action_round_trips() {
        for action in [
            Action::Stage { paths: vec!["one".into()] },
            Action::Unstage { paths: vec!["x".into(), "y".into()] },
            Action::CreateBranch { name: "feature/z".into() },
            Action::SwitchBranch { name: "main".into() },
            Action::Commit { files: vec!["a.txt".into(), "src/b.rs".into()] },
            Action::CreateTag { name: "v1".into(), annotated: false },
            Action::CreateTag { name: "v2".into(), annotated: true },
            Action::DeleteTag { name: "v0".into() },
            Action::CherryPick { source: "12".repeat(20) },
            Action::Revert { source: "ab".repeat(20) },
        ] {
            let original = Plan { action, ..plan() };
            assert_eq!(decode(&original.id, &encode(&original)), Some(original));
        }
    }

    #[test]
    fn a_commit_plan_names_its_files_and_carries_no_message() {
        let record = Plan { action: Action::Commit { files: vec!["a.txt".into()] }, ..plan() };
        let encoded = encode(&record);
        assert!(encoded.ends_with("\tcommit\ta.txt"), "{encoded}");
        assert!(!encoded.contains("message"), "the message is in the draft, not the plan");
        let text = String::from_utf8(minicon_core::json::to_vec(&JsonValue::Object(record.fields()))).expect("utf-8");
        assert!(text.contains(r#""verb":"commit""#) && text.contains(r#""kind":"commit","target":"a.txt""#), "{text}");
        assert_eq!(record.action.label(), "commit 1 file(s)");
        // A commit with nothing staged is not a plan; the review refuses it
        // first, and a record saying so is not one of ours.
        assert!(decode(&record.id, &format!("{}\tcommit", encoded.rsplit_once("\tcommit").unwrap().0)).is_none());
    }

    #[test]
    fn a_malformed_or_foreign_record_is_refused_not_guessed() {
        let id = plan().id;
        let good = encode(&plan());
        for (label, body) in [
            ("empty", String::new()),
            ("too few fields", "1\ta\tb".to_owned()),
            ("two lines", format!("{good}\nextra")),
            ("short digest", good.replace(&"ab".repeat(32), "ab")),
            ("unknown verb", good.replacen("\tstage\t", "\tforce-push\t", 1)),
            ("stage with no path", good.split('\t').take(6).collect::<Vec<_>>().join("\t") + "\tstage\t"),
            ("create-branch with two names", good.replacen("\tstage\ta.txt\tsrc/b.rs", "\tcreate-branch\ta\tb", 1)),
            ("commit with no file", good.replacen("\tstage\ta.txt\tsrc/b.rs", "\tcommit", 1)),
        ] {
            assert!(decode(&id, &body).is_none(), "{label}");
        }
        assert!(decode("not-an-id", &good).is_none(), "the id is checked too");
    }

    #[test]
    fn a_plan_lives_sixty_seconds_from_creation() {
        let plan = plan();
        assert!(!plan.is_live(plan.created - 1), "not before it was made");
        assert!(plan.is_live(plan.created));
        assert!(plan.is_live(plan.created + 59));
        assert!(!plan.is_live(plan.created + 60), "expired at the boundary");
    }

    #[test]
    fn the_fields_name_every_binding_and_effect() {
        let document = JsonValue::Object(plan().fields());
        let text = String::from_utf8(minicon_core::json::to_vec(&document)).expect("utf-8");
        assert!(text.contains(r#""id":"0123456789abcdef0123456789abcdef""#));
        assert!(text.contains(r#""verb":"stage""#), "the verb is in the document");
        assert!(text.contains(r#""trust_fingerprint":"abababababab""#), "twelve digits, as trust grant prints");
        assert!(text.contains(r#""risk":"ordinary""#));
        assert!(text.contains(r#""effects":[{"kind":"stage","target":"a.txt"},{"kind":"stage","target":"src/b.rs"}]"#), "one effect per path, in order: {text}");
        assert!(text.contains(r#""expires":1700000060"#), "created plus sixty");
    }

    #[test]
    fn a_label_never_carries_a_path_for_a_staging_action() {
        let plan = plan();
        assert_eq!(plan.action.label(), "stage 2 path(s)", "paths stay out of the job record");
        assert_eq!(Action::CreateBranch { name: "feature/x".into() }.label(), "create-branch feature/x", "a branch name is a ref, not source");
    }
}
