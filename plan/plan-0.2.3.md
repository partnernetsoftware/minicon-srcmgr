# 0.2.3 the control surface

Status: `[-]` in progress. The observe verbs and the plan → execute → wait
chain for `stage`, `unstage`, `create-branch`, `switch-branch`, `commit`,
`create-tag` and `delete-tag` are built and verified, and the destructive
class is proven on a real destructive verb. Not started: `cancel-job`, and
`merge`, `rebase`, `checkout`, cherry-pick, revert, reset and amend through a
plan, each of which waits for its verb. The workspace version is **0.2.2**.

## Why this version exists

Decision 2026-11-28: beside the Git-compatible command line, the product adds
its own management interface. [PRD 13](../prd/PRD_13_state_control.md#control-surface)
planned `minicon-srcmgr control <verb>` for M1/M2 and nothing implemented it.
This version delivers it as a local command-line surface: one JSON schema, the
same operation gate as the window, and no listener. It follows
[0.2.2](plan-0.2.2.md) so that its option parsing and trust lookup are written
once.

## Product outcome

**An automation inspects repository state and performs the same reviewed writes
as the window, and can never reach Git around the gate.**

```text
0.2.3 · observe and act through one gate
├── A. Observe (no grant beyond trust)
│   ├── version, capabilities
│   ├── list-repositories, repo-snapshot, jobs
│   └── one JSON document per verb, schema minicon-srcmgr.control/1
├── B. Act (the window's own writes)
│   ├── plan-action: id, repo, trust fingerprint, generation, effects, risk, 60 s
│   ├── execute-plan: consumes the plan, starts a journaled job
│   └── wait-job: final state and observed outcome, or timeout
└── C. Authority
    ├── stale plan (fingerprint or generation changed) refused without a write
    ├── replayed id fails; another instance's plans are invalid
    └── destructive risk needs control.destructive=allow AND --confirm-destructive
```

## Boundaries

**Must.** Every verb in the PRD 13 table; the schema string on every document;
plans bound to trust fingerprint and generation; one-use plans; jobs in the
profile store with a bounded ring; a refused plan leaves the repository
byte-identical; unknown verbs and invalid enums refused before Git runs.

**Not in 0.2.3.** The named-pipe/socket transport, event streams, semantic UI
actions and `cancel-job`; these stay in PRD 13's transport section for a later
milestone. A generic API token. Any raw Git argument list.

**Excluded.** A plan that survives a repository change; success reported for an
unknown result; a destructive write enabled by default.

## Review of the starting point

| Area | Actual state at 0.2.2 | Consequence for 0.2.3 |
|---|---|---|
| Writes | Each is a `srcmgr-git` function behind a preview in the window backend | `plan-action` calls the same preview functions; `execute-plan` the same apply |
| Job record | A one-line file in `.git/srcmgr-job`, written before and cleared after | Reused as-is; `control` adds the profile-side job document |
| Tickets | Random 128-bit, one use, expiring, bound to what was shown | Plans use the same generator and the same binding discipline |
| Store | SQLite profile with a settings namespace | Plans and jobs go under `control.*.v1.<id>` |
| JSON | `minicon_core::json` with `to_vec_pretty` | The control documents use it; schema version is a field, not a path |

## Dependency graph

```text
S1 observe: version, capabilities, list-repositories, repo-snapshot, jobs
      │
S2 plan-action for the existing write verbs (preview functions, no new write path)
      │
S3 execute-plan + wait-job (one-use, stale, instance-bound, journaled)
      │
S4 destructive class and control.destructive
      ↓
   release 0.2.3 (courts inherited)
```

Merge points: S1 is one commit and is useful alone. S2 and S3 land together for
each verb group, because a plan nobody can execute is a drawn form that cannot
take keys.

## What must be true before the first line of code

- `plan-action` never writes and `execute-plan` never previews: the effects a
  plan lists are the ones its apply performs.
- The plan id is 128 bits from the platform entropy source, and the stored plan
  holds the repo, the trust fingerprint and the generation it was made under.
- `execute-plan` reads the repository again and refuses on any difference before
  the job record is written.
- A job's document records the observed outcome read from Git, never an
  assumption from an exit code.
- `control.destructive` is absent or `refuse` by default; setting it to `allow`
  is a deliberate `config set`.

## Risks this plan accepts, and why

| Risk | Why it is accepted | What bounds it |
|---|---|---|
| Automation multiplies a mistake | The window already refuses the same mistake | The same gate, one-use plans, a stale check before the job record |
| A plan is swapped between creation and execution | Tickets solved this for the window | The id is unpredictable and the stored effects are compared, not trusted from argv |
| The JSON schema drifts | It is new | Schema string in every document; a fixture per verb pins the field set |
| Jobs accumulate | They are small | A bounded ring of 256 per profile |

## Work packages

| Package | Deliverable | Minimum evidence |
|---|---|---|
| S1 · observe | Five read verbs with the schema string | Fixture per verb asserting the field set; `repo-snapshot` refuses an untrusted repository |
| S2 · plan | `plan-action` for stage, unstage, commit, create-branch, switch-branch | Fixture: plan matches what the window preview shows for the same request |
| S3 · execute | `execute-plan`, `wait-job`; stale, replayed and foreign-instance refusals | Fixture: each refusal leaves HEAD and index byte-identical |
| S4 · destructive | Risk class and the `control.destructive` switch | Fixture: destructive plan refused by default, allowed only with both the setting and the flag |

## Invariants this increment must not weaken

- No path from `control` to Git that does not pass trust, the operation check
  and the job record.
- A plan is consumed on launch; an unknown result is reported as unknown.
- No credential, patch body or raw helper output in a plan or job document.
- No network listener, no background service, no world-readable token.

## Acceptance ledger

| Case | Required outcome | State |
|---|---|---|
| K1 · observe | Each read verb emits one document with the schema string and the pinned field set | `[v]` `crates/srcmgr-cli/tests/control.rs` pins the field set of `version`, `capabilities`, `list-repositories` and `repo-snapshot`, shows an unfinished merge with its unmerged path, and proves with a marker-writing Git that `repo-snapshot` refuses an untrusted repository before Git runs |
| K2 · plan | A plan lists exactly the effects its apply performs; nothing is written at plan time | `[v]` `crates/srcmgr-cli/tests/control.rs`: the plan document's field set is pinned (`schema, id, verb, worktree, trust_fingerprint, generation, effects, risk, created, expires`); HEAD, index and working file are byte-identical after `plan-action`; two plans for one request get different ids; a path the status does not know and a name Git refuses are refused at plan time |
| K3 · execute | Stale, replayed and foreign-instance plans are refused without a write; a job records the observed outcome | `[v]` the same file, for `stage`, `create-branch`, `switch-branch` and `commit`: `execute-plan` ends `observed` with the file staged, asserted with `git diff --cached`; a branch plan's outcome names the object id `git rev-parse` reports; a commit plan is journalled before Git runs, names the new commit, clears the draft and leaves no intent; a replayed id exits 1 and writes nothing; a plan made before a repository change is refused as stale, twice, and is not consumed; a commit whose draft was edited is launched, spent and `refused` with the draft kept; a plan under another profile is refused and intact under its own; revoked trust refuses before the plan is read; `wait-job` and `jobs` return the recorded state. `unknown` is reasoned, not exercised |
| K4 · destructive | A destructive plan needs the setting and the flag; default refuses | `[v]` `crates/srcmgr-cli/tests/control.rs`: `plan-action delete-tag` is planned with `risk: destructive`; `--confirm-destructive` alone is refused while `control.destructive` is unset and the tag stays; with the setting and without the flag it is refused again and the tag stays; with both the plan launches and the tag is gone as `git tag -l` reports. The refusals do not spend the plan, so the same id runs once allowed. `--confirm-destructive` on an ordinary plan is refused with the plan left intact; `config set` accepts only `refuse` or `allow` |
| K5 · gate | No `control` verb reaches repository Git on an untrusted repository | `[v]` Every `control` verb that touches a repository (`repo-snapshot`, `plan-action`, `execute-plan`) passes `open_trusted`; the marker-writing Git never runs for an untrusted repository in any of them |

## Selected verification and stopping

Cheapest oracle first: JSON field-set fixtures, then real-repository refusals
with byte comparison of HEAD and index, then one end-to-end plan/execute/wait
per verb group. Run with `SRCMGR_TEST_GIT`,
`cargo clippy --workspace --all-targets` and `python scripts/check_docs.py`.

## Round protocol

Same three artefacts as 0.2.0 and 0.2.1: the ledger row rewritten with the
evidence it has, an execution record entry, and
[the memory palace](../prd/prd_mempalace.md) updated with any fact that would
otherwise be re-learned.

## Qualification path and exit criteria

C6 and C7 are inherited with their runbooks unchanged. 0.2.3 closes in one of the
same three ways; if the courts still cannot run, it publishes as `0.2.3-beta`
naming them.

## Execution record

The first round built S1; the record follows.

### 2026-12-02 · observe first, through the same gate

- **Built.** `crates/srcmgr-cli/src/control.rs`: `version`, `capabilities`,
  `list-repositories`, `repo-snapshot` and `jobs`, each one JSON document with
  `"schema": "minicon-srcmgr.control/1"`. `repo-snapshot` reuses
  `open_trusted`, so it passes the same gate as `status`, and reports what the
  window shows: head, entries, the operation, whether writes are blocked, the
  unmerged paths and a job record left behind. `jobs` is empty and says so
  until S3 records one. The write verbs are refused by name as not in this
  build, not as typos.
- **Field names are static.** `minicon_core::json::object` takes
  `&'static str` keys, which is the right constraint for a schema a script
  depends on: a field that varies carries a varying value, never a varying key.
- **A capability statement was stale, and the new verb exposed it.**
  `capabilities` reported `push` as unsupported long after push shipped. No
  product code read `Capability::Push`; the new verb was its first consumer and
  reported it as fact. It now follows the Git floor like the others.
- **Evidence.** `cargo test -p srcmgr-cli --test control`: 8 passed. The
  negative is a Git that writes a marker when executed; the marker never
  appears for an untrusted repository.
- **Open.** S2 `plan-action`, S3 `execute-plan` and `wait-job`, S4 the
  destructive class. `jobs` records nothing yet.

### 2026-12-07 · plan, execute and wait for four writes

- **Built.** `control plan-action stage|unstage [--] <path>...` and
  `create-branch|switch-branch <name>`, `control execute-plan <id>` and
  `control wait-job <id> [--timeout <s>]`, in `crates/srcmgr-cli/src/plan.rs`
  (the record and its encoding) and `control_write.rs` (the verbs). Plans and
  jobs are rows in the schema-1 settings table under `control.plan.v1.<id>`
  and `control.job.v1.<id>`; the ring holds 256 jobs.
- **The same gate, the same functions.** A plan is the window's `Prepared`
  made durable. `plan-action` calls `open_trusted`, refuses an unfinished
  operation, and binds the plan to the trust fingerprint and to
  `confirmation::state`, the hash of HEAD, the entries and the index that the
  window's own confirmations compare. `execute-plan` re-reads all of it before
  a job record exists, and then runs the same `srcmgr_git` functions the
  window runs. Nothing was added in front of Git that the window does not also
  do.
- **The outcome is observed, not inferred.** After the apply the state hash
  is taken again. Changed after a success is `observed`. Unchanged after an
  error is `refused`. Anything else, including a success that changed nothing
  and an error followed by a change, is `unknown`, which no caller may read as
  success. This is the PRD 13 rule that an unknown result is never converted,
  done by reading the repository rather than by trusting an exit code.
- **One transaction spends the plan and records the job.**
  `consume_plan_as_job` deletes the plan and inserts the job in one SQLite
  transaction, so a spent plan always has a record and a record always
  corresponds to a plan that can never be replayed.
- **What "another instance" means for a command line.** PRD 13 says a plan
  from another instance is refused and that a process restart invalidates
  plans. Here every verb is its own process, so read literally no plan could
  ever be executed. The plan is therefore bound to a digest of the canonical
  profile root, which is the one thing that distinguishes two automation
  contexts on one machine: a plan made under one profile is not found under
  another. Its life is bounded by the sixty-second expiry instead of by a
  restart. PRD 13's owner text now says this.
- **A field the document was missing.** The first fixture run failed on the
  field set: the plan document had no `schema` key, because it was built
  directly and not through the envelope every other control document uses.
  The pinned field set caught it before a reader could.
- **`control.destructive` joins `config`.** The key accepts `refuse` or
  `allow` and nothing else; a misspelt value is refused and writes nothing.
  It is `unset` by default, and `--confirm-destructive` on an ordinary plan is
  itself refused, with the plan left intact.
- **Evidence.** `cargo test -p srcmgr-cli --test control`: 19 passed, eleven
  of them new. `cargo test --workspace` with the fixture Git: 45 suites, 497
  passed, 0 failed. `cargo clippy --workspace --all-targets`: clean. One
  manual round on a scratch repository read every document as a reader would.
- **Open.** `commit` is not planned: it carries the draft and the pending
  intent of PRD 13's commit journal and lands as its own group. No destructive
  verb exists in this build, so K4's positive case waits for
  [0.2.4](plan-0.2.4.md). `cancel-job` is refused by name. `unknown` is
  reasoned and not exercised: making a real Git fail after moving a ref is
  not something a fixture can do honestly.

### 2026-12-07 · commit through a plan

- **Built.** `control plan-action commit -m <message>`, executed by the same
  `execute-plan`. The message is required at plan time because another
  process runs the plan: there is no draft to fall back on. It becomes the
  repository's draft, which is where the window keeps it and where PRD 13
  requires the exact text to be before Git is launched.
- **The plan binds the message by digest, not by text.** `Binding` gained a
  `subject` field: a SHA-256 of the message for a commit, empty for every
  other action. The plan record still holds no content. At execution the
  draft's digest is compared with it; a draft edited since the plan is a
  different commit and is refused, with the edited draft kept. The fixture
  for this is a real sequence: the window lets the user keep typing.
- **The window's commit, with the plan in place of the in-memory review.**
  `StagedReview::read` and its three refusals at plan time; the pending
  intent journalled with the draft before Git runs; `review.commit`, whose
  `ReviewedCommit` already reads HEAD back and compares the tree and the
  parents, decides the outcome; an observed commit clears the intent and the
  draft, an unknown outcome leaves the intent, a refusal keeps the draft.
- **The exit code says which layer answered.** The first draft of the
  fixture asserted that a refused commit exits non-zero, and the run showed
  the product doing the more useful thing: the plan was launched and spent,
  so the verb exits zero and the document says `refused`. Non-zero is
  reserved for a plan that could not be launched at all, which was not
  consumed. A caller that reads only the exit code learns whether a write
  was attempted, never whether it succeeded. PRD 13 now says so.
- **Evidence.** `cargo test -p srcmgr-cli --test control`: 23 passed, four
  new; `cargo test -p srcmgr-cli --bin minicon-srcmgr plan::`: 8 passed.
  `cargo test --workspace` with the fixture Git: 45 suites, 503 passed, on
  the second run. The first run had one failure,
  `clone_m1::remote_changes_preview_first_and_apply_only_with_yes`, with
  `the remote name is not valid`; that test exercises `remote add`, which
  this round does not touch, and it passed alone and in the second full run.
  It is the second intermittent failure of this kind in a week (the first
  was a `status -1` launch failure), both under parallel suites and both on
  a machine near its disk limit. Kept here as unexplained, not erased.
- **Open.** Unchanged: the positive destructive case and `cancel-job`.
  `unknown` is still reasoned.
