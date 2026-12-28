import { Location } from "@yukioshi/schema/location"
import { Schema } from "effect"
import { HttpApiEndpoint, HttpApiGroup, OpenApi } from "effect/http-api"
import { ServiceUnavailableError } from "../errors.js"
import { LocationQuery, locationQueryOpenApi } from "./location.js"

// Routes of the background agents for the TUI. None of them answers with the backend's own secret: the backend is
// started and reached by the server only.

export const SetupQuery = Schema.Struct({
  ...LocationQuery.fields,
  agent: Schema.optional(Schema.String).annotate({ description: "The agent of the job: auto, claude, codex, antigravity or opencode." }),
  sessionID: Schema.optional(Schema.String).annotate({ description: "The session the job belongs to: its mode and rules apply." }),
}).annotate({ identifier: "BackgroundAgents.SetupQuery" })

export const JobSetup = Schema.Struct({
  enabled: Schema.Boolean,
  // Without this field the reason is dropped from the answer, and the user is told that agents are off.
  blocked: Schema.optional(Schema.Literals(["off", "no-backend", "untrusted"])).annotate({
    description: "Why agents may not start, when enabled is false.",
  }),
  reservePercent: Schema.Number,
  limits: Schema.Struct({ minutes: Schema.Number, turns: Schema.Number, costUsd: Schema.NullOr(Schema.Number) }),
  policy: Schema.Unknown,
}).annotate({ identifier: "BackgroundAgents.JobSetup" })

export const Settings = Schema.Struct({
  enabled: Schema.Boolean,
  available: Schema.Boolean,
  reservePercent: Schema.Number,
  keepRunning: Schema.Boolean,
  maxRunning: Schema.Number,
  // The sandbox and the kept variables are the user's own settings: the backend is started with them, as the cli does.
  sandbox: Schema.Boolean,
  envKeep: Schema.Record(Schema.String, Schema.Array(Schema.String)),
  // The network of the jobs by default, and the hosts the service network may add: the backend gets the hosts on connect.
  network: Schema.Literals(["off", "service", "full"]),
  allowHosts: Schema.Array(Schema.String),
  requireAgentSandbox: Schema.Boolean,
  // The container the jobs run in (`off`, or an engine with its image): the TUI starts the backend with it.
  vm: Schema.Struct({
    engine: Schema.Literals(["off", "docker", "podman"]),
    image: Schema.optional(Schema.String),
  }),
  // The agent programs the settings name (paths), and the backend program named explicitly: the TUI starts its
  // backend connection with the same ones. A path is no secret; the backend's secret is never sent.
  programs: Schema.Record(Schema.String, Schema.String),
  program: Schema.NullOr(Schema.String),
  // The copy of the backend this build embeds, when it has one: the TUI installs and starts it like the server does.
  embedded: Schema.NullOr(
    Schema.Struct({ file: Schema.String, sha256: Schema.String, version: Schema.String }),
  ),
}).annotate({ identifier: "BackgroundAgents.Settings" })

export const BackgroundAgentsGroup = HttpApiGroup.make("server.backgroundAgents")
  .add(
    HttpApiEndpoint.get("backgroundAgents.setup", "/api/experimental/background-agents/setup", {
      query: SetupQuery,
      success: Location.response(JobSetup),
      error: ServiceUnavailableError,
    })
      .annotateMerge(locationQueryOpenApi)
      .annotateMerge(OpenApi.annotations({ identifier: "experimental.backgroundAgents.setup", summary: "Get job setup" })),
  )
  .add(
    HttpApiEndpoint.get("backgroundAgents.settings", "/api/experimental/background-agents/settings", {
      query: LocationQuery,
      success: Location.response(Settings),
      error: ServiceUnavailableError,
    })
      .annotateMerge(locationQueryOpenApi)
      .annotateMerge(OpenApi.annotations({ identifier: "experimental.backgroundAgents.settings", summary: "Get background agent settings" })),
  )
  .annotateMerge(
    OpenApi.annotations({
      title: "background agents",
      description: "Settings and job setup of the background coding agents, for the TUI.",
    }),
  )
