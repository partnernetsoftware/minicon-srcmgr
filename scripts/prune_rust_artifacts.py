"""Remove build artifacts that no cargo unit names any more. Read-only by default.

Cargo never deletes an artifact whose unit changed. A new feature flag, a new
dependency version or a different `cargo` invocation (`-p` against
`--workspace`, `check` against `build`, one package against another, because
each resolves its own feature set) gives a unit a new hash, and the file under
the old hash stays in `target/<profile>/deps` for the life of the directory.
Over a few days this is most of `target`.

Cargo is the only authority on what is current, so the live set is what cargo
itself names, for every invocation shape this repository uses. Four facts were
measured before this script was written and each one shapes it:

1. `filenames` names the **uplifted** copy (`target/debug/libx.rlib`), not the
   body under `deps/`. The two are one file: same inode, link count 2. A
   `deps/` body is live when a named path shares its file identity.
2. `.rmeta`, `.d`, `.pdb` and the `build/<pkg>-<hash>` directories are not
   uplifted. They are live when a named path carries the same `<hash>`, the
   unit's metadata hash, which the whole family shares.
3. `build-script-executed` has no `filenames`; it names `out_dir`. The
   script's own artifact sits in a **second** `build/` directory under another
   hash, named only by a `compiler-artifact` path with a `build` segment.
4. A shape that is not asked about looks like an orphan. The first runs of
   this script left `clippy` with 41 units to rebuild, `check` with 37, and
   two `test -p` shapes with 4 each. So the shapes are read from the
   workflows and scripts, not typed from memory, and `--verify` rebuilds
   every one of them.

Shapes are normalised, because these were measured to name the same units:
`test X --no-run` equals `build X --tests --all-targets`; a test-name filter
and `--no-fail-fast` change nothing that is compiled; `--locked` does not
either. `--` and what follows is for the compiler or the test runner, and
`-D warnings` does not change a unit's hash.

What is deliberately not touched:

- `incremental/`: there is no reliable way to tell a live session directory
  from a dead one. `invoked.timestamp` and the directory mtime do not change
  on a cached build (measured), so age means "when compiled", not "when last
  used". `cargo clean --profile dev` is the honest tool there, and `--reclaim`
  uses it only above `--incremental-limit`.
- `.fingerprint/`: small, and cargo reads it to decide what is fresh.
- files with no hash in their name (`deps/minicon_srcmgr.exe`): final
  products, small next to the libraries.
- the cargo home registry: shared by every project, and cargo's own GC (a
  build in 1.88 or newer records last use and sweeps) owns it.

Usage:
  python scripts/prune_rust_artifacts.py             # report only
  python scripts/prune_rust_artifacts.py --delete    # remove orphans, then verify
  python scripts/prune_rust_artifacts.py --delete --reclaim
                                                    # also `cargo clean --profile dev`
                                                    # when incremental/ is over the limit

`--reclaim` costs a full debug rebuild afterwards. Take it when the tree is
about to be idle, not in the middle of a test loop.

`--delete` always verifies: after the prune every shape is built again and
the script fails if cargo recompiles one unit. That is the proof that nothing
live was taken, and it is not optional, because the report alone was wrong
three times before the fourth shape fact above was found.
"""
import argparse
import glob
import io
import json
import os
import re
import shutil
import subprocess
import sys

GIB = 2**30
MIB = 2**20

DEFAULT_INCREMENTAL_LIMIT_GIB = 2.0

# `-<16 hex>` before the extension: the unit hash cargo gives a file family.
HASH_SUFFIX = re.compile(r"-([0-9a-f]{16})(\.[^.]+)?$")

# A `cargo` line in a workflow or a script: `run:` or a list literal in front.
CARGO_LINE = re.compile(r"cargo\s+(?:build|test|check|clippy|bench)\b[^\n\"']*")

# What does not change which units are compiled.
RUN_TIME_OPTIONS = {"--no-fail-fast", "--locked", "--no-run"}
SUBCOMMANDS = {"build", "test", "check", "clippy", "bench"}

# Shapes a developer types that no workflow or script contains. Add to this
# list when one is found; `--verify` will say so before any damage is silent.
DEVELOPER_SHAPES = [
    "cargo build --workspace",
    "cargo build --workspace --tests --all-targets",
    "cargo build --workspace --release",
    "cargo check --workspace --all-targets",
    "cargo clippy --workspace --all-targets",
]


def norm(path):
    return os.path.normcase(os.path.normpath(path))


