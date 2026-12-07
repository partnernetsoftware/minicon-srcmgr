//! Git-compatible command-line parsing for `minicon-srcmgr` ([PRD 01]).
//!
//! `git` puts the subcommand first and accepts its global options only before
//! it; `-C <path>` runs as if started in that directory, and without it the
//! repository is discovered from the current directory. This module parses one
//! invocation into a [`Parsed`] without touching the filesystem, so every rule
//! about `-C`, `--` and option order is a pure unit case.
//!
//! Options are per verb. A verb rejects an option it does not know by name
//! rather than silently ignoring it, because an ignored `--force` is worse than
//! a usage error.
//!
//! Behaviour that was measured against `git` 2.47 before being written here,
//! not assumed:
//!
//! - `-C` is accepted before the subcommand only; `git status -C .` is an
//!   unknown switch.
//! - `-C ""` is accepted and changes nothing.
//! - `--` ends options; a word that begins with `-` after it is a path.
//! - An unknown option is an error with the verb's usage and a non-zero exit.

use std::ffi::{OsStr, OsString};
use std::path::PathBuf;

/// One parsed invocation: the global options, the verb and what it takes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Parsed {
    /// `--profile DIR`, or `MINICON_SRCMGR_PROFILE` when absent.
    pub profile: Option<PathBuf>,
    /// `--git EXE`.
    pub git: Option<PathBuf>,
    /// `-C <path>`: run as if started there. The last occurrence wins.
    pub directory: Option<PathBuf>,
    /// The verb with its own arguments.
    pub command: Command,
}

/// The verbs. Repository verbs carry their operands only; the repository
/// itself comes from [`Parsed::directory`] or the current directory.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Command {
    /// `status [--porcelain[=v1|v2]] [-z] [--json]`
    Status { porcelain: Option<Porcelain>, null: bool, json: bool },
    /// `trust grant|revoke`
    Trust { action: TrustAction },
    /// `stage [--] <path>...`
    Stage { paths: Vec<OsString> },
    /// `unstage [--] <path>...`
    Unstage { paths: Vec<OsString> },
    /// `commit [-m <message>]`
    Commit { message: Option<OsString> },
    /// `cherry-pick <commit>`: one commit onto the current branch.
    CherryPick { target: String },
    /// `revert [--no-edit] <commit>`: one commit undone by a new commit.
    Revert { target: String },
    /// `draft save -m <message> | show | clear`
    Draft { action: DraftAction, message: Option<OsString> },
    /// `gui [--control]`: open the window; `--control` lets it answer
    /// `control ui-snapshot` on the local endpoint while it runs.
    Gui { control: bool },
    /// `diff [--staged] [--] <path>`
    Diff { staged: bool, path: OsString },
    /// `branch [--list] | -m [<old>] <new> | create <name> | switch <name>`
    Branch { action: BranchAction },
    /// `tag [--list] | tag <name> [<commit>] | tag -a <name> -m <message> [<commit>] | tag -d <name>`
    Tag { action: TagAction },
    /// `remote list|tracking [--json] | add|set-url|rename|remove ... [--yes]`
    Remote { action: RemoteAction },
    /// `fetch [--json] <remote>`
    Fetch { remote: String, json: bool },
    /// `clone [--branch <b>] [--depth <n>] <url> <dir>`
    Clone { url: String, directory: PathBuf, branch: Option<String>, depth: Option<u32> },
    /// `pull`
    Pull,
    /// `push <remote>`
    Push { remote: String },
    /// `hunk list [--staged] [--] <path> | hunk stage|unstage [--] <path> <n>`
    Hunk { action: HunkAction },
    /// `log [--skip <n>] [--limit <n>]`
    Log { skip: usize, limit: Option<usize> },
    /// `check-ignore [--] <path>`
    CheckIgnore { path: OsString },
    /// `config get|set <key> [value]`
    Config { action: ConfigAction },
    /// `control <verb>`: the observe verbs of the management surface
    /// ([PRD 13]). `plan-action`, `execute-plan` and `wait-job` arrive with
    /// the write half and are refused by name until then.
    Control { verb: ControlVerb },
    /// `--version`, `-V` or `version`
    Version,
}

/// Whether a word is an option rather than an operand. A commit is never
/// spelled with a leading dash, so in a verb that takes one commit, a word
/// that starts with one is an option the verb does not have.
fn starts_with_option(word: &OsStr) -> bool {
    word.to_str().is_some_and(|word| word.starts_with('-') && word != "-")
}

/// The `control` verbs this build answers.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ControlVerb {
    Version,
    Capabilities,
    ListRepositories,
    RepoSnapshot,
    Jobs,
    /// Asks the running `gui --control` window for the tree of its last frame.
    UiSnapshot,
    /// Makes a plan for one write and stores it; writes nothing.
    PlanAction { action: PlanAction },
    /// Consumes a plan and launches the job it describes.
    ExecutePlan { id: OsString, confirm_destructive: bool },
    /// Waits for a job to reach a final state.
    WaitJob { id: OsString, timeout: u64 },
}

