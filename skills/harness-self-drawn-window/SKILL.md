---
name: harness-self-drawn-window
version: 1.0.0
description: Use this skill when driving a MiniCon self-drawn pixel window (no Win32 child controls) with minicon-harness `screen` over stdio — what the harness can and cannot see, how to write the stdio client, and how to aim an act.
---

# Driving a self-drawn window with minicon-harness

A MiniCon pixel window paints its own surface. It has no Win32 child controls,
so the usual "find the button, click it" path reports nothing. This skill is
what was measured, not what was assumed.

## What the harness sees

| Probe | Result on a self-drawn window | Consequence |
|---|---|---|
| `screen observe` | the window's `hwnd`, `pid`, `rect`, `class`, `title` | Enough to find it and to aim |
| Win32 control scan | `count=0 ... self-drawn UIs report none` | Cannot name a control |
| MSAA accessibility scan | exactly one node: the window, `role=client` | Cannot read the content |
| `act:click`, `act:type` | `verdict=performed`, `readback: pointer at x,y` | Can act |
| `act:focus` | refused by the window manager for a background process | Cannot bring it forward |

The rule: **the harness can act but cannot see inside.** Reading the interface
needs the product's own exit (`control ui-snapshot`, see the `ui-loop-snapshot`
skill). Do not spend turns trying to make the control scan work.

## The stdio client

`minicon-harness-mcp --root <dir> --allow-screen` speaks JSON-RPC on stdio.
Three things bite:

1. **The server never exits.** Never wait for EOF after a call. Read line by
   line and stop at the frame whose `id` is the one you sent.
2. **One `readline()` is not enough.** An `observe` answer is more than one
   line; read until the `id` matches.
3. **`act` needs `why`.** Without it: `refused: the 'why' argument is required`.
   One short line saying what the act is for.

Minimal shape (Python):

```python
proc = subprocess.Popen([SERVER, "--root", ROOT, "--allow-screen"],
                        stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True, encoding="utf-8")
send({"jsonrpc":"2.0","id":1,"method":"initialize","params":{...}}); proc.stdout.readline()
send({"jsonrpc":"2.0","method":"notifications/initialized"})
send({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"screen","arguments":{...}}})
while True:
    line = proc.stdout.readline()
    if json.loads(line).get("id") == 2: break
proc.stdin.close(); proc.wait(timeout=5)  # kill on timeout
```

Start the server per call. It is cheap and avoids stale `generation` state.

## Binary drift

The packaged release and a `target/release` build can differ in what they
report. One version printed nothing at all for an inaccessible window, which
looks like "no window" rather than "window with one node". Before concluding
that a probe is unsupported, run the newest build and look for an explicit
`nodes=1`-style count.

## Aiming an act

`observe` reports the **window** rectangle, including frame and title bar.
The product reports the **client** area. For one Win32 window measured at
DPI 1 the difference was 8 px left and right and 31 px above. Do not hardcode
that: compute it once as `window_rect.size - client_size` and check the two
sides are equal.

```
client_origin = (rect.x + (rect.w - client_w) // 2, rect.y + (rect.h - client_h - side))
screen_point  = client_origin + node.bounds.center
```

Divide by the DPI scale factor only if the product reports one other than 1;
`observe` prints `scale=` for the display.

## Focus

A background process cannot take the foreground. Pointer and key acts need
the window in front. Ask the user to bring it forward once; do not retry
`act:focus`. Reading a snapshot never needs focus.

## Checklist before blaming the product

- [ ] `observe` lists the window with the expected `hwnd`
- [ ] the snapshot's `native_identity` equals that `hwnd`
- [ ] the act's `verdict` is `performed`, not `refused`
- [ ] a snapshot was taken **after** the act, not before the redraw
- [ ] the newest harness build is the one running