def identity(path):
    """(device, inode, size): the same on every hard link of one file."""
    stat = os.stat(path)
    return (stat.st_dev, stat.st_ino, stat.st_size)


def unit_hash(name):
    match = HASH_SUFFIX.search(name)
    return match.group(1) if match else None


# Options whose next word is a value and not a test filter.
VALUE_OPTIONS = {"-p", "--package", "--bin", "--test", "--bench", "--example",
                 "--profile", "--target", "--features", "--target-dir", "--manifest-path"}


def normalise(line):
    """A `cargo` invocation reduced to what decides the units it compiles.

    Kept: the subcommand, every option, and the value after an option that
    takes one. Dropped: `--` and all that follows, the run-time options, and
    a bare word that is not a value, which in these subcommands is a test
    filter. `test` and `build` are not interchangeable here on purpose: `test`
    without `--no-run` does compile first, which is all this script needs.
    """
    shape = []
    expecting_value = False
    for word in line.split():
        if expecting_value:
            shape.append(word)
            expecting_value = False
            continue
        if word == "--":
            break
        if word == "--message-format":
            expecting_value = True
            continue
        if word in RUN_TIME_OPTIONS:
            continue
        if word.startswith("-"):
            shape.append(word)
            expecting_value = word in VALUE_OPTIONS
            continue
        if len(shape) < 2:
            # `cargo` and the subcommand are the only bare words that are not a filter.
            shape.append(word)
    # Compiling is all this script needs from `test`; running the suite is
    # slow and needs a fixture Git. Measured: `test X --no-run` and
    # `build X --tests --all-targets` name the same units.
    if len(shape) > 1 and shape[1] == "test":
        shape.append("--no-run")
    return shape


def shapes_from_repository(root):
    """Every `cargo` line in the workflows and scripts, normalised, deduplicated."""
    found = []
    patterns = [os.path.join(root, ".github", "workflows", "*.yml"), os.path.join(root, "scripts", "*.py")]
    for pattern in patterns:
        for path in sorted(glob.glob(pattern)):
            if os.path.normcase(os.path.abspath(__file__)) == os.path.normcase(os.path.abspath(path)):
                continue
            with io.open(path, encoding="utf-8", errors="replace") as handle:
                for line in handle:
                    for match in CARGO_LINE.finditer(line):
                        shape = normalise(match.group(0).strip())
                        if len(shape) > 1 and shape[1] in SUBCOMMANDS and shape not in found:
                            found.append(shape)
    for line in DEVELOPER_SHAPES:
        shape = normalise(line)
        if shape not in found:
            found.append(shape)
    return found


def index_deps(target):
    """file identity -> unit hash, for every hashed file under <profile>/deps.

    Built once before asking cargo, so a named uplifted path can be resolved
    to the hash of the body it is hard-linked to.
    """
    index = {}
    for profile in ("debug", "release"):
        base = os.path.join(target, profile, "deps")
        if not os.path.isdir(base):
            continue
        for entry in os.listdir(base):
            suffix = unit_hash(entry)
            if not suffix:
                continue
            try:
                index[identity(os.path.join(base, entry))] = suffix
            except OSError:
                continue
    return index


def ask(shape, root):
    run = subprocess.run(shape + ["--message-format=json"], cwd=root,
                         capture_output=True, text=True, encoding="utf-8", errors="replace")
    messages = []
    for line in run.stdout.splitlines():
        try:
            messages.append(json.loads(line))
        except ValueError:
            pass
    return run, messages


def live_set(root, index, shapes):
    """What cargo names for the current builds: file identities and unit hashes."""
    identities, hashes = set(), set()
    for shape in shapes:
        run, messages = ask(shape, root)
        if run.returncode not in (0, 101) or not messages:
            sys.exit("cargo failed for `%s` (exit %d):\n%s" % (" ".join(shape[1:]), run.returncode, run.stderr[-600:]))
        for message in messages:
            if message.get("reason") == "build-script-executed":
                out_dir = message.get("out_dir")
                if out_dir:
                    hashes.add(unit_hash(os.path.basename(os.path.dirname(norm(out_dir)))) or "")
                continue
            if message.get("reason") != "compiler-artifact":
                continue
            for name in message.get("filenames", []):
                name = norm(name)
                segments = name.split(os.sep)
                if "build" in segments:
                    hashes.add(unit_hash(segments[segments.index("build") + 1]) or "")
                try:
                    found = identity(name)
                except OSError:
                    continue
                identities.add(found)
                hashes.add(index.get(found) or unit_hash(os.path.basename(name)) or "")
    hashes.discard("")
    return identities, hashes


