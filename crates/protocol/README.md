# yukioshi-agent-protocol

The contract of the agent backend: data types, the permission rules (`src/rules.rs`, `decide_permission`)
and the interfaces of the parts. The rules decide every permission request the backend can answer alone.

## Access levels

Access is a hard limit in the rules: `read_only` denies every edit, and `network` off denies every network
request. A rule can narrow, never widen. A deny rule always wins.

| Access | What the rules decide | Claude Code (`claude/src/settings.rs`) | Codex (`codex/src/policy.rs`) | ACP: Antigravity, OpenCode (`acp/src/permission.rs`) | Stays open |
|---|---|---|---|---|---|
| `read_only` | Edits are denied. A command is allowed only by a rule whose first word has no `*` (for example `git diff *`), and the text writes no file (no `>`, no `tee`). | Edit denied. Sandbox writes nothing. Bash, Read, Edit, WebFetch and WebSearch always go to the backend. | Sandbox `readOnly`, approval `untrusted`, network as the policy says. | Edits denied without asking. Commands as the rules say. Nothing about access is sent to the agent. | A named program can still write (`sed -i`, `npm install`). Reads are not limited by access. |
| `project` | An edit is allowed only where its real place is inside the project root. Outside it, or unknown, the user is asked. A deny still denies. | Sandbox on. Writes limited to the job folder (Claude Code's default, not verified here). Every Bash, Edit and Read goes to the backend. | Sandbox `workspaceWrite`, writable root is the job folder only, which is narrower than the project root. | Edits outside the job folder are denied before the rules, at every access level. Inside, the rules decide. | Codex blocks writes in the project root outside the job folder that the rules allow. Reads are not limited. |
| `full` | Only the rules decide, plus network. | Sandbox off. Edit, Bash and Read still go to the backend. | `danger-full-access` with network. Without network it runs as `project`, and says so. | Edits outside the job folder are still denied. Inside, the rules decide. | The agent's own prompts are not verified for ACP agents (`acp/src/launch.rs`). |

Rows marked "not verified" were read in the code but not run against a real agent.
