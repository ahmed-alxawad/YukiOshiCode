# yukioshi-agent-screen

Reads what a terminal shows: text, colours, cursor, size, modes, title, status records (OSC 7501)
and a redraw for a new viewer. It replaces the libghostty-vt wrapper of Herdr, in pure Rust.

## Engine

`vt100` 0.18.1, pinned with `=` in `Cargo.toml`. MIT. Depends on `vte` (Apache-2.0 OR MIT) and
`unicode-width`; no C, no Zig, no build script. Chosen over the others for this crate:

| crate | licence | verdict |
|---|---|---|
| vt100 0.18.1 | MIT | used: unhandled-OSC callback, title callback, scrollback, alternate screen, mouse and bracketed paste state, full-state redraw bytes |
| alacritty_terminal 0.26 | Apache-2.0 | reflows on resize, but unknown OSC sequences (7501) cannot be passed on, and its tree is large (polling, piper, rustix, windows-sys) |
| avt 0.21 | Apache-2.0 | small and reflows, but no mouse or bracketed-paste state and no OSC pass-through |
| termwiz 0.23 | MIT | a large tree (pest, image, wezterm crates) for a screen model it does not need |

Gap of the engine: vt100 does not reflow lines on resize (`resize` cuts or pads). Herdr's
`paint_with_reflow` and the reflow tests depend on it.

Reflow is not done (decided in task 4a). The reader keeps no copy of the output, so a rebuild at a
new width would need up to 1 MiB stored per reader and a replay at that width: not simple enough
for now. The visible screen is right again after the program's own redraw on SIGWINCH (the attach
asks for one); lines in the scrollback keep the width they had. Herdr's reflow tests stay out.

## API (names as in Herdr's wrapper)

- `Terminal::new(cols, rows, scrollback_bytes)`, `write(&[u8])`, `resize`, `size`
- `screen_rows`, `screen_lines` (cells with style), `history_lines`, `plain_text`
- `cursor`, `alt_screen`, `dec_mode` (mouse, bracketed paste, 1004, 2048 and more)
- `title`, `take_title_changed`, `take_status_reports`, `set_osc_handler`
- `paint(history)`: bytes that redraw the screen for a fresh viewer

Limits: sides are at most `MAX_SIZE` (1000); scrollback budgets are capped at 64 MiB and turned
into rows at 32 bytes per cell; titles and status fields at 512 bytes; queued status records at 256;
vte cuts OSC sequences at 1024 bytes. Text results never contain control characters. The reader never
writes to the PTY, opens links or touches the clipboard (OSC 52 is taken by vt100 and dropped).

## How crates/terminal uses it (connected in `crates/terminal/src/reader.rs`)

1. The PTY reader in `crates/terminal` keeps one `Terminal` per session and calls `write` with every
   chunk it reads, in the order read. Any split is fine.
2. Status records: after each write call `take_status_reports` and pass them to the engine. The
   engine, not the reader, decides what a record means.
3. A new viewer gets `paint(n)` once, then the live bytes. Call `resize` when the PTY is resized, in
   the same order as the PTY.
4. Anything the reader cannot answer (see below) has to come from the caller. Nothing is answered for
   the program by this crate.

## Herdr modules that become usable (`herdr-core/crates/herdr-core/src`, Apache-2.0)

Sizes are lines of the file, tests included unless stated.

| module | lines | what it needs from the screen | status |
|---|---|---|---|
| status.rs | 302 | `new`, `write`, `take_status_reports`, `take_title_changed`, `title` | usable after renaming the import to this crate |
| attach.rs | 456 | production code does not call the screen; its tests use `paint`, `continuation`, `dec_mode`, `plain_text` | production code usable; tests need `continuation` |
| kept.rs | 195 | `replay`, `set_xtversion` | needs `replay` and query answers |
| runtime.rs | 655 | `snapshot`, `restore`, `plain_text` (binary state) | needs binary snapshot and restore |
| relay.rs | 570 | `take_responses`, `pending_responses`, `replace_response`, `drop_responses_after`, `write_until_ground`, `paint_with_reflow` | needs query answers and split feeding |
| viewers.rs | 642 | `paint_with_reflow`, `continuation`, `set_display`, `cell_size`, `resize`, status and title | needs reflow, continuation and display facts |
| keys.rs | 102 | `encode_key` | needs key encoding (not in this crate) |
| api/run.rs | 336 | `new`, `alt_screen`, `set_xtversion`, `VERSION` | needs the identity and the version constant |

Missing for Herdr, in order of size: query answers (DA, DSR, XTVERSION, mode reports, kitty, in
`take_responses`); `continuation` (the unfinished escape sequence at the end of a chunk, needs a
parser that exposes its state, which vt100 does not); binary snapshot and restore; key and wheel
encoding (`encode_key`, `wheel`, with application cursor and mouse modes); reflow on resize;
grapheme mode 2027 and kitty keyboard flags (`dec_mode` reports them off). RIS (`ESC c`) does not clear
the modes this crate tracks itself (1004, 2048).

## Tests and measurements

`cargo test -p yukioshi-agent-screen`: parser tests for text, colours, cursor, alternate screen, wide
and combining characters, resize, split sequences at every byte, limits, the recorded `ls --color`
output in `tests/fixtures/ls-color.bin`, status and title (ported from Herdr, see the file header),
and a fixed-seed loop of random bytes in random splits. Run once by hand:
`cargo test --release -p yukioshi-agent-screen -- --ignored --nocapture`.
