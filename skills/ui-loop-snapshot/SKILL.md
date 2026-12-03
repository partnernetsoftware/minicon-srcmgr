---
name: ui-loop-snapshot
version: 1.0.0
description: Use this skill when developing or testing the MiniCon SrcMgr window interactively — start it with `gui --control`, read the semantic tree with `control ui-snapshot`, act, read again, and prove a UI change with a before/after pair.
---

# The observe → act → snapshot loop

The window can be asked what it is showing. This is the loop every UI/UX
round in this product runs on.

## Start the window so it answers

```
minicon-srcmgr --profile <scratch> --git <git> -C <repo> gui --control
```

- `--control` is an opt-in. Without it no endpoint exists and the verb refuses
  by name. It is off by default for a reason: the endpoint is a surface.
- Global options come **before** `gui`, as in `git`. `-C` after `gui` is
  unknown.
- Use a scratch profile. It is a development aid, not a user session.
- Point `--git` at a Git that meets the product's floor. Otherwise the window
  opens and reports `status is unavailable: install` in its status node, and
  the tree is nearly empty.
- Trust the repository first (`-C <repo> trust grant`), or the window lands on
  a review form instead of the repository.

One endpoint per machine, fixed name. A second `--control` window runs
without one and says so in a notice; the first keeps it.

## Read

```
minicon-srcmgr control ui-snapshot
```

Exit 0 and one JSON document on stdout:

```
schema, surface{width,height,scale_factor}, native_identity, revision, context, nodes[]
node: id, parent, role, name, text, bounds{x,y,width,height},
      editable, clickable, focused, disabled
```

- `bounds` are in **client physical pixels**. Pair `native_identity` with the
  window list your desktop tool already has to place them on screen.
- `revision` rises once per drawn frame that changed the tree. Same revision
  means nothing moved; do not re-read for new information.
- Exit 1 with `no window is answering ui-snapshot` means no `--control`
  window, or the window is still starting. Wait and retry once.

Eight concurrent callers are fine; each is answered in turn.

## Act

Use a desktop tool for pointer and key acts (see `harness-self-drawn-window`).
Aim from a node's `bounds` centre.

## Read again and compare

Take the snapshot **after** the redraw. A sleep of a few hundred milliseconds
is enough on an idle window. Compare `revision`, `context` and the node set.
A change is proven only when the second document differs from the first.

## What a collapsed node means

A form that has not had its field and action semantics connected yet is
published as one `role=text "Dialog content"` node holding every drawn
string. If a snapshot shows that after your act, **the act worked** — the form
opened — but you cannot learn where its buttons are from the tree. Do not
invent coordinates from the text. Either drive it by its documented keys, or
make connecting that form the next round.

## A round

1. Snapshot the surface in question.
2. Name one thing a user would stumble on.
3. Change that one thing.
4. Snapshot again.
5. Show the pair. No difference in the tree is not a round.

## Traps measured the hard way

- The client's rectangle is the frame's; `surface` is the client's.
- A `\\?\` path prefix can leak into a node name. Strip it before matching.
- `text` is cut at 4096 bytes with a trailing `…`; do not match on the tail.
- The welcome surface has only a handful of nodes; a real repository has
  dozens. An empty tree usually means no repository, not a broken window.
