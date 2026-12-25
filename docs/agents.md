# Agents in the background

YukiOshi Code can start Claude Code, Codex, Antigravity and OpenCode as jobs that
work in the background on the project. A job runs on its own. You get its id at
once, and you are told when it needs an answer or has ended.

The work is done by the agent backend, a separate program that keeps the jobs
running. The client in `@yukioshi/agents` finds it and talks to it.

## The command

    yukioshi agents <action> [args] [--json]
    yukioshi agents --stdin

| Action | What it does |
|---|---|
| `list` | the agents, their versions and whether they are ready |
| `start <prompt>` | start a job; `--agent`, `--model`, `--title`, `--worktree` |
| `send <job> <text>` | message a running job; `--mode steer` or `queue` |
| `answer <job> <request> allow\|deny\|reply` | answer a job's question or permission request; `--scope`, `--option`, `--text` |
| `stop <job>` | end a job |
| `resume <job> [text]` | continue a stopped or held job |
| `status [job]` | the state of a job, with the requests it waits for; without a job, the jobs of this project |
| `result <job>` | the final text, files and usage of a job |
| `wait <job...>` | return when a job needs an answer or has ended; `--seconds` |
| `usage [agent]` | the quota left per agent; `--fresh` reads it again |
| `plan [prompt]` | which agent and model would be picked, and why |

`--json` prints the answer as JSON. `--stdin` reads one JSON request per line
and prints one JSON answer per line, each with the `id` of its request. A request
may carry `"action": "events"` to stream the events of some jobs until the input
ends. Unknown fields are refused, so a request cannot set a policy, a folder or
a limit: the program sets those.

## The model tool

The model has one tool, `agents`, with an `action` of `start`, `send`, `wait`,
`read` or `stop`. It cannot answer a job's questions or permission requests:
only you can, with `yukioshi agents answer`. Starting and messaging a job ask
you for permission first, under the permission name `agents`.

Commands from the model's own shell cannot answer, start, resume or stream
jobs either. This is a guard in the command, not a barrier: the sandbox has to
hide the backend's folder for that to hold.

## Policy of a job

A job gets a policy that the backend checks itself. It is built from your
permission rules and the mode of the session that starts it, and it is strict:

- The backend lets any matching deny win and otherwise takes the first match,
  so the rules are written in reverse order.
- A rule keyed by `*` is written out for every kind of action it covers. A
  partial key such as `playwright_*` covers only the names it matches.
- An alias such as `write` or `websearch` may deny or ask, but its allow asks.
- A `?` or `\` in a deny or ask is widened to what it meant (`?` is one character
  for YukiOshi and a literal for the backend). The same pattern in an allow asks.
- A command allow with `*` becomes `ask`, because the backend checks a whole
  line where YukiOshi checks each part. A deny on `ls *` also covers `ls`.
- A tool is named by its permission. A rule about its arguments asks.
- Plan mode is read-only. Review mode asks for everything.
- Network access is on only when web fetching is allowed for every address.
- A job may never start another job.

## Settings

Under `agents` in the configuration:

```jsonc
{
  "agents": {
    "enabled": true,          // on by default
    "reserve_percent": 10,    // quota kept back for you, per agent
    "keep_running": false,    // keep the backend as a user service
    "limits": {
      "max_running": 8,       // jobs at the same time, the rest wait
      "minutes": 60,          // default time limit of a job
      "turns": 50,            // default turn limit of a job
      "cost_usd": 5           // default cost limit of a job
    },
    "programs": { "claude": "/opt/bin/claude" }
  }
}
```

A project cannot change these settings until it is trusted, as with hooks and
delegate agents. The programs are looked up in your PATH, never in the project.

The backend is started with `keep_running` and the programs once, when no
backend runs yet. A backend that is already running keeps the settings it was
started with; to change them, stop it and let the next command start it again.

## Not yet

- `keep_running` is passed when a command, the model tool or a job's follower
  starts the backend. The terminal interface does not pass it yet.
- `programs` reach the backend (`--program`), but the client does not send them
  yet: a trusted project could set them, so the configuration must first drop
  `agents.programs` from project sources.
- `limits.max_running` is read and checked, but the backend has its own fixed
  limit of 8 running jobs and no option to change it yet.
- `reserve_percent` is used for `plan` and for a job whose agent is `auto`. A job
  with a named agent is not checked against it.
- The notices to you come from the event stream while the session runs; they
  are not sent when YukiOshi is closed.
- Case-insensitive file systems (Windows, macOS) are not handled in the policy:
  a deny for `Secrets/*` does not reach `secrets/x` there.
- The marker of a model shell is a guard: a shell can unset it. The sandbox has
  to hide the backend's folder for the refusal to hold.
