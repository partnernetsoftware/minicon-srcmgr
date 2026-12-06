# 0.2.5 seeing the window: `control ui-snapshot` and the interactive loop

Status: `[-]` in progress. The workspace version is **0.2.2**.

## Why this version exists

Decision 2026-12-02 (the owner, three points taken as one): the product is to
be driven through computer use rather than looked at; the command line gains a
way to read the interface; and the interface is then improved a little at a
time, in a minimalist and practical spirit. The first two are what make the
third possible, so this version builds the loop and the next ones use it.

The loop was measured before it was planned. `minicon-harness` (0.0.20+,
`screen` over stdio) sees the SrcMgr window, its rectangle and its handle, and
can click and type into it. It cannot see **inside**: the window is a
self-drawn pixel surface, so the Win32 control scan reports
`count=0 ... self-drawn UIs report none`, and the MSAA scan reports exactly
one node, the window itself, `role=client`. An agent operating it is therefore
working blind: it can press `C` but cannot learn whether the conflict centre
opened.

SrcMgr already holds the answer. Every frame `window::accessibility::build`
produces a `PublishedTree` — nodes with a role, a name, text, a rectangle and
the editable, clickable and focused flags — for the native accessibility
publisher. It only has no exit that an agent can reach.

## Product outcome

**A developer, or an agent, asks the running window what it is showing and
gets the same tree the accessibility stack gets, then acts and asks again.**

```text
0.2.5 · the window answers
├── A. Transport
│   ├── the gui process listens on a current-user-only local endpoint
│   ├── a request wakes the UI thread; the answer is built on the UI thread
│   └── nothing is written to a repository through this channel
├── B. `control ui-snapshot`
│   ├── the tree as one JSON document, schema minicon-srcmgr.control/1
│   ├── node: id, parent, role, name, text, bounds, flags
│   └── a stale or absent gui is a named refusal, never an empty tree
└── C. The loop, written down
    ├── observe → act (harness) → ui-snapshot → decide
    ├── three skills under skills/ name the steps and the known limits
    └── each UI/UX change is proven by a before/after pair of snapshots
```

## Boundaries

**Must.** The endpoint is reachable by the current user only (the platform's
`ipc` feature: a named pipe with a current-user DACL and
`PIPE_REJECT_REMOTE_CLIENTS` on Windows, an owner-only socket elsewhere). A
request is answered from the UI thread, so the tree is exactly what was last
drawn. One request per connection, length-framed, capped at 1 MiB, with an
unknown verb refused before anything is read. `control ui-snapshot` exits
non-zero with a reason when no gui is listening.

**Not in 0.2.5.** Writing to the repository through this channel
(`plan-action` and `execute-plan` stay with [0.2.3](plan-0.2.3.md) and use the
command line, not the window). Semantic UI actions over IPC. Event streams.
A screenshot arm; the harness already captures the desktop. Any change to what
the window draws.

**Excluded.** A world-readable endpoint, a token in argv, a TCP listener, and a
tree that reports a state the window has not drawn yet.

## Review of the starting point

| Area | Actual state at 0.2.2 | Consequence for 0.2.5 |
|---|---|---|
| Semantic tree | `window::accessibility::build(workspace, surface, pending)` returns a `Scene { tree: PublishedTree, .. }` every frame | The JSON is a rendering of that tree; no second model |
| Wake path | The worker thread replies through a channel and calls `window.waker().wake()`; the UI thread drains it on `PixelWindowEvent::Wake` | The IPC thread uses the same path, so the answer is built on the UI thread |
| Transport | `minicon-platform` `ipc` feature: `NativeListener::bind`, `accept(timeout)`, `NativeStream: Read + Write`; used only by the platform's own tests | Reused as is; no pipe code in this product |
| `control` | Five observe verbs in `control.rs`, one schema string | `ui-snapshot` joins them and keeps the schema string |
| harness | `screen` sees geometry and can act; `act:focus` is refused by the window manager for a background process | The agent does not need focus to read a snapshot; it needs the user to bring the window forward once for pointer and key acts |
| Docs | PRD 13 plans the pipe transport and "read-only control enabled per profile" | The transport section becomes current; the per-profile enable is kept |

## Dependency graph

```text
U1 tree → JSON (pure, no transport)  ── unit-tested against a built Scene
      │
U2 listener thread + wake + answer on the UI thread
      │
U3 `control ui-snapshot` client
      │
U4 enablement: --control on `gui` (off by default), named refusal when off
      ↓
   release 0.2.5, then the UI/UX rounds use it
```

