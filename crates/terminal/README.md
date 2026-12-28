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
- **Input**: a typist's connection thread queues its bytes (up to 256 KiB) for one writer thread
  that writes them to the program in order. A program that stops reading holds only the writer:
  the typist's thread ends once it is no longer the typist, and the output side and other clients
  are not held. On Windows the writer's blocked write ends only when the program reads, exits, or
  the holder ends (no cancel of the blocked write).

## Redraw after attach

Attaching at the size the program already has makes it redraw too. On Unix the holder sends the
program's process group one `SIGWINCH` at the size it has: the signal is not lost to a second
change, as two size changes can be (a shell's WINCH trap that is still running for the first
change misses the second and keeps the smaller size). On Windows a same size gets one row less,
a short wait, and the wanted size, because the console queues its resize events in order. A
different size needs no nudge.

## Limits and open points

- **Windows: written, not yet run.** The same holder and client code runs on named pipes and
  ConPTY (`src/windows/`). Each terminal's pipe is only for this account (its permission list
  names the account alone, and remote clients are refused); the holder folder is private to this
  account and its files inherit that. Closing a terminal ends its whole process tree through a job
  object. The holder starts outside its starter's job, so the backend ending does not end it;
  where the starter's job does not allow that, the holder stays in it. A `.cmd` or `.bat` program
  is started through cmd with each argument quoted (see `windows/pty.rs`). The end-to-end tests in
  `tests/windows.rs` run with the helper program `tests/helper/program.rs`, on GitHub's Windows
  runner only. Not checked: `conpty.dll` beside the holder is loaded when present, and Windows'
  own ConPTY is used otherwise; the holder folder's protection is set but not read back by a test.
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

## Screen reader

`open_reader(&holder, id, size)` attaches without the right to type and feeds the output (the
replay first, then the live output) into a screen from `yukioshi-agent-screen`. It is made only
when asked for, lives in the process that asks, and its thread stops when the `Reader` is dropped.
The same attach code runs on Linux, macOS and Windows, so the reader does too (Windows: not run
yet). A read works on what the reader has received so far, not on output still in the socket.

- `Reader::read(&ReadOptions { lines, bytes, only_new })` gives the newest lines of scrollback and
  screen, joined by newlines, within the caps (`MAX_LINES` 1000, `MAX_BYTES` 64 KiB) and says
  with `truncated` when it cut something. `only_new` gives the lines after the last read on the
  same reader; the place is found by matching the last 8 lines returned, and `resynced` says when
  that place is gone (the text may then repeat).
- The result also has cursor, title, size, `lost_bytes` (the holder dropped output for a slow
  reader), `exit`, `error` (the connection failed) and `status`: the OSC 7501 state the program
  reported, a hint for the terminal only (`status.rs`, ported from Herdr). Jobs keep their state
  from the JSON interfaces.
- `Reader::resize(size)` follows a `resize` done with this crate. A resize from another client is
  not seen until the caller does it too.
- No output is written back to the program; query replies in the replay are never sent.

Not done: reflow of long lines after a width change (see `crates/screen/README.md`); the first
bytes of a replay may start inside an escape sequence and show as a few stray characters; the
backend method that lets clients read a screen is not written yet.
