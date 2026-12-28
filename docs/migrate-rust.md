# Moving YukiOshi Code to Rust

This guide says how YukiOshi Code moves from TypeScript to Rust, step by step, and how to work on it.

**Goal: version 0.6 contains only Rust.** No TypeScript, no Bun and no Node, neither in the program nor in its build and tests. It must also be faster and use less memory than the last TypeScript version.

Until then, versions 0.5.x contain both. A finished Rust part replaces its TypeScript part, and every release works.

## Rules

1. **YukiOshi's own code is the base.** It is never replaced by the code base of another project. Good ideas and features from other projects come in one by one. Copied code keeps its licence, notice and origin.
2. **Same behaviour first.** The TypeScript code and its tests are the specification. Improvements come after the move.
3. **Proof before the switch.** A Rust part replaces the old one only when both give the same results.
4. **Nothing of the user is lost.** Sessions, settings, sign-ins, plugin data and commands keep working. Updating from 0.5.x keeps working.
5. **Linux, macOS and Windows count the same.**
6. **Security never gets weaker.** What cannot be read or understood is asked about or denied.
7. **Not slower.** A Rust part that is slower than the old one is not finished.

## Order of the steps

| Step | What moves | TypeScript today | Rust crates | Version |
|---|---|---|---|---|
| 0 | Record today's behaviour as test data; measure today's speed | all test folders | – | 0.5.x |
| 1 | Session database and its migrations | `packages/core/src/database` | `database` | 0.5.x |
| 2 | Service front: Rust answers what it can and hands the rest to TypeScript | `packages/server`, `packages/protocol`, `packages/schema` | `api`, `server` | 0.5.x |
| 3 | Settings, project trust, small helpers | `packages/core/src/config`, `packages/util` | `config` | 0.5.x |
| 4 | Permission rules and sandbox | `packages/core/src/permission`, `packages/sandbox` | `permission`, `sandbox` | 0.5.x |
| 5 | Git, snapshots, code search, code graph | `packages/code-search`, `packages/code-graph` | `search` | 0.5.x |
| 6 | Terminals, jobs, background agents | `packages/core/src/pty`, `job`, `packages/agents` | `terminal`, `supervisor`, `agentd` | 0.5.x |
| 7 | Tools: read, write, edit, patch, search, shell, web | `packages/core/src/tool`, `shell` | `tools` | 0.5.x |
| 8 | MCP, language servers, hooks, skills, sign-in | `packages/core/src/mcp`, `lsp`, `hooks`, `skill` | to be named | 0.5.x |
| 9 | Terminal screen | `packages/tui`, `packages/theme` | `tui` | 0.5.x as a choice, 0.6 as default |
| 10 | Model providers | `packages/ai` | `ai` | 0.5.x as a choice |
| 11 | Session loop and all commands | `packages/core/src/session`, `packages/cli` | to be named | 0.6 |
| 12 | Plugins, Code Mode, browser tools | `packages/plugin`, `packages/codemode`, `packages/plugin-browser` | `browser`, others | 0.6 |
| 13 | Remove TypeScript, Bun and Node; new build and release | everything left in `packages` | – | 0.6 |
| 14 | New, faster and better-looking terminal design | – | `tui` | after 0.6 |

Steps that do not depend on each other can run at the same time. Steps 11 to 13 need all the steps before them.

## How to move one part

1. **Read** the TypeScript files and all their tests. Write down who uses the part and what it stores.
2. **Record.** Run the TypeScript code on many made-up inputs and save inputs and results as JSON in `crates/<name>/tests/golden/`. Keep the script that made them as `make.ts` until step 13. No real names, paths or keys.
3. **Write** the Rust part in its own crate. Types first, then functions.
4. **Compare.** The Rust tests read the recorded data and must give the same results. Port the old tests too.
5. **Measure** time and memory against the old part with the same input.
6. **Connect** the part behind a switch, so the old part can be turned on again.
7. **Test** on Linux, macOS and Windows.
8. **Release** in a 0.5.x version. When it has proven itself, **delete** the TypeScript part. Two versions of the same part never stay for longer than one release.

## Code rules

- Rust edition 2024. `cargo fmt`, `cargo clippy --all-targets -- -D warnings` and `cargo test` must be clean.
- `#![forbid(unsafe_code)]` in every crate that does not call the operating system directly. Elsewhere each `unsafe` block says why it is safe.
- Errors are values (`Result`). No `unwrap` or `expect` outside tests.
- Small functions with clear names. Comments say why, not what.
- A new library must be needed, well kept, and under a licence such as MIT, Apache-2.0, BSD or ISC.
- Keys and passwords have their own type and never appear in logs, errors or debug output.
- In the terminal screen, colours, spacing and layout stay apart from logic. That makes the new design after 0.6 easy.

```sh
cd crates
cargo test -p yukioshi-permission
cargo clippy -p yukioshi-permission --all-targets -- -D warnings
```

## Speed goals for 0.6

The last 0.5.x version is measured first, on the same computer and with the same data. 0.6 must be better in each of these:

- time from start until you can type
- memory when idle and in a long session
- scrolling and typing in a session with 5,000 messages (under 8 ms per picture)
- opening a large session, and searching a large project
- size of the download

## Still to decide

| Question | Why it matters |
|---|---|
| Plugins written in JavaScript | A Rust program cannot run them as they are. Either a small JavaScript engine is built in, or plugins get a new format. |
| Plugins that change the terminal screen | They use today's screen library and need a new interface. |
| Code Mode | Its language needs a Rust version. |

## When 0.6 is finished

- [ ] No `.ts`, `.tsx`, `.js` or `.mjs` file in the program, the build or the tests
- [ ] No Bun and no Node needed to build, test or run
- [ ] All recorded results equal; all tests pass on Linux, macOS and Windows
- [ ] A 0.5.x installation updates to 0.6 and opens its old sessions, settings and sign-ins
- [ ] Every speed goal is met
- [ ] Licences and notices are complete
