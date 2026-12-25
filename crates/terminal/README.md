# yukioshi-agent-terminal

Terminals for agents: a program runs in a real pseudo-terminal in the background. A user can
attach to it, leave it running, and come back later. The backend that started it may end or be
replaced; a new one finds the terminal again.

## Public functions

All in `src/lib.rs`. A `Holder` value says where the sockets live and which program runs a holder.

| Function | What it does |
|---|---|
| `open(&holder, &OpenSpec)` | Starts a program with arguments, folder, environment and size. Returns once it runs, or with the reason it did not start. |
| `list(&holder)` | Every terminal whose holder still answers, with pid, size and exit state. |
| `resize(&holder, id, size)` | Changes the size the program sees. |
| `close(&holder, id)` | Hangs up the program, kills it after 2 s, and removes the terminal once its exit is known. |
| `attach(&holder, id, AttachOptions { size, control })` | Attaches. `control: true` may type; a new typist takes over from the previous one. |
| `Attachment::split()` | Gives `AttachOutput::next_output()` (`Data`, `Lost`, `Exited`) and `AttachInput::send(bytes)`. Read and write from different threads. |
| `run_holder(dir, id)` | Runs one holder. Called by the holder binary `yukioshi-terminal-holder terminal-holder <dir> <id>`. |

Each attachment first gets the kept output (at most `TAIL_BYTES`, 1 MiB). `replay_len()` says how
many of its first bytes are that replay. Terminal replies to queries in the replay (for example a
cursor report) must not be sent back to the program.

## What we followed, and why

We followed **herdr-core** (Apache-2.0, `crates/herdr-core/src`), and took over: the holder
process that owns the pseudo-terminal, the 1 MiB output tail, the private folder and the
same-user check on the socket, and the pseudo-terminal code in `src/unix/pty.rs`, which is adapted
from `platform/unix.rs` with the attribution at the top of that file.

We read **OpenCode 2.6.7** `packages/process-daemon` and `packages/core/src/persistent-pty` and did
not follow it. Reasons:

- Its daemon owns every terminal, and it stops them all when the owner connection drops, unless
  the owner first prepares a handoff ticket on that same connection. A backend that crashes
  without a handoff takes every terminal with it. That is the case this crate must survive.
- It keeps authoritative screen state with libghostty, which is Zig. This crate has no terminal
  emulator and no Zig, as the job requires. Instead, the program is made to redraw (see below).

Where the herdr design does not fit, we changed it:

- **One holder process per terminal**, each with its own socket in one private folder, instead
  of herdr's one shared holder. A crash of one holder cannot touch the others, a new backend finds
  terminals by listing the folder, and no handover or generation logic is needed.
- **Slow clients**: the holder never queues output per client. Every attachment keeps only a byte
  offset into the shared ring. A client that falls behind the ring is told how much it lost
  (`Output::Lost`) and continues from the oldest kept byte.
- **One typist**: enforced in the holder, so a dead typist cannot lock everyone out.
- **Input**: a typist's own connection thread writes the bytes to the program. A program that
  stops reading blocks only that client's thread, never the output side or other clients.

## Redraw after attach

A change to the same size sends no change signal, so the holder first sets one row less, waits
30 ms, and then sets the wanted size. A program that redraws on `SIGWINCH` then repaints. A
different size needs no nudge.

## Limits and open points

- **Windows: not done.** Every public function returns `TerminalError::Unsupported` there. Windows
  needs ConPTY and a named pipe per holder, and herdr's `platform/windows_pty.rs` is the starting
  point. The crate compiles on Windows only through `src/unsupported.rs`, which has not been built:
  the `x86_64-pc-windows-gnu` target is not installed here, so this is not verified.
- **macOS**: the code paths for `getpeereid` and `openpty` are written, but nothing has been built
  or run there.
- **Replay and modes**: the replay is a byte tail. After 1 MiB the sequences that switched on the
  alternate screen, bracketed paste or mouse reporting may be gone, and a redraw may not resend
  them. No scanner tracks those modes yet.
- **Service stop**: `setsid` takes a holder out of the backend's session, but not out of a
  systemd unit's cgroup. With `agents.keep_running` as a user service, stopping the unit would
  stop the holders unless the unit uses `KillMode=process` or the holder gets its own scope.
- **Lifetime**: a holder whose program is still running stays until it is closed. After the program
  has ended, the holder waits ten minutes for an attachment, then exits.
- **Process cleanup**: the holder starts the program in its own session. A supervisor that cleans
  up by process mark must spare holders and their programs.
- **Engine wiring**: the holder command line is `<program> terminal-holder <dir> <id>`. The engine
  may run the holder through its own binary with the same arguments, or through
  `yukioshi-terminal-holder`.

## Tests

`cargo test -p yukioshi-agent-terminal` runs on Linux: a shell and small interactive scripts
through real holders. They cover open, list, resize and close; attach, detach and attach again
with the replayed tail; watchers and a takeover of typing; redraw after an attach with the same
and with another size; the end of a program with its exit code; attaching after the end; a client
that never reads while the program prints about 2.7 MB; a failed start; a stale socket; the
private folder; and a backend that is killed while its terminal keeps running and is found again.