Merge points: U1 and U2 land together with a frame test that a snapshot equals
the tree the frame drew. U3 and U4 land together: a client with nothing to
talk to is not evidence.

## What must be true before the first line of code

- The snapshot is produced on the UI thread from the `Scene` the frame built;
  it is never assembled from a `Workspace` shared across threads.
- The endpoint exists only while `gui` runs with `--control`, and is removed
  when the window closes. A stale endpoint file is refused, not reused.
- The per-profile setting `control.read` is `off` unless set; `--control` on
  `gui` is the explicit opt-in for that run.
- A request over the bound, an unknown verb, or a second request on one
  connection is refused with a reason and nothing is read further.
- The JSON carries the schema string, the window's identity, its size in
  physical pixels, the DPI scale factor, and each node's rectangle in client
  physical pixels. The platform does not expose desktop coordinates and the
  product does not read them itself (PRD 02), so a caller pairs the identity
  with the window rectangle its own tool already reports, then maps
  `bounds / scale_factor` into it.

## Risks this plan accepts, and why

| Risk | Why it is accepted | What bounds it |
|---|---|---|
| A local endpoint is a new attack surface | It answers with what is already published to the accessibility stack | Current-user-only DACL, one request per connection, no write verb, off by default |
| The UI thread does work for a snapshot | A tree is a few hundred nodes and is already built each frame | One in-flight request; a second waits or is refused |
| A snapshot can lag the pixels by one frame | It is the tree of the last drawn frame | The generation is published with it |
| Focus cannot be taken by a background process | It is the OS's rule | Acts that need foreground say so; reading never does |

## Work packages

| Package | Deliverable | Minimum evidence |
|---|---|---|
| U1 · render | `Scene` to the control JSON document | Unit cases: a built Scene round-trips its nodes, roles and flags; an empty tree says so |
| U2 · serve | Listener on the platform IPC, wake, answer on the UI thread | A frame test: the snapshot equals the drawn tree; a refused oversized request; the endpoint is gone after close |
| U3 · ask | `control ui-snapshot [-C <path>]` | Fixture: a gui started with `--control` answers; with no gui the verb exits non-zero naming the endpoint |
| U4 · opt-in | `--control` on `gui`, `control.read` setting | Fixture: without `--control` nothing listens and the verb refuses by name |

## Invariants this increment must not weaken

- Nothing is written to a repository through the window's endpoint.
- The endpoint is current-user only and exists only for an opted-in run.
- A snapshot is the tree of a drawn frame, produced on the UI thread.
- An unknown verb or an oversized request is refused before anything is read.
- The native accessibility publisher keeps working unchanged; this is a second
  consumer of the same tree, not a replacement.

## Acceptance ledger

| Case | Required outcome | State |
|---|---|---|
| W1 · render | The document carries every node of the drawn tree with role, name, text, bounds and flags | `[v]` 2026-12-03, `cargo test -p srcmgr-ui snapshot::` 7 passed: node set equals `accessibility::build`'s by id/role/name/flags; text cut at a character boundary; request framing and refusals |
| W2 · serve | A request is answered on the UI thread with the drawn tree; the endpoint is gone after close | `[v]` 2026-12-03, live `gui --control`: the welcome frame answered 6 nodes with the drawn size 1024x641 and revision 2; after the window closed `control ui-snapshot` exits 1 |
| W3 · ask | `control ui-snapshot` prints one document when a gui listens and refuses by name otherwise | `[v]` 2026-12-03, release build: 6-node welcome document on stdout, exit 0; no window: `no window is answering ui-snapshot; start the window with: minicon-srcmgr gui --control`, exit 1 |
| W4 · opt-in | Without `--control` nothing listens; an oversized or unknown request is refused unread | `[v]` 2026-12-03, protocol probes over the Win32 pipe API: unknown verb (bare, with newline, empty) and invalid UTF-8 each refused by name and the window survives; a 5 MB declared length with no body refused from the prefix alone; `gui` without `--control` leaves no endpoint; a second `--control` window runs without one and the first keeps the endpoint; eight concurrent callers all answered |
| W5 · loop | A harness act followed by a snapshot shows the act's effect | `[v]` 2026-12-03: harness `observe` reported `hwnd=92150766 rect=182,182` and the snapshot carried the same `native_identity`; `act:click` on the Tools button (`verdict=performed`) moved the snapshot from 34 nodes at revision 4 to the Tools form at revision 6 |

## Selected verification and stopping