def tree_size(path):
    if os.path.isfile(path):
        return os.path.getsize(path)
    return sum(os.path.getsize(os.path.join(directory, name))
               for directory, _, names in os.walk(path) for name in names)


def orphans(target, identities, hashes):
    """Entries under <profile>/{deps,build} that no live unit owns.

    Only entries whose name carries a unit hash are candidates; see the
    module docstring for what is left alone.
    """
    found = []
    for profile in ("debug", "release"):
        for part in ("deps", "build"):
            base = os.path.join(target, profile, part)
            if not os.path.isdir(base):
                continue
            for entry in os.listdir(base):
                if unit_hash(entry) in hashes or unit_hash(entry) is None:
                    continue
                full = os.path.join(base, entry)
                try:
                    if not os.path.isdir(full) and identity(full) in identities:
                        continue
                except OSError:
                    continue
                found.append((full, tree_size(full)))
    return found


def rebuilt_units(root, shapes):
    """Shapes for which cargo recompiled at least one unit on a fresh ask."""
    stale = []
    for shape in shapes:
        run, messages = ask(shape, root)
        if run.returncode not in (0, 101) or not messages:
            stale.append("%s (exit %d)" % (" ".join(shape[1:]), run.returncode))
            continue
        names = [message.get("target", {}).get("name") for message in messages
                 if message.get("reason") in ("compiler-artifact", "build-script-executed")
                 and not message.get("fresh", True)]
        if names:
            stale.append("%s recompiled %s" % (" ".join(shape[1:]), ", ".join(str(n) for n in names[:4])))
    return stale


def main():
    parser = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    parser.add_argument("--root", default=os.path.dirname(os.path.dirname(os.path.abspath(__file__))))
    parser.add_argument("--delete", action="store_true", help="remove the orphans, then verify every shape")
    parser.add_argument("--reclaim", action="store_true",
                        help="also run `cargo clean --profile dev` when incremental/ is over the limit")
    parser.add_argument("--incremental-limit", type=float, default=DEFAULT_INCREMENTAL_LIMIT_GIB,
                        help="GiB of debug/incremental above which --reclaim cleans the dev profile")
    arguments = parser.parse_args()
    root = norm(arguments.root)
    target = os.path.join(root, "target")
    if not os.path.isdir(target):
        print("no target directory under %s; nothing to do" % root)
        return 0

    shapes = shapes_from_repository(root)
    print("%d invocation shapes: %d from workflows and scripts, the rest developer shapes" % (
        len(shapes), len(shapes) - len([s for s in (normalise(l) for l in DEVELOPER_SHAPES)])))

    index = index_deps(target)
    identities, hashes = live_set(root, index, shapes)
    found = orphans(target, identities, hashes)
    total = sum(size for _, size in found)
    print("cargo named %d file identities and %d unit hashes" % (len(identities), len(hashes)))
    print("orphans under deps/ and build/: %d, %.2f GiB" % (len(found), total / GIB))
    for path, size in sorted(found, key=lambda item: -item[1])[:8]:
        print("   %7.1f MiB  %s" % (size / MIB, os.path.relpath(path, target)))

    if arguments.delete and found:
        removed = 0
        for path, size in found:
            try:
                if os.path.isdir(path):
                    shutil.rmtree(path)
                else:
                    os.remove(path)
                removed += size
            except OSError as error:
                print("   could not remove %s: %s" % (os.path.relpath(path, target), error))
        print("removed %.2f GiB" % (removed / GIB))

    if arguments.delete:
        stale = rebuilt_units(root, shapes)
        if stale:
            print("VERIFY FAILED, cargo recompiled after the prune:")
            for line in stale:
                print("   " + line)
            return 1
        print("verify: every shape is fresh, nothing live was taken")

    incremental = os.path.join(target, "debug", "incremental")
    size = tree_size(incremental) if os.path.isdir(incremental) else 0
    print("debug/incremental: %.2f GiB (limit for --reclaim: %.1f)" % (size / GIB, arguments.incremental_limit))
    if arguments.reclaim and size > arguments.incremental_limit * GIB:
        run = subprocess.run(["cargo", "clean", "--profile", "dev"], cwd=root, capture_output=True, text=True)
        if run.returncode != 0:
            sys.exit("cargo clean failed (%d): %s" % (run.returncode, run.stderr[-400:]))
        print("ran `cargo clean --profile dev`: the next debug build is a full one")
    return 0


if __name__ == "__main__":
    sys.exit(main())
