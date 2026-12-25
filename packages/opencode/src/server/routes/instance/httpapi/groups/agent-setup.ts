import { Schema } from "effect"
import { HttpApi, HttpApiEndpoint, HttpApiError, HttpApiGroup, OpenApi } from "effect/unstable/httpapi"
import { SessionID } from "@/session/schema"
import { InvalidRequestError } from "../errors"
import { Authorization } from "../middleware/authorization"
import { InstanceContextMiddleware } from "../middleware/instance-context"
import { WorkspaceRoutingMiddleware, WorkspaceRoutingQueryFields } from "../middleware/workspace-routing"
import { described } from "./metadata"

const root = "/agents/setup"

export const AgentSetupQuery = Schema.Struct({
  ...WorkspaceRoutingQueryFields,
  agent: Schema.String,
  sessionID: Schema.optional(SessionID),
})

const PolicyRule = Schema.Struct({
  action: Schema.Literals(["command", "edit", "read", "network", "tool"]),
  pattern: Schema.String,
  effect: Schema.Literals(["allow", "deny", "ask"]),
})

const AgentSetup = Schema.Struct({
  enabled: Schema.Boolean,
  reservePercent: Schema.Number,
  limits: Schema.Struct({
    minutes: Schema.Number,
    turns: Schema.Number,
    costUsd: Schema.NullOr(Schema.Number),
  }),
  policy: Schema.Struct({
    access: Schema.optionalKey(Schema.Literals(["read_only", "project", "full"])),
    network: Schema.optionalKey(Schema.Boolean),
    rules: Schema.optionalKey(Schema.Array(PolicyRule)),
  }),
}).annotate({ identifier: "AgentJobSetup" })
export type AgentSetup = Schema.Schema.Type<typeof AgentSetup>

export const AgentSetupApi = HttpApi.make("agent-setup")
  .add(
    HttpApiGroup.make("agentSetup")
      .add(
        HttpApiEndpoint.get("setup", root, {
          query: AgentSetupQuery,
          success: described(AgentSetup, "Whether agent jobs are on, their limits and the policy of new jobs"),
          error: [HttpApiError.BadRequest, InvalidRequestError],
        }).annotateMerge(
          OpenApi.annotations({
            identifier: "agents.setup",
            summary: "Get the agent job setup",
            description:
              "Get the agents settings and the policy that a job started from the agent and session gets, from the permission rules and mode.",
          }),
        ),
      )
      .annotateMerge(
        OpenApi.annotations({
          title: "agents setup",
          description: "Experimental HttpApi agent job setup route.",
        }),
      )
      .middleware(InstanceContextMiddleware)
      .middleware(WorkspaceRoutingMiddleware)
      .middleware(Authorization),
  )
  .annotateMerge(
    OpenApi.annotations({
      title: "yukioshi experimental HttpApi",
      version: "0.0.1",
      description: "Experimental HttpApi surface for selected instance routes.",
    }),
  )