Cheapest oracle first: unit cases on the rendering, then a frame test with a
built `Scene`, then one real `gui` process driven by `--control` and asked by
the verb. The last case runs the harness against the live window and compares
two snapshots. Run with `SRCMGR_TEST_GIT`,
`cargo clippy --workspace --all-targets` and `python scripts/check_docs.py`.

## Round protocol

Same three artefacts as 0.2.2 and 0.2.3: the ledger row rewritten with the
evidence it has, an execution record entry, and
[the memory palace](../prd/prd_mempalace.md) updated with any fact that would
otherwise be re-learned.

## Qualification path and exit criteria

C6 and C7 are inherited with their runbooks unchanged. 0.2.5 closes in one of
the same three ways; if the courts still cannot run, it publishes as
`0.2.5-beta` naming them.

## How the UI/UX rounds use this

The owner's direction for the interface is a minimalist, practical one: improve
it a little at a time, with product judgement, and do not make it complicated.
A round is: take a snapshot of the surface in question, name one thing a user
would stumble on, change that one thing, take the snapshot again, and show the
pair. A round that cannot show a difference in the tree, or that adds a control
without removing a reason for it, is not a round.

### Round 1 · 2026-12-07 · the verbatim prefix

The thing to stumble on: the repository tab and the window title read
`Repository \\?\D:\dev\...`. A reader takes it for a broken path, and an agent
matching a tab against a path it was given cannot.

