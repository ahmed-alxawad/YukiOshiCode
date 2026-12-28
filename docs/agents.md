# Background agents

YukiOshi Code can start Claude Code, Codex, Antigravity and OpenCode as jobs that
work in the background on your project. A job runs on its own: you get its id at
once, and you are told when it needs an answer or has ended.

The jobs run in a separate background helper program, which keeps them going
while you do other things. It starts when a job is first needed.

## Turning it on

Background agents are on by default. The settings are in `yukioshi.json`, under
`background_agents`:

```jsonc
{
  "background_agents": {
    "enabled": true,          // false turns the feature off
    "keep_running": false,    // true keeps the backend running after YukiOshi closes
    "sandbox": true,          // each job runs inside the OS sandbox
    "reserve_percent": 10,    // quota kept back for you, per agent
    "limits": {
      "max_running": 8,       // jobs at the same time; the rest wait
      "minutes": 60,          // default time limit of a job
      "turns": 50,            // default turn limit of a job
      "cost_usd": 5           // default cost limit of a job; none if left out
    },
    "programs": { "claude": "/opt/bin/claude" },
    "network": "service",     // off, service (the default) or full
    "allow_hosts": ["api.example.com"]  // extra websites or servers a job may reach with the service network
  }
}
```

Your personal `yukioshi.json` decides. A project's file can only turn the feature
off (or its `job_tools` off), or make the network narrower; it cannot change
`limits` or `reserve_percent`. `sandbox`, `keep_running`, `programs`, `env_keep`,
`vm` and `allow_hosts` are read from your file only. The helper that the service
starts gets these settings as its start options (`--keep-running`,
`--max-running`, `--program`, `--allow-host`, `--agent-sandbox`, `--env-keep`,
`--agent-vm`), so they apply when it starts. The command line only connects to a
running helper, so it does not start one with them.
Programs are looked up in your PATH (the folders your system searches for
commands) unless you give a full path.

The first task you send from a project asks whether you trust that project. No
agent starts in your home folder: open a project folder first. `%usage`, `%jobs`
and `%plan` work everywhere.

After `yukioshi trust` on a project, the project's settings apply at once: no
restart is needed.

`vm` (off by default) runs each job in a container instead: `{ "engine": "docker" }`
or `"podman"`, with an `"image"` you built yourself (YukiOshi never pulls it). The
two must be set together. `job_tools` (on in trusted projects, off elsewhere) lets a
job's agents start and steer child jobs through YukiOshi's job tools.

## Network

Each job has one of three network levels. The helper reads `allow_hosts` when it
starts; a helper that is already running keeps the hosts it started with until it
stops (when YukiOshi closes, unless `keep_running` is true).

| Level | What a job can reach | Who picks it |
| --- | --- | --- |
| `off` | nothing; the agent starts without network | you, or the model's tool |
| `service` (default) | only the hosts its own agent needs, plus your `allow_hosts` | you, or the model's tool |
| `full` | everything the agent can reach | only you: `--network full` or your setting |

The model's tool may ask for `off` or `service`, never more than your setting.
A host the job is not allowed to reach is refused, and the agent is told so; the
refusal names the host and the `allow_hosts` setting. On Windows the `service`
level is not available yet: the backend says so and names the levels that work,
and nothing switches to `full` by itself. The job's detail shows its level.

To keep the backend running in the background as a service, run
`yukioshi jobs service install --yes`. `yukioshi jobs service remove --yes` takes
it away again, and `yukioshi jobs service status` shows it.

## In the terminal interface

Start a job with a prompt that begins with the agent's name:

- `%claude fix the failing test` starts a job on Claude Code. `%codex`, `%agy`
  (Antigravity), `%opencode` and `%auto` (YukiOshi picks the agent) work the same way.
- `%claude --new ...` starts it in a new session. `%claude --pick` lists the
  folder's sessions and asks for one. `%claude --session <id> [--fork | --take] ...`
  continues a named session (a fork, or taken over when it may be open elsewhere).
- `%claude --docker ...` (also `--new`) runs the job in the container set by `vm`.
  Only you can type it; a project or a model cannot ask for a container.
- `%jobs` lists the jobs of the project. `%usage` shows the quota left per agent.
- `%plan <task>` says which agent and model would be picked, and why, without
  starting anything.
- `%open <job or agent>` opens a job or agent in its own terminal. A job that is
  still running is not opened; stop it in `%jobs` first, or wait for it to end.

If a `%` prompt cannot start a job (background agents are off, the project is not
trusted, or no helper is available), the text never goes to the model. A notice
says why.

When a job needs an answer, a notice tells you; open `%jobs` to answer it.
The jobs list shows "No jobs yet" until the first job starts.