/// One write `plan-action` can plan. The same four the window offers with an
/// ordinary risk class; a raw Git argument list is not among them and never
/// will be (PRD 13).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PlanAction {
    Stage { paths: Vec<String> },
    Unstage { paths: Vec<String> },
    CreateBranch { name: String },
    SwitchBranch { name: String },
    /// Commit the index with `text`. A plan is executed by another process,
    /// so the message is given here and never read from a draft.
    Commit { text: String },
    /// Create a tag at HEAD; `message` makes it annotated.
    CreateTag { name: String, message: Option<String> },
    /// Delete a local tag. Destructive under PRD 13.
    DeleteTag { name: String },
    /// Move one commit with Git's sequencer onto the current branch.
    CherryPick { target: String },
    Revert { target: String },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Porcelain {
    V1,
    V2,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TrustAction {
    Grant,
    Revoke,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DraftAction {
    Save,
    Show,
    Clear,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BranchAction {
    List,
    /// `-m [<old>] <new>`
    Rename { old: Option<String>, new: String },
    Create(String),
    Switch(String),
}

/// `tag`: list, create (lightweight or annotated) and delete, in Git's
/// spelling. Measured on 2.47: `-m` alone makes an annotated tag, options
/// come in any order, `-a` without `-m` opens an editor and `tag -d` with no
/// name deletes nothing and exits 0. The product has no editor and refuses
/// a delete that names nothing, since that is a mistake and not a no-op.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TagAction {
    List,
    /// `tag <name> [<commit>]`: the tag points at the commit.
    Create { name: String, target: Option<String> },
    /// `tag -a <name> -m <message> [<commit>]`, or the same without `-a`.
    Annotate { name: String, message: String, target: Option<String> },
    /// `tag -d <name>`
    Delete(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RemoteAction {
    List { json: bool },
    Tracking { json: bool },
    Change { change: RemoteChange, yes: bool },
}

/// The reviewed remote configuration changes, mirroring `srcmgr_git`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RemoteChange {
    Add { name: String, url: String, push_url: Option<String> },
    SetUrl { name: String, url: String, push: bool },
    Rename { from: String, to: String },
    Remove { name: String },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum HunkAction {
    List { staged: bool, path: OsString },
    Apply { path: OsString, number: usize, unstage: bool },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ConfigAction {
    Get { key: String },
    Set { key: String, value: OsString },
}

/// Why an invocation was refused. The message is what the user reads.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Usage(pub String);

impl std::fmt::Display for Usage {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for Usage {}

/// Splits one invocation. `arguments` excludes the program name.
pub fn parse<I, S>(arguments: I) -> Result<Parsed, Usage>
where
    I: IntoIterator<Item = S>,
    S: Into<OsString>,
{
    let words: Vec<OsString> = arguments.into_iter().map(Into::into).collect();
    let mut parsed = Parsed { profile: None, git: None, directory: None, command: Command::Version };
    let mut index = 0;

    // Global options come before the verb, and only there.
    while let Some(word) = words.get(index).map(|word| word.as_os_str()) {
        match word.to_str() {
            Some("--profile") => parsed.profile = Some(PathBuf::from(value(&words, &mut index, "--profile needs a directory")?)),
            Some("--git") => parsed.git = Some(PathBuf::from(value(&words, &mut index, "--git needs an executable path")?)),
            // git accepts `-C ""` as "do not change directory".
            Some("-C") => parsed.directory = Some(PathBuf::from(value(&words, &mut index, "-C needs a directory")?)),
            Some(word) if word.starts_with("-C") && word.len() > 2 => {
                parsed.directory = Some(PathBuf::from(OsStr::new(&word[2..])));
            }
            Some("-h") | Some("--help") => return Err(Usage(USAGE.to_owned())),
            Some("--version") | Some("-V") if words.len() == 1 => {
                parsed.command = Command::Version;
                return Ok(parsed);
            }
            Some(word) if word.starts_with('-') && word != "--" => {
                return Err(Usage(format!("unknown option '{word}'; global options come before the command, as in git")));
            }
            _ => break,
        }
        index += 1;
    }

    let Some(verb) = words.get(index).and_then(|word| word.to_str()) else {
        return Err(Usage(USAGE.to_owned()));
    };
    let rest = &words[index + 1..];
    parsed.command = match verb {
        "version" if rest.is_empty() => Command::Version,
        "status" => status(rest)?,
        "trust" => trust(rest)?,
        "stage" => Command::Stage { paths: operands(rest, "stage <path>...")? },
        "unstage" => Command::Unstage { paths: operands(rest, "unstage <path>...")? },
        "commit" => commit(rest)?,
        "cherry-pick" => match rest {
            [target] if !starts_with_option(target) => Command::CherryPick { target: text(target, "cherry-pick <commit>")? },
            // `--continue`, `--abort` and `--skip` finish an operation that is
            // in progress; the product does that in its window. `-x`, `-n`,
            // `--ff` and `-m` are not offered. Named, so they are not taken
            // for a commit.
            _ => return Err(Usage("cherry-pick <commit>; one commit. To continue or abort a stopped pick, resolve it in the window: minicon-srcmgr -C <path> gui".into())),
        },
        "revert" => match rest {
            // `git revert` opens an editor unless told not to; the product
            // has none and always writes Git's own `Revert "..."` message,
            // so `--no-edit` is accepted and changes nothing.
            [target] if !starts_with_option(target) => Command::Revert { target: text(target, "revert <commit>")? },
            [flag, target] if flag == "--no-edit" => Command::Revert { target: text(target, "revert <commit>")? },
            _ => return Err(Usage("revert [--no-edit] <commit>".into())),
        },
        "draft" => draft(rest)?,
        "gui" => match rest {
            [] => Command::Gui { control: false },
            [flag] if flag == "--control" => Command::Gui { control: true },
            _ => return Err(Usage("gui [--control]".into())),
        },
        "diff" => diff(rest)?,
        "branch" => branch(rest)?,
        "tag" => tag(rest)?,
        "remote" => remote(rest)?,
        "fetch" => fetch(rest)?,
        "clone" => clone(rest)?,
        "pull" if rest.is_empty() => Command::Pull,
        "push" => match rest {
            [remote] => Command::Push { remote: text(remote, "push <remote>")? },
            _ => return Err(Usage("push <remote>".into())),
        },
        "hunk" => hunk(rest)?,
        "log" => log(rest)?,
        "check-ignore" => check_ignore(rest)?,
        "config" => config(rest)?,
        "control" => Command::Control { verb: control(rest)? },
        // The removed private spelling names its replacement instead of
        // failing as an unknown word.
        "history" => return Err(Usage(REPLACED_HISTORY.into())),
        "setting" => return Err(Usage(REPLACED_SETTING.into())),
        "ignore" => return Err(Usage(REPLACED_IGNORE.into())),
        other => return Err(Usage(format!("'{other}' is not a minicon-srcmgr command. {USAGE_SHORT}"))),
    };
    Ok(parsed)
}

/// Reads the next word as the value of the option at `index`.
fn value(words: &[OsString], index: &mut usize, missing: &str) -> Result<OsString, Usage> {
    let word = words.get(*index + 1).ok_or_else(|| Usage(missing.to_owned()))?;
    *index += 1;
    Ok(word.clone())
}

fn text(word: &OsStr, missing: &str) -> Result<String, Usage> {
    word.to_str().map(str::to_owned).ok_or_else(|| Usage(missing.to_owned()))
}

fn number<T: std::str::FromStr>(word: &OsStr, flag: &str) -> Result<T, Usage> {
    word.to_str()
        .and_then(|value| value.parse().ok())
        .ok_or_else(|| Usage(format!("{flag} needs a number")))
}

/// Splits a verb's words into options and operands, each in the order written.
/// After `--` every word is an operand, which is the whole point of `--`.
/// Without it a word beginning with `-` is an option wherever it stands and
/// every other word is an operand, so `diff a.txt --staged` and
/// `diff --staged a.txt` parse alike.
fn split(words: &[OsString]) -> (Vec<&OsStr>, Vec<&OsStr>) {
    let mut options = Vec::new();
    let mut operands = Vec::new();
    let mut past_separator = false;
    for word in words {
        let word = word.as_os_str();
        if past_separator {
            operands.push(word);
        } else if word == "--" {
            past_separator = true;
        } else if word.to_str().is_some_and(|text| text.starts_with('-')) {
            options.push(word);
        } else {
            operands.push(word);
        }
    }
    (options, operands)
}

/// The path operands of a verb that takes paths and no options of its own.
fn operands(words: &[OsString], usage: &str) -> Result<Vec<OsString>, Usage> {
    let (options, operands) = split(words);
    if let Some(option) = options.first() {
        return Err(Usage(format!(
            "unknown option '{}'; write -- before a path that begins with -",
            option.to_string_lossy()
        )));
    }
    if operands.is_empty() {
        return Err(Usage(usage.to_owned()));
    }
    Ok(operands.into_iter().map(OsString::from).collect())
}

/// Refuses every option except the known ones. A word that is not UTF-8 is
/// refused too, because it is neither a known option nor a path here.
fn only_option(options: &[&OsStr], known: &[&str], verb: &str) -> Result<(), Usage> {
    for word in options {
        match word.to_str() {
            Some(option) if known.contains(&option) => {}
            Some(other) => return Err(Usage(format!("unknown option '{other}' for {verb}"))),
            None => return Err(Usage(format!("{verb} takes UTF-8 options"))),
        }
    }
    Ok(())
}

/// Refuses a word a verb that takes no operands has been given. An option is
/// named as an unknown option; anything else is an operand, and the likely
/// cause is the removed spelling where the repository was the first operand.
fn no_operand(word: &OsStr, verb: &str, usage: &str) -> Usage {
    match word.to_str() {
        Some(option) if option.starts_with('-') => Usage(format!("unknown option '{option}' for {verb}; {usage}")),
        _ => Usage(format!(
            "{verb} takes no path; the repository comes from -C <path> or the current directory. {usage}"
        )),
    }
}

fn status(words: &[OsString]) -> Result<Command, Usage> {
    const USAGE_LINE: &str = "status [--porcelain[=v2]] [-z] [--json]";
    let mut porcelain = None;
    let mut null = false;
    let mut json = false;
    for word in words {
        match word.to_str() {
            Some("--porcelain") | Some("--porcelain=v1") => porcelain = Some(Porcelain::V1),
            Some("--porcelain=v2") => porcelain = Some(Porcelain::V2),
            Some("-z") => null = true,
            Some("--json") => json = true,
            _ => return Err(no_operand(word, "status", USAGE_LINE)),
        }
    }
    if json && porcelain.is_some() {
        return Err(Usage("--json and --porcelain are different output formats; choose one".into()));
    }
    Ok(Command::Status { porcelain, null, json })
}

fn trust(words: &[OsString]) -> Result<Command, Usage> {
    match words {
        [action] => match action.to_str() {
            Some("grant") => Ok(Command::Trust { action: TrustAction::Grant }),
            Some("revoke") => Ok(Command::Trust { action: TrustAction::Revoke }),
            Some(other) => Err(Usage(format!("trust grant|revoke, not '{other}'"))),
            None => Err(Usage("trust grant|revoke".into())),
        },
        _ => Err(Usage("trust grant|revoke".into())),
    }
}

fn commit(words: &[OsString]) -> Result<Command, Usage> {
    let mut message = None;
    let mut index = 0;
    while index < words.len() {
        match words[index].to_str() {
            Some("-m") | Some("--message") => message = Some(value(words, &mut index, "-m needs a message")?),
            _ => return Err(no_operand(&words[index], "commit", "commit [-m <message>]")),
        }
        index += 1;
    }
    Ok(Command::Commit { message })
}

fn draft(words: &[OsString]) -> Result<Command, Usage> {
    match words {
        [action] => match action.to_str() {
            Some("show") => Ok(Command::Draft { action: DraftAction::Show, message: None }),
            Some("clear") => Ok(Command::Draft { action: DraftAction::Clear, message: None }),
            Some(other) => Err(Usage(format!("{DRAFT_USAGE}, not '{other}'"))),
            None => Err(Usage(DRAFT_USAGE.into())),
        },
        [action, flag, message] if action == "save" && flag == "-m" => Ok(Command::Draft {
            action: DraftAction::Save,
            message: Some(message.clone()),
        }),
        _ => Err(Usage(DRAFT_USAGE.into())),
    }
}

fn diff(words: &[OsString]) -> Result<Command, Usage> {
    const USAGE_LINE: &str = "diff [--staged] -- <path>";
    let (options, operands) = split(words);
    only_option(&options, &["--staged"], "diff")?;
    match operands.as_slice() {
        [path] => Ok(Command::Diff { staged: options.iter().any(|word| *word == "--staged"), path: (*path).to_owned() }),
        _ => Err(Usage(USAGE_LINE.into())),
    }
}

fn branch(words: &[OsString]) -> Result<Command, Usage> {
    const USAGE_LINE: &str = "branch [--list] | -m [<old>] <new> | create <name> | switch <name>";
    // Every word of this verb is a name or a known option, so non-UTF-8 is a
    // refusal rather than a lossy branch name.
    let words: Vec<&str> = words.iter().map(|word| word.to_str()).collect::<Option<_>>().ok_or_else(|| Usage(USAGE_LINE.into()))?;
    let rename = |old: Option<&str>, new: &str| {
        text(OsStr::new(new), USAGE_LINE).map(|new| Command::Branch {
            action: BranchAction::Rename {
                old: old.map(|old| old.to_owned()),
                new,
            },
        })
    };
    match words.as_slice() {
        // `git branch` and `git branch --list` are the Git spellings; `list`
        // is accepted beside `create` and `switch`, which are SrcMgr's own.
        [] | ["--list"] | ["-l"] | ["list"] => Ok(Command::Branch { action: BranchAction::List }),
        ["-m"] | ["--move"] => Err(Usage("branch -m [<old>] <new>".into())),
        ["-m", new] | ["--move", new] => rename(None, new),
        ["-m", old, new] | ["--move", old, new] => rename(Some(old), new),
        ["create", name] => Ok(Command::Branch { action: BranchAction::Create((*name).to_owned()) }),
        ["switch", name] => Ok(Command::Branch { action: BranchAction::Switch((*name).to_owned()) }),
        [first, ..] if first.starts_with('-') => Err(Usage(format!(
            "unknown option '{first}' for branch; supported: --list, -m [<old>] <new>"
        ))),
        _ => Err(Usage(USAGE_LINE.into())),
    }
}

fn tag(words: &[OsString]) -> Result<Command, Usage> {
    const USAGE_LINE: &str = "tag [--list] | tag <name> [<commit>] | tag -a <name> -m <message> [<commit>] | tag -d <name>";
    let words: Vec<&str> = words.iter().map(|word| word.to_str()).collect::<Option<_>>().ok_or_else(|| Usage(USAGE_LINE.into()))?;
    let mut annotate = false;
    let mut delete = false;
    let mut message = None;
    let mut plain = Vec::new();
    let mut index = 0;
    while index < words.len() {
        let word = words[index];
        match word {
            "-a" | "--annotate" => annotate = true,
            "-d" | "--delete" => delete = true,
            "-m" | "--message" => {
                index += 1;
                message = Some(words.get(index).ok_or_else(|| Usage("-m needs a message".into()))?);
            }
            "-l" | "--list" => {}
            first if first.starts_with('-') => {
                return Err(Usage(format!("unknown option '{first}' for tag; supported: --list, -a, -m <message>, -d")));
            }
            _ => plain.push(word),
        }
        index += 1;
    }
    let action = if delete {
        match (plain.as_slice(), message, annotate) {
            ([name], None, false) => TagAction::Delete((*name).to_owned()),
            _ => return Err(Usage("tag -d <name>".into())),
        }
    } else if message.is_some() || annotate {
        match (plain.as_slice(), message) {
            ([name], Some(message)) => TagAction::Annotate { name: (*name).to_owned(), message: (*message).to_owned(), target: None },
            ([name, target], Some(message)) => TagAction::Annotate { name: (*name).to_owned(), message: (*message).to_owned(), target: Some((*target).to_owned()) },
            _ => return Err(Usage("tag -a <name> -m <message> [<commit>]".into())),
        }
    } else {
        match plain.as_slice() {
            // `git tag` and `git tag --list` are the same command.
            [] => TagAction::List,
            [name] => TagAction::Create { name: (*name).to_owned(), target: None },
            [name, target] => TagAction::Create { name: (*name).to_owned(), target: Some((*target).to_owned()) },
            _ => return Err(Usage(USAGE_LINE.into())),
        }
    };
    Ok(Command::Tag { action })
}

fn remote(words: &[OsString]) -> Result<Command, Usage> {
    let mut json = false;
    let mut yes = false;
    let mut push = false;
    let mut push_url = None;
    let mut plain = Vec::new();
    let mut index = 0;
    while index < words.len() {
        match words[index].to_str() {
            Some("--json") => json = true,
            Some("--yes") => yes = true,
            Some("--push") => push = true,
            Some("--push-url") => push_url = Some(text(&value(words, &mut index, "--push-url needs a URL")?, "--push-url needs a URL")?),
            Some(other) if other.starts_with('-') => return Err(Usage(format!("unknown option '{other}' for remote"))),
            _ => plain.push(words[index].clone()),
        }
        index += 1;
    }
    let change = |change| Ok(Command::Remote { action: RemoteAction::Change { change, yes } });
    match &plain[..] {
        [action] if action == "list" && !yes => Ok(Command::Remote { action: RemoteAction::List { json } }),
        [action] if action == "tracking" && !yes => Ok(Command::Remote { action: RemoteAction::Tracking { json } }),
        [action, name, url] if action == "add" => change(RemoteChange::Add {
            name: text(name, "remote add <name> <url>")?,
            url: text(url, "remote add <name> <url>")?,
            push_url,
        }),
        [action, name, url] if action == "set-url" => change(RemoteChange::SetUrl {
            name: text(name, "remote set-url <name> <url>")?,
            url: text(url, "remote set-url <name> <url>")?,
            push,
        }),
        [action, from, to] if action == "rename" => change(RemoteChange::Rename {
            from: text(from, "remote rename <old> <new>")?,
            to: text(to, "remote rename <old> <new>")?,
        }),
        [action, name] if action == "remove" => change(RemoteChange::Remove { name: text(name, "remote remove <name>")? }),
        _ => Err(Usage(REMOTE_USAGE.into())),
    }
}

fn fetch(words: &[OsString]) -> Result<Command, Usage> {
    let mut json = false;
    let mut remote = None;
    for word in words {
        match word.to_str() {
            Some("--json") => json = true,
            Some(other) if other.starts_with('-') => return Err(Usage(format!("unknown option '{other}' for fetch"))),
            _ if remote.is_none() => remote = Some(text(word, "fetch <remote>")?),
            _ => return Err(Usage("fetch [--json] <remote>".into())),
        }
    }
    remote
        .map(|remote| Command::Fetch { remote, json })
        .ok_or_else(|| Usage("fetch [--json] <remote>".into()))
}

fn clone(words: &[OsString]) -> Result<Command, Usage> {
    let mut branch = None;
    let mut depth = None;
    let mut plain = Vec::new();
    let mut index = 0;
    while index < words.len() {
        match words[index].to_str() {
            Some("--branch") | Some("-b") => branch = Some(text(&value(words, &mut index, "--branch needs a name")?, "--branch needs a name")?),
            Some("--depth") => depth = Some(number(&value(words, &mut index, "--depth needs a number")?, "--depth")?),
            Some(other) if other.starts_with('-') => return Err(Usage(format!("unknown option '{other}' for clone"))),
            _ => plain.push(words[index].clone()),
        }
        index += 1;
    }
    match &plain[..] {
        [url, directory] => Ok(Command::Clone {
            url: text(url, "clone <url> <dir>")?,
            directory: PathBuf::from(directory),
            branch,
            depth,
        }),
        _ => Err(Usage("clone [--branch <b>] [--depth <n>] <url> <dir>".into())),
    }
}

fn hunk(words: &[OsString]) -> Result<Command, Usage> {
    let (options, operands) = split(words);
    only_option(&options, &["--staged"], "hunk")?;
    let staged = options.iter().any(|word| *word == "--staged");
    // `list` takes --staged; `stage`/`unstage` take a number instead.
    match operands.as_slice() {
        [action, path] if *action == "list" => Ok(Command::Hunk {
            action: HunkAction::List { staged, path: (*path).to_owned() },
        }),
        [action, path, given] if (*action == "stage" || *action == "unstage") && !staged => {
            // The command line numbers hunks from one, like `git add -p`; the
            // Git layer numbers them from zero.
            let shown = number::<usize>(given, "the hunk number")?;
            if shown == 0 {
                return Err(Usage("the hunk number starts at 1".into()));
            }
            Ok(Command::Hunk {
                action: HunkAction::Apply {
                    path: (*path).to_owned(),
                    number: shown - 1,
                    unstage: *action == "unstage",
                },
            })
        }
        _ => Err(Usage(HUNK_USAGE.into())),
    }
}

fn log(words: &[OsString]) -> Result<Command, Usage> {
    let mut skip = 0;
    let mut limit = None;
    let mut index = 0;
    while index < words.len() {
        match words[index].to_str() {
            Some("--skip") => skip = number(&value(words, &mut index, "--skip needs a number")?, "--skip")?,
            Some("--limit") => limit = Some(number(&value(words, &mut index, "--limit needs a number")?, "--limit")?),
            Some(word) if word.starts_with("--skip=") => skip = number(OsStr::new(&word[7..]), "--skip")?,
            Some(word) if word.starts_with("--limit=") => limit = Some(number(OsStr::new(&word[8..]), "--limit")?),
            _ => return Err(no_operand(&words[index], "log", "log [--skip <n>] [--limit <n>]")),
        }
        index += 1;
    }
    if limit == Some(0) {
        return Err(Usage("--limit must be at least 1".into()));
    }
    Ok(Command::Log { skip, limit })
}

fn check_ignore(words: &[OsString]) -> Result<Command, Usage> {
    match operands(words, "check-ignore -- <path>")?.as_slice() {
        [path] => Ok(Command::CheckIgnore { path: path.clone() }),
        _ => Err(Usage("check-ignore -- <path>".into())),
    }
}

fn config(words: &[OsString]) -> Result<Command, Usage> {
    match words {
        [action, key] if action == "get" => Ok(Command::Config {
            action: ConfigAction::Get { key: text(key, "config get <key>")? },
        }),
        [action, key, value] if action == "set" => Ok(Command::Config {
            action: ConfigAction::Set { key: text(key, "config set <key> [value]")?, value: value.clone() },
        }),
        _ => Err(Usage(CONFIG_USAGE.into())),
    }
}

const USAGE: &str = "usage: minicon-srcmgr [--profile DIR] [--git EXE] [-C <path>] <command> [<args>]

Commands (git spelling first; SrcMgr verbs keep their own names):
   status      show the working tree status
   stage       add literal paths to the index
   unstage     remove literal paths from the index
   commit      record the staged index
   branch      list, rename, create or switch branches
   tag         list, create or delete local tags
   log         list commits
   diff        show one path's changes
   clone       clone a repository (checkout deferred)
   fetch       fetch one remote
   pull        fast-forward pull
   push        push the current branch to one remote
   remote      list remotes or review a remote configuration change
   hunk        list, stage or unstage one hunk
   check-ignore  report which rule ignores a path
   draft       save, show or clear the commit-message draft
   config      get or set a SrcMgr preference
   trust       grant or revoke repository trust
   gui         open the workspace window
   control     the management surface: version, capabilities, list-repositories, repo-snapshot, jobs, plan-action, execute-plan, wait-job

'minicon-srcmgr <command> -h' prints that command's options.";
const USAGE_SHORT: &str = "run 'minicon-srcmgr -h' for the command list.";
const DRAFT_USAGE: &str = "draft save -m <message> | show | clear";
const REMOTE_USAGE: &str =
    "remote list|tracking [--json] | remote add <name> <url> [--push-url <url>] | remote set-url <name> <url> [--push] | remote rename <old> <new> | remote remove <name>   [--yes applies; otherwise preview only]";
const HUNK_USAGE: &str = "hunk list [--staged] -- <path> | hunk stage|unstage -- <path> <number>";
const CONFIG_USAGE: &str = "config get <key> | config set <key> <value>";
const REPLACED_HISTORY: &str = "'history' was removed; use 'log'. Example: minicon-srcmgr log -C <path> --limit 20";
const REPLACED_SETTING: &str = "'setting' was removed; use 'config'. Example: minicon-srcmgr config get history.limit";
const REPLACED_IGNORE: &str = "'ignore' was removed; use 'check-ignore'. Example: minicon-srcmgr check-ignore -C <path> -- <path>";
const CONTROL_USAGE: &str = "control version | capabilities | list-repositories | repo-snapshot | jobs | ui-snapshot | plan-action <verb> [--] <args> | execute-plan <id> [--confirm-destructive] | wait-job <id> [--timeout <s>] | cancel-job";
const PLAN_USAGE: &str = "plan-action stage|unstage [--] <path>... | plan-action create-branch|switch-branch <name> | plan-action commit -m <message> | plan-action create-tag [-m <message>] <name> | plan-action delete-tag <name> | plan-action cherry-pick|revert <commit>";
const EXECUTE_USAGE: &str = "execute-plan <id> [--confirm-destructive]";
const WAIT_USAGE: &str = "wait-job <id> [--timeout <seconds>]";

/// A verb PRD 13 names that this build does not answer. Refused by name, with
/// the reason, so it is not mistaken for a typo.
const CONTROL_UNBUILT_VERBS: &[&str] = &["cancel-job"];

/// `control <verb>`: one verb and its own operands, nothing else.
fn control(words: &[OsString]) -> Result<ControlVerb, Usage> {
    let Some((verb, rest)) = words.split_first() else {
        return Err(Usage(CONTROL_USAGE.into()));
    };
    let verb = verb.to_str().ok_or_else(|| Usage(CONTROL_USAGE.to_owned()))?;
    match verb {
        "version" if rest.is_empty() => Ok(ControlVerb::Version),
        "capabilities" if rest.is_empty() => Ok(ControlVerb::Capabilities),
        "list-repositories" if rest.is_empty() => Ok(ControlVerb::ListRepositories),
        "repo-snapshot" if rest.is_empty() => Ok(ControlVerb::RepoSnapshot),
        "jobs" if rest.is_empty() => Ok(ControlVerb::Jobs),
        "ui-snapshot" if rest.is_empty() => Ok(ControlVerb::UiSnapshot),
        "plan-action" => Ok(ControlVerb::PlanAction { action: plan_action(rest)? }),
        "execute-plan" => {
            let mut id = None;
            let mut confirm_destructive = false;
            for word in rest {
                if word == "--confirm-destructive" {
                    confirm_destructive = true;
                } else if id.is_none() {
                    id = Some(word.clone());
                } else {
                    return Err(Usage(EXECUTE_USAGE.into()));
                }
            }
            Ok(ControlVerb::ExecutePlan { id: id.ok_or_else(|| Usage(EXECUTE_USAGE.to_owned()))?, confirm_destructive })
        }
        "wait-job" => {
            let mut id = None;
            let mut timeout = 30_u64;
            let mut index = 0;
            while index < rest.len() {
                if rest[index] == "--timeout" {
                    index += 1;
                    let word = rest.get(index).ok_or_else(|| Usage(WAIT_USAGE.to_owned()))?;
                    timeout = word.to_str().and_then(|value| value.parse().ok())
                        .filter(|seconds| *seconds > 0 && *seconds <= 3600)
                        .ok_or_else(|| Usage("--timeout needs 1 to 3600 seconds".into()))?;
                } else if id.is_none() {
                    id = Some(rest[index].clone());
                } else {
                    return Err(Usage(WAIT_USAGE.into()));
                }
                index += 1;
            }
            Ok(ControlVerb::WaitJob { id: id.ok_or_else(|| Usage(WAIT_USAGE.to_owned()))?, timeout })
        }
        "version" | "capabilities" | "list-repositories" | "repo-snapshot" | "jobs" | "ui-snapshot" => {
            Err(Usage(format!("control {verb} takes no argument. {CONTROL_USAGE}")))
        }
        unbuilt if CONTROL_UNBUILT_VERBS.contains(&unbuilt) => Err(Usage(format!(
            "control {unbuilt} is not in this build. {CONTROL_USAGE}"
        ))),
        other => Err(Usage(format!("'{other}' is not a control verb. {CONTROL_USAGE}"))),
    }
}

/// `plan-action <verb> [--] <args...>`. Paths are taken after `--` or, without
/// it, as every word that is not an option, as `stage` and `unstage` take them.
/// The only option any verb accepts is `commit`'s `-m`.
fn plan_action(words: &[OsString]) -> Result<PlanAction, Usage> {
    let Some((verb, rest)) = words.split_first() else {
        return Err(Usage(PLAN_USAGE.into()));
    };
    let verb = verb.to_str().ok_or_else(|| Usage(PLAN_USAGE.to_owned()))?;
    // `-m` takes the next word as its value, whatever it looks like, so a
    // message of two words is one operand. Every other option is unknown
    // here: `plan-action` has no other, and a path that looks like one goes
    // after `--`.
    let mut message = None;
    let mut operands: Vec<&OsStr> = Vec::new();
    let mut index = 0;
    let mut after_double_dash = false;
    while index < rest.len() {
        let word = rest[index].as_os_str();
        if after_double_dash {
            operands.push(word);
        } else if word == "--" {
            after_double_dash = true;
        } else if (word == "-m" || word == "--message") && (verb == "commit" || verb == "create-tag") {
            if message.is_some() {
                return Err(Usage(format!("plan-action {verb} takes one -m. {PLAN_USAGE}")));
            }
            index += 1;
            message = Some(rest.get(index).ok_or_else(|| Usage("-m needs a message".into()))?.as_os_str());
        } else if word.to_str().is_some_and(|word| word.starts_with('-')) {
            let except = if verb == "commit" || verb == "create-tag" { " except -m <message>" } else { "" };
            return Err(Usage(format!("plan-action {verb} takes no option{except}; write -- before paths. {PLAN_USAGE}")));
        } else {
            operands.push(word);
        }
        index += 1;
    }
    let names = || operands.iter().map(|word| text(word, PLAN_USAGE)).collect::<Result<Vec<String>, Usage>>();
    match verb {
        "stage" => {
            let paths = names()?;
            if paths.is_empty() || paths.len() > 256 {
                return Err(Usage(PLAN_USAGE.into()));
            }
            Ok(PlanAction::Stage { paths })
        }
        "unstage" => {
            let paths = names()?;
            if paths.is_empty() || paths.len() > 256 {
                return Err(Usage(PLAN_USAGE.into()));
            }
            Ok(PlanAction::Unstage { paths })
        }
        "create-branch" => match names()?.as_slice() {
            [name] => Ok(PlanAction::CreateBranch { name: name.clone() }),
            _ => Err(Usage(PLAN_USAGE.into())),
        },
        "switch-branch" => match names()?.as_slice() {
            [name] => Ok(PlanAction::SwitchBranch { name: name.clone() }),
            _ => Err(Usage(PLAN_USAGE.into())),
        },
        "commit" => {
            // `-m <message>` and nothing else, as `commit` takes it. The
            // message is required: another process executes the plan, so
            // there is no draft to fall back on at plan time.
            match (message, operands.as_slice()) {
                (Some(message), []) => Ok(PlanAction::Commit { text: text(message, PLAN_USAGE)? }),
                _ => Err(Usage(format!("plan-action commit -m <message>, and nothing else. {PLAN_USAGE}"))),
            }
        }
        "create-tag" => {
            // `create-tag <name>` or `create-tag -m <message> <name>`, as
            // `tag` takes them; the plan makes the tag at HEAD.
            match (message, operands.as_slice()) {
                (None, [name]) => Ok(PlanAction::CreateTag { name: text(name, PLAN_USAGE)?, message: None }),
                (Some(message), [name]) => Ok(PlanAction::CreateTag { name: text(name, PLAN_USAGE)?, message: Some(text(message, PLAN_USAGE)?) }),
                _ => Err(Usage(format!("plan-action create-tag <name> | plan-action create-tag -m <message> <name>. {PLAN_USAGE}"))),
            }
        }
        "delete-tag" => match names()?.as_slice() {
            [name] => Ok(PlanAction::DeleteTag { name: name.clone() }),
            _ => Err(Usage(format!("plan-action delete-tag <name>. {PLAN_USAGE}"))),
        },
        "cherry-pick" | "revert" => match names()?.as_slice() {
            [target] if verb == "cherry-pick" => Ok(PlanAction::CherryPick { target: target.clone() }),
            [target] => Ok(PlanAction::Revert { target: target.clone() }),
            _ => Err(Usage(format!("plan-action {verb} <commit>. {PLAN_USAGE}"))),
        },
        "merge" | "rebase" | "checkout" => Err(Usage(format!(
            "plan-action {verb} is not in this build; it arrives with the history-move half. {PLAN_USAGE}"
        ))),
        other => Err(Usage(format!("'{other}' is not a plan-action verb. {PLAN_USAGE}"))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(words: &[&str]) -> Result<Parsed, Usage> {
        super::parse(words.iter().copied())
    }

    #[test]
    fn global_options_come_before_the_command_as_in_git() {
        let parsed = parse(&["--profile", "p", "--git", "g", "-C", "repo", "status"]).unwrap();
        assert_eq!(parsed.profile.as_deref(), Some(std::path::Path::new("p")));
        assert_eq!(parsed.git.as_deref(), Some(std::path::Path::new("g")));
        assert_eq!(parsed.directory.as_deref(), Some(std::path::Path::new("repo")));
        assert_eq!(parsed.command, Command::Status { porcelain: None, null: false, json: false });
        // Measured against git 2.47: `-C` after the subcommand is unknown.
        assert!(parse(&["status", "-C", "repo"]).is_err());
    }

    #[test]
    fn an_empty_directory_argument_changes_nothing_as_in_git() {
        let parsed = parse(&["-C", "", "status"]).unwrap();
        assert_eq!(parsed.directory.as_deref(), Some(std::path::Path::new("")));
        assert!(parse(&["-C"]).is_err(), "-C without a value is refused");
    }

    #[test]
    fn the_last_directory_wins_and_the_attached_form_is_accepted() {
        let parsed = parse(&["-C", "one", "-Crepo", "status"]).unwrap();
        assert_eq!(parsed.directory.as_deref(), Some(std::path::Path::new("repo")));
    }

    #[test]
    fn a_dash_path_is_a_path_after_the_separator_and_an_option_before_it() {
        let parsed = parse(&["stage", "--", "-dash.txt", "中文.txt"]).unwrap();
        assert_eq!(parsed.command, Command::Stage { paths: vec!["-dash.txt".into(), "中文.txt".into()] });
        let refused = parse(&["stage", "-dash.txt"]).unwrap_err();
        assert!(refused.0.contains("write -- before a path"), "{refused}");
        // A path that merely contains a dash, not at the start, needs no separator.
        assert_eq!(parse(&["stage", "a-b.txt"]).unwrap().command, Command::Stage { paths: vec!["a-b.txt".into()] });
    }

    #[test]
    fn every_verb_reads_its_own_options_and_rejects_the_rest() {
        assert_eq!(parse(&["status", "--porcelain=v2", "-z"]).unwrap().command, Command::Status { porcelain: Some(Porcelain::V2), null: true, json: false });
        assert_eq!(parse(&["status", "--porcelain"]).unwrap().command, Command::Status { porcelain: Some(Porcelain::V1), null: false, json: false });
        assert!(parse(&["status", "--json", "--porcelain"]).is_err(), "two output formats");
        assert!(parse(&["status", "--force"]).is_err());
        assert_eq!(parse(&["commit", "-m", "one"]).unwrap().command, Command::Commit { message: Some("one".into()) });
        assert_eq!(parse(&["commit"]).unwrap().command, Command::Commit { message: None });
        assert_eq!(parse(&["branch"]).unwrap().command, Command::Branch { action: BranchAction::List });
        assert_eq!(parse(&["branch", "list"]).unwrap().command, Command::Branch { action: BranchAction::List });
        assert_eq!(parse(&["branch", "--list"]).unwrap().command, Command::Branch { action: BranchAction::List });
        assert_eq!(parse(&["branch", "-m", "main", "develop"]).unwrap().command, Command::Branch { action: BranchAction::Rename { old: Some("main".into()), new: "develop".into() } });
        assert_eq!(parse(&["branch", "-m", "develop"]).unwrap().command, Command::Branch { action: BranchAction::Rename { old: None, new: "develop".into() } });
        assert_eq!(parse(&["log", "--skip", "2", "--limit", "5"]).unwrap().command, Command::Log { skip: 2, limit: Some(5) });
        assert_eq!(parse(&["log", "--skip=1"]).unwrap().command, Command::Log { skip: 1, limit: None });
        assert!(parse(&["log", "--limit", "0"]).is_err());
        assert!(parse(&["log", "--skip", "x"]).is_err());
        assert_eq!(parse(&["hunk", "unstage", "--", "a.txt", "3"]).unwrap().command, Command::Hunk { action: HunkAction::Apply { path: "a.txt".into(), number: 2, unstage: true } });
        assert!(parse(&["hunk", "stage", "a.txt", "0"]).is_err(), "hunks are numbered from 1");
        assert_eq!(parse(&["remote", "tracking", "--json"]).unwrap().command, Command::Remote { action: RemoteAction::Tracking { json: true } });
        assert_eq!(parse(&["remote", "rename", "a", "b", "--yes"]).unwrap().command, Command::Remote { action: RemoteAction::Change { change: RemoteChange::Rename { from: "a".into(), to: "b".into() }, yes: true } });
        assert_eq!(parse(&["fetch", "--json", "origin"]).unwrap().command, Command::Fetch { remote: "origin".into(), json: true });
        assert!(parse(&["fetch"]).is_err(), "fetch names one remote");
        assert_eq!(parse(&["clone", "--branch", "main", "--depth", "1", "u", "d"]).unwrap().command, Command::Clone { url: "u".into(), directory: "d".into(), branch: Some("main".into()), depth: Some(1) });
        assert!(parse(&["clone", "only-one"]).is_err());
        assert_eq!(parse(&["config", "set", "history.limit", "5"]).unwrap().command, Command::Config { action: ConfigAction::Set { key: "history.limit".into(), value: "5".into() } });
        assert!(parse(&["config", "set"]).is_err());
    }

    #[test]
    fn the_removed_spelling_names_its_replacement() {
        assert!(parse(&["history", "repo"]).unwrap_err().0.contains("'log'"));
        assert!(parse(&["setting", "get", "history.limit"]).unwrap_err().0.contains("'config'"));
        assert!(parse(&["ignore", "repo", "a.txt"]).unwrap_err().0.contains("'check-ignore'"));
        let unknown = parse(&["frobnicate"]).unwrap_err();
        assert!(unknown.0.contains("not a minicon-srcmgr command"), "{unknown}");
    }

    #[test]
    fn the_removed_shape_names_c_for_the_repository() {
        // `status <worktree>` was the 0.2.1 shape; the path is now an operand
        // the verb does not take, and the refusal says where the repository
        // comes from instead of calling the path an option.
        for (verb, word) in [("status", "."), ("commit", "repo"), ("log", "somewhere")] {
            let refused = parse(&[verb, word]).unwrap_err();
            assert!(refused.0.contains("the repository comes from -C <path>"), "{verb}: {refused}");
            assert!(!refused.0.contains("unknown option"), "{verb}: {refused}");
        }
        // An option is still reported as an option.
        let refused = parse(&["status", "--force"]).unwrap_err();
        assert!(refused.0.contains("unknown option '--force'"), "{refused}");
    }

    #[test]
    fn control_names_its_verbs_and_refuses_the_unbuilt_ones_by_name() {
        use ControlVerb::*;
        for (word, verb) in [
            ("version", Version),
            ("capabilities", Capabilities),
            ("list-repositories", ListRepositories),
            ("repo-snapshot", RepoSnapshot),
            ("jobs", Jobs),
            ("ui-snapshot", UiSnapshot),
        ] {
            assert_eq!(parse(&["control", word]).unwrap().command, Command::Control { verb });
        }
        // `-C` reaches repo-snapshot through the global options.
        let parsed = parse(&["-C", "repo", "control", "repo-snapshot"]).unwrap();
        assert_eq!(parsed.directory.as_deref(), Some(std::path::Path::new("repo")));
        assert_eq!(parsed.command, Command::Control { verb: RepoSnapshot });
        // A verb PRD 13 names and this build does not answer is named as
        // not-in-this-build, not as a typo.
        let refused = parse(&["control", "cancel-job", "abc"]).unwrap_err();
        assert!(refused.0.contains("not in this build"), "{refused}");
        let refused = parse(&["control", "plan-action", "merge", "main"]).unwrap_err();
        assert!(refused.0.contains("not in this build"), "{refused}");
        let refused = parse(&["control", "frobnicate"]).unwrap_err();
        assert!(refused.0.contains("not a control verb"), "{refused}");
        let refused = parse(&["control", "plan-action", "frobnicate", "x"]).unwrap_err();
        assert!(refused.0.contains("not a plan-action verb"), "{refused}");
        assert!(parse(&["control"]).is_err(), "control needs a verb");
        assert!(parse(&["control", "version", "extra"]).is_err(), "an observe verb takes no argument");
    }

    #[test]
    fn plan_action_takes_the_four_window_writes_and_no_raw_git() {
        let parsed = parse(&["-C", "repo", "control", "plan-action", "stage", "--", "a.txt", "-dash.txt"]).unwrap();
        assert_eq!(parsed.command, Command::Control {
            verb: ControlVerb::PlanAction { action: PlanAction::Stage { paths: vec!["a.txt".into(), "-dash.txt".into()] } },
        });
        assert_eq!(parse(&["control", "plan-action", "unstage", "b.txt"]).unwrap().command, Command::Control {
            verb: ControlVerb::PlanAction { action: PlanAction::Unstage { paths: vec!["b.txt".into()] } },
        });
        assert_eq!(parse(&["control", "plan-action", "create-branch", "feature/x"]).unwrap().command, Command::Control {
            verb: ControlVerb::PlanAction { action: PlanAction::CreateBranch { name: "feature/x".into() } },
        });
        assert_eq!(parse(&["control", "plan-action", "switch-branch", "main"]).unwrap().command, Command::Control {
            verb: ControlVerb::PlanAction { action: PlanAction::SwitchBranch { name: "main".into() } },
        });
        assert_eq!(parse(&["control", "plan-action", "commit", "-m", "ship it"]).unwrap().command, Command::Control {
            verb: ControlVerb::PlanAction { action: PlanAction::Commit { text: "ship it".into() } },
        });
        // No raw Git argument list: an option is refused, not passed through,
        // and a path that looks like one needs `--`.
        assert!(parse(&["control", "plan-action", "stage", "-m"]).is_err(), "an option is not a path");
        assert!(parse(&["control", "plan-action", "stage"]).is_err(), "stage needs a path");
        assert!(parse(&["control", "plan-action", "create-branch"]).is_err(), "create-branch needs a name");
        assert!(parse(&["control", "plan-action", "create-branch", "a", "b"]).is_err(), "one name only");
        // A message of several words is one operand: `-m` takes the next word
        // whole, whatever it looks like.
        assert_eq!(parse(&["control", "plan-action", "commit", "-m", "ship it now"]).unwrap().command, Command::Control {
            verb: ControlVerb::PlanAction { action: PlanAction::Commit { text: "ship it now".into() } },
        });
        assert_eq!(parse(&["control", "plan-action", "create-tag", "-m", "a release", "v2"]).unwrap().command, Command::Control {
            verb: ControlVerb::PlanAction { action: PlanAction::CreateTag { name: "v2".into(), message: Some("a release".into()) } },
        });
        assert_eq!(parse(&["control", "plan-action", "create-tag", "v1"]).unwrap().command, Command::Control {
            verb: ControlVerb::PlanAction { action: PlanAction::CreateTag { name: "v1".into(), message: None } },
        });
        assert_eq!(parse(&["control", "plan-action", "delete-tag", "v1"]).unwrap().command, Command::Control {
            verb: ControlVerb::PlanAction { action: PlanAction::DeleteTag { name: "v1".into() } },
        });
        assert!(parse(&["control", "plan-action", "commit"]).is_err(), "commit needs -m: another process executes the plan");
        assert!(parse(&["control", "plan-action", "commit", "-m"]).is_err(), "-m needs a message");
        assert!(parse(&["control", "plan-action", "commit", "-m", "a", "-m", "b"]).is_err(), "one message");
        // The Git-shaped spellings of the same writes are not accepted here:
        // `control` speaks the product's verbs, not Git's.
        assert!(parse(&["control", "plan-action", "switch", "-c", "x"]).is_err());
        assert!(parse(&["control", "plan-action", "add", "."]).is_err());
    }

    #[test]
    fn execute_plan_and_wait_job_take_one_id() {
        let id = || std::ffi::OsString::from("0123456789abcdef0123456789abcdef");
        assert_eq!(parse(&["control", "execute-plan", "0123456789abcdef0123456789abcdef"]).unwrap().command, Command::Control {
            verb: ControlVerb::ExecutePlan { id: id(), confirm_destructive: false },
        });
        assert_eq!(parse(&["control", "execute-plan", "--confirm-destructive", "0123456789abcdef0123456789abcdef"]).unwrap().command, Command::Control {
            verb: ControlVerb::ExecutePlan { id: id(), confirm_destructive: true },
        });
        assert_eq!(parse(&["control", "wait-job", "0123456789abcdef0123456789abcdef", "--timeout", "5"]).unwrap().command, Command::Control {
            verb: ControlVerb::WaitJob { id: id(), timeout: 5 },
        });
        assert!(parse(&["control", "execute-plan"]).is_err(), "execute-plan needs an id");
        assert!(parse(&["control", "execute-plan", "a", "b"]).is_err(), "one id only");
        assert!(parse(&["control", "wait-job", "a", "--timeout"]).is_err(), "--timeout needs a value");
        assert!(parse(&["control", "wait-job", "a", "--timeout", "0"]).is_err(), "a timeout is positive");
        assert!(parse(&["control", "wait-job", "a", "--timeout", "9999"]).is_err(), "and bounded to an hour");
    }

    #[test]
    fn version_is_a_command_and_a_flag() {
        assert_eq!(parse(&["--version"]).unwrap().command, Command::Version);
        assert_eq!(parse(&["-V"]).unwrap().command, Command::Version);
        assert_eq!(parse(&["version"]).unwrap().command, Command::Version);
        assert!(parse(&["--version", "status"]).is_err());
        assert!(parse(&[]).is_err(), "no command is a usage error, not the GUI");
    }

    #[test]
    fn options_may_sit_before_their_operands_only() {
        // `git` reads options anywhere before `--`; SrcMgr does the same for the
        // verbs that have both options and operands.
        assert_eq!(parse(&["diff", "--staged", "--", "a.txt"]).unwrap().command, Command::Diff { staged: true, path: "a.txt".into() });
        assert_eq!(parse(&["diff", "a.txt", "--staged"]).unwrap().command, Command::Diff { staged: true, path: "a.txt".into() });
        assert_eq!(parse(&["hunk", "list", "a.txt", "--staged"]).unwrap().command, Command::Hunk { action: HunkAction::List { staged: true, path: "a.txt".into() } });
    }
}