The cause was one rule in two places, and both wrong in a different way. The
window's tree used `NativePath::display_label`, which escaped control
characters but kept the prefix Rust's `canonicalize` adds. The command line
had its own `display_path`, which tried to strip the prefix and stripped
`\?\` where the prefix is `\\?\`, so it had never removed anything. The fix
is one rule in one place: `display_label` drops the prefix (both the disk and
the `UNC` form) and escapes as before, and `display_path` now calls it. The
stored path is untouched, because Git and external applications are given the
canonical spelling (PRD 11 binds identity, not labels).

| | before (commit 8acb6c6, 2026-12-03) | after (this commit, 2026-12-07) |
|---|---|---|
| frame name | `MiniCon SrcMgr - minicon-srcmgr \| \\?\D:\dev\partnernetsoftware\minicon-srcmgr` | `MiniCon SrcMgr - minicon-srcmgr \| D:\dev\partnernetsoftware\minicon-srcmgr` |
| repository tab | `Repository \\?\D:\dev\partnernetsoftware\minicon-srcmgr` | `Repository D:\dev\partnernetsoftware\minicon-srcmgr` |
| names and texts carrying the prefix | 2 | 0 |
| `trust grant` on the command line | `trusted \\?\D:\...\ .git` | `trusted D:\dev\partnernetsoftware\minicon-srcmgr\.git` |

Both snapshots were taken with the same command against the same repository
on the development machine. The node count differs (34 against 30) because
the working tree had fewer changed files on the second day, not because of
this round.

Evidence: `srcmgr-domain` 6 unit cases including the four prefix forms
(disk, UNC, prefix in the middle of a name, no prefix); `srcmgr-cli` and
`srcmgr-domain` together 21 suites, 190 passed, with the existing
`control.rs` case that asserts the prefix is absent; `srcmgr-ui` 159 passed;
clippy clean. The one deliberate second copy, the test oracle in `tools.rs`
that must not call the production helper, was left alone.

## Execution record

### 2026-12-03 · U1 render

Seven unit cases under `crates/srcmgr-ui/src/window/snapshot.rs`. The document is
rendered from the `Scene` that `accessibility::build` returns, so there is one
model of the interface and two consumers, the native publisher and the
snapshot.

What the cases pin:

- the top-level key set and order: `schema, surface, native_identity, revision,
  context, nodes`, and the surface carries the frame's physical size and the
  DPI scale;
- the node set equals the accessibility tree's by id, role, name, clickable and
  editable — nothing added, nothing dropped;
- a form takes the context and its field is `editable`;
- a long text is cut at a character boundary and ends with an ellipsis;
- a request is the bare verb; a newline, an empty body, another verb or invalid
  UTF-8 is refused by name, and a length over the cap is refused before the body;
- an answer is length-framed, the length counts the document and a welcome tree
  fits the cap;
- the render takes `&Workspace` and cannot write.

Mistakes of mine, each caught by the compiler or a first run: a `JsonValue`
destructured as an array when the value was an object (fixed with a `field`
helper that reads one key); `panic!` with `Display` on a `JsonValue` that
implements only `Debug`; `f64` has no `Into<JsonValue>` (the platform's
`json::decimal` is the way in); and a helper called on a value that was
already the field (the test asked for `surface` inside `surface`).

### 2026-12-03 · U2 serve, U3 ask, U4 opt-in

Transport. One connection carries one request. A request is `u32 LE` length
then the verb as UTF-8, capped at 64 bytes; an answer is `u32 LE` length then
the document, capped at 1 MiB. The listener thread (`srcmgr-control`) accepts
with a 200 ms timeout so it sees the stop flag, holds at most one stream, and
wakes the window; the UI thread answers from `Wake` with the surface the last
frame drew. The stream is read and written on the UI thread and nowhere else,
so the `Workspace` is never shared. `finish_server_response` is called before
the handle drops, because Windows discards a buffered reply when the server
closes first.

The endpoint is `\.\pipe\minicon-srcmgr.ui-control`: the platform's pipe
adapter allows only `[A-Za-z0-9._-]` after the prefix, and the name is fixed
because the adapter's first-instance rule is what refuses a second window.
The per-user DACL is the platform's; the product adds nothing to it.

The window identity. The platform's Windows pixel-window adapter does not
implement `native_identity` (the trait's default is `None`), which the first
live run showed as `"native_identity": null`. The product's own accessibility
attachment already finds and validates the window by title and process for
exactly this reason, so `Publisher::native_identity` now reports that value
and the snapshot prefers it. This stays inside the typed native extension;
no Win32 was added to the product.

What the live runs showed, in order:

- Welcome answered 6 nodes, size 1024x641, revision 2, and the identity once
  the attachment was asked.
- The protocol probes (a Python script over the Win32 pipe API, outside the
  repository) refused every malformed frame by name and left the window alive.
- A second `--control` window ran without an endpoint and did not take the
  first one's; the first kept answering with the same identity.
- `gui` without `--control` left no endpoint while its process was up.
- After close, the verb exits 1 with the flag named.
- Eight clients asked at once and all eight were answered, the slowest in
  0.28 s. This followed a fix: the first listener dropped a connection that
  arrived while another was in flight, so a concurrent caller saw a broken
  pipe. A caller now waits for its turn, up to six seconds, which is longer
  than the client's own five-second answer timeout so the client reports a
  timeout rather than a dropped connection.

### 2026-12-03 · W5 the loop, and what it found

The harness and the product met on the window handle: `observe` reported
`hwnd=92150766 rect=182,182 1040x680`, the snapshot carried the same
`native_identity`, and the client area is the window rectangle less its frame
(here 8 px each side and 31 px above). One `act:click` on the Tools button
returned `verdict=performed`, and the next snapshot was the Tools form at
revision 6 where the previous had 34 nodes at revision 4. The loop closes.

Two things the loop found on its first use, both real and both out of this
version's scope (any change to what the window draws or publishes is excluded
above). They are the first candidates for the UI/UX rounds:

1. **A modal form collapses to one text node.** The Tools form is published as
   `role=text "Dialog content"` holding every drawn string, with the sentence
   "assistive field editing is unavailable in this view". The code says why:
   its field and action semantics are not connected yet, and an invented
   actionable control must not be advertised. That is honest, but to an agent
   the form is again unreadable: it can see the words `Save` and `Close` and
   cannot learn where they are or whether they are enabled. The round is to
   connect those forms the way Open and Create are connected.
2. **A `\?\` prefix leaks into a node name.** The repository tab is named
   `Repository \?\D:\...`. The CLI's `display_path` strips that prefix; the
   window's tree does not. One fix, one place.

### What this version does not prove

- No fixture test starts a real window: the live evidence above is a run on
  the development machine, recorded here, not a repeatable lane. A window
  needs a desktop session, and the court cells have none.
- The current-user DACL is the platform's and is covered by the platform's own
  tests; this product did not re-test a second user being refused.
- The snapshot is the tree of the last *drawn* frame. A request that arrives
  between an input event and its redraw is answered after the redraw, because
  both run on the UI thread in order; this was reasoned, not measured.
- One unexplained failure, kept rather than erased: in the first full
  `cargo test --workspace` run of this round,
  `slice::branch_create_and_switch_update_the_status_heading` panicked with
  `Git exited with status -1` (a launch failure, not a Git verdict). That
  test touches neither the window nor the endpoint. Rerun alone it passed
  12/12. The machine was at 96 percent on one disk and 100 percent on the
  other at the time, which is consistent with a launch failure but does not
  prove it. If it recurs, classify it before the release.