## The command line

    yukioshi jobs run <claude|codex|antigravity|opencode> [text] [--new | --session <id> [--fork | --take] | --pick] [--network off|service|full]
    yukioshi jobs start [text] --agent <name> [--docker]
    yukioshi jobs list [--all | --agents]
    yukioshi jobs answer <job> <request> allow|deny|reply [--scope once|session] [--option id] [--text t]
    yukioshi jobs send <job> <text> [--mode steer|queue]
    yukioshi jobs status [job]      yukioshi jobs result <job>      yukioshi jobs attach <job>   (status shows the waiting requests and their ids)
    yukioshi jobs wait <job>... [--seconds n]
    yukioshi jobs stop <job>        yukioshi jobs resume <job> [text]
    yukioshi jobs rename <job> <title>   (changes the title only; the jobs dialog has "Rename the job")
    yukioshi jobs usage [agent] [--fresh]     yukioshi jobs plan [prompt] [--agent a] [--model m]
    yukioshi jobs --stdin           (for scripts: one JSON command per line in, one JSON reply per line out)

Options: `--json` prints the answer as JSON. `--agent`, `--model`, `--title`,
`--worktree` (its own separate copy of the project folder, a git worktree) and
`--network` apply to a start. `antigravity` is the agent's name; `agy` works as its
short form. Without `--new`, `--pick` or `--session`, `run` continues the folder's
last session. `usage --fresh` reads the quota again instead of the last reading.

A session marked "may be open elsewhere" is one your own agent may still have open.
With `--pick`, choosing it starts a new session from it (a fork) and says so. To
choose the way yourself, pass `--session <id> --fork` (a new session from it) or
`--session <id> --take` (take it over); both need `--session <id>`.

`jobs answer` and `--network full` need a terminal: a job's own shell cannot use
them. `list` shows the jobs of this folder; `--all` shows every folder and
`--agents` lists the agents and whether they are ready. Exit codes: 0 succeeded,
1 the job or the helper failed, 2 a wrong command or option.

## The model's tool

The model has one tool, `agents`, to start, message, wait for, read and stop jobs.
Each start, message and stop is a permission request under the name `agents`. The model
cannot answer a job's questions or permission requests; only you can. `jobs answer`
and `--network full` are refused without a terminal, so a job's own shell cannot
use them; a `network` setting in your file still applies there.

## Permission modes

A job runs with the permission mode of the session that starts it: `manual`,
`auto`, `auto-all`, `plan` or `review`. A job is never looser than its session.
`plan` jobs only read. On the command line, `--mode` sets the mode of a job and
defaults to `manual`.

## Sandbox and limits

With `sandbox` on, each job runs inside the operating system's sandbox. Only your
own file can turn it off. `limits` set how many jobs run at once and the default
time, turn and cost limits of one job. A job that reaches a limit is stopped.

On Windows the jobs run in the AppContainer sandbox through `yukioshi-sandbox-windows.exe`,
which the release unpacks beside the agent backend. This is on by default with `sandbox`
on, and nothing starts without it: a missing or damaged launcher is an error, and a
Windows job is refused with the reason. Only `sandbox: false` runs the jobs without it.

## Subagent list

Each subagent row in the subagent list shows its model, its cost, and "Running" with the time since its session was created while it runs.

`yukioshi jobs pause` stops new background work: no new job starts, no message is sent to a running job, and the backend's queue of waiting, held and queued jobs and messages does not start until `yukioshi jobs unpause` is run in your own terminal. Running jobs keep going; answers and stop still work; the agent backend and the app keep running. A backend older than this change cannot hold its queue, so queued work may still start there.

## Stop all, @name messages, check-in notes
- Stop all running agent jobs: the key `ctrl+alt+x` (or the command "Stop all agent jobs") asks first and says how many jobs will stop; finished jobs are left alone. If your settings give `ctrl+alt+x` to another command, it stays with that command; set `agent.jobs.stop_all` to choose a key.
- `@name text` sends the text to the running job with that id, or to the only running job of that agent; a name that matches no job stays an ordinary prompt for the model. A file or agent picked from the `@` list wins over a job of the same name. A message with attachments is not sent; the text stays.
- `agent_checkins` (off by default): `enabled` and `every_minutes` (default 10) show a note on screen while a job works; the note never goes to the model.

## Usage limits

The terminal interface watches the usage limits of the agents while agents are on:
the 5-hour limit, the weekly limit and the per-model limits, shown in the sidebar
and in the usage dialog (`/usage`, or `/cost`). `%usage` and `yukioshi jobs usage`
print the quota left for each agent; `yukioshi jobs usage --fresh` reads it again
instead of using the last reading. The watch is set by `usage_monitor`:

```jsonc
{ "usage_monitor": { "enabled": true } }   // false watches nothing
```

The monitor is off when background agents are off. The reserve kept back for you
is `background_agents.reserve_percent` (10 by default).

## The job list
- The jobs dialog shows every job that has not ended, then the newest 50 finished ones; "Show older finished jobs" at the end loads 50 more when the page was full. Typing a full job id in the filter finds an older job.
- `yukioshi jobs list` shows the same for this project. `yukioshi jobs list --all` shows every job of every folder, printed page by page, oldest first.
