export * as ConfigBackgroundAgents from "./background-agents.js"

import { Schema } from "effect"
import { optional } from "../schema.js"

// Optional Docker or Podman protection for the jobs. User settings only: a project can never set it.
const Vm = Schema.Struct({
  engine: Schema.Literals(["off", "docker", "podman"]).annotate({
    description: "Container engine for the jobs: off (the default), docker or podman.",
  }),
  image: Schema.optional(Schema.String).annotate({
    description: "Image the jobs run in, built by you (YukiOshi never pulls it). Required unless engine is off.",
  }),
})

const Limits = Schema.Struct({
  max_running: Schema.optional(Schema.Number).annotate({
    description: "Jobs that run at the same time. The rest wait in the queue. Defaults to 8.",
  }),
  minutes: Schema.optional(Schema.Number).annotate({
    description: "Default time limit for one job, in minutes. Defaults to 60.",
  }),
  turns: Schema.optional(Schema.Number).annotate({
    description: "Default turn limit for one job. Defaults to 50.",
  }),
  cost_usd: Schema.optional(Schema.Number).annotate({
    description: "Default cost limit for one job, in US dollars. No limit by default.",
  }),
})

/**
 * Background coding agents (Claude, Codex, Antigravity, OpenCode) that YukiOshi starts, messages and stops through the
 * agent backend. Projects can only turn these features off; `sandbox`, `vm`, `keep_running`, `programs` and `env_keep` are
 * read from the user's own settings only.
 */
export class Info extends Schema.Class<Info>("Config.BackgroundAgents")({
  enabled: Schema.Boolean.pipe(optional).annotate({
    description: "Let the background agents command and tool start other coding agents. On by default.",
  }),
  reserve_percent: Schema.Number.pipe(optional).annotate({
    description: "Quota kept back for the user, in percent of each agent's limit. Defaults to 10.",
  }),
  keep_running: Schema.Boolean.pipe(optional).annotate({
    description: "Keep the agent backend running in the background as a user service. Off by default.",
  }),
  sandbox: Schema.Boolean.pipe(optional).annotate({
    description: "Run each background agent inside the OS sandbox. On by default. User settings only.",
  }),
  job_tools: Schema.Boolean.pipe(optional).annotate({
    description:
      "Let the agents of a job start and steer child jobs through YukiOshi's job tools. On by default in trusted projects, off in others. A project can only turn it off.",
  }),
  require_agent_sandbox: Schema.Boolean.pipe(optional).annotate({
    description:
      "Refuse background jobs of Claude Code and Codex unless their own sandbox can run inside YukiOshi's sandbox. Off by default. A project can only turn it on. A running agent backend that demands it keeps doing so until it stops.",
  }),
  env_keep: Schema.Record(Schema.String, Schema.Array(Schema.String)).pipe(optional).annotate({
    description:
      "Variable names that an agent keeps from YukiOshi's own environment, per agent (claude, codex, antigravity, opencode). User settings only.",
  }),
  limits: Limits.pipe(optional).annotate({
    description: "Limits for jobs: how many run at once and the default limits of one job.",
  }),
  programs: Schema.Record(Schema.String, Schema.String).pipe(optional).annotate({
    description:
      "Program to run for each agent: claude, codex, antigravity or opencode. Looked up in PATH unless it is a full path. User settings only.",
  }),
  network: Schema.Literals(["off", "service", "full"]).pipe(optional).annotate({
    description:
      "Network of the jobs: off (none), service (only the hosts each agent needs, the default) or full (everything, only when you choose it). A project can only make it narrower.",
  }),
  vm: Vm.pipe(optional).annotate({
    description:
      "Run the jobs in a container (docker or podman) with this image. Off by default. User settings only; a project cannot set it.",
  }),
  allow_hosts: Schema.Array(Schema.String).pipe(optional).annotate({
    description:
      "Extra host names that the service network may reach, for example api.example.com or .example.com for all its subdomains. User settings only.",
  }),
}) {}
