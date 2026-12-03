---
name: git-compat-measure-first
version: 1.0.0
description: Use this skill when writing or changing anything in this product that claims to behave like `git` — CLI parsing, option placement, exit codes, porcelain output — so the rule written is the one the real `git` follows.
---

# Measure `git` before writing a compatibility rule

Three of four rules "remembered" about `git` were wrong in one round. Each
one was written from impression, compiled, and failed against the real
binary. The cost of measuring is one command; the cost of a wrong rule is a
release with a migration table.

## The procedure

1. **Write the claim as a command.** Not "`-C` works after the subcommand"
   but `git status -C . ; echo $?`.
2. **Run it on a `git` at the product's floor or newer.** A 2.42 and a 2.47
   disagree on some points; the floor is what the product promises.
3. **Read the exit code and stderr, not just stdout.** Usage errors are 129,
   not 1 and not 2.
4. **Only then write the parser, the test and the migration table.** The test
   asserts what was measured, with the version in a comment.

## Rules that were measured, with the trap each one set

| Claim | Measured | The wrong memory |
|---|---|---|
| `-C <path>` placement | before the subcommand only; after it is `unknown switch` | "it is global, it goes anywhere" |
| `-C ""` | valid; changes nothing | "an empty path is an error" |
| `-C<path>` | the attached form is valid | — |
| `--` | ends options; every word after is an operand, order preserved | "sort operands first" |
| usage error exit | 129 | "1" |
| unknown option | refused by name | "falls through to the path" |
| `--porcelain=v2 -z` | no branch header without `--branch` | "the header is always first" |

Re-measure anything not in this table. Do not extend the table from memory.

## Pass-through beats re-encoding

If the product already runs the exact `git` command whose bytes a caller
wants, return that command's stdout. Rebuilding the format from an internal
model loses detail the model does not keep (a rename score, a second
operand). Passthrough is byte-compatible by construction.

## After a rename, run every caller

A rename is not done when it compiles. Grep for the **old verb literal** in
every script, workflow and probe, not just in Rust. One round shipped a tag
whose six CI cells all failed because four Python scripts still used the old
spelling and a grep had missed one behind `cargo run`.

- Search by literal: `grep -rn "setting get"` not `grep -rn setting`.
- Search workflows and scripts, not only `crates/`.
- Change calls one at a time with an exact expected count; a regex migration
  re-wrote argument lists into nested lists and had to be reverted.

## Pipeline values come from tools

A SHA written from memory in a release script will be wrong in the digits
nobody checks. Read it with `git rev-parse` at the point of use. The same for
versions, sizes and checksums: if a pipeline validates it, the value is
produced by a command, never typed.

## Smokes that "fail" are often the script

Three consecutive smoke "failures" were all the script: `-C` placed after
the verb, `> -- -dash.txt` read as a redirect, and a `cd` that moved the
working directory. Before concluding the product is wrong, run the one
failing command by hand in the directory the script was in.
