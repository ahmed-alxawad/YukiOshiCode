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
| `status <job>` | the state of a job, with the requests it waits for |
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

- The backend stops at the first matching rule, so the rules are reversed.
- A rule the backend could read differently becomes `ask`.
- A command allow with `*` becomes `ask`, because the backend checks a whole
  line where YukiOshi checks each part.
- Tools that YukiOshi knows and the backend does not are `ask`.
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

## Not yet

- `keep_running` and `programs` are read but not yet passed to the backend: the
  client interface has no place for them.
- The notices to you come from the event stream while the session runs; they
  are not sent when YukiOshi is closed.
