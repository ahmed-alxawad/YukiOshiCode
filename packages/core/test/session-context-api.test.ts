import { describe, expect } from "bun:test"
import { Agent } from "@yukioshi/core/agent"
import { CodeModeApi } from "@yukioshi/core/codemode/api"
import { AppNodeBuilder } from "@yukioshi/core/effect/app-node-builder"
import { Environment } from "@yukioshi/core/environment/index"
import { FileMutation } from "@yukioshi/core/file-mutation"
import { FileWrite } from "@yukioshi/core/file-write"
import { Flag } from "@yukioshi/core/flag"
import { Formatter } from "@yukioshi/core/formatter"
import { InstructionBuiltIns } from "@yukioshi/core/instructions/builtins"
import { InstructionDiscovery } from "@yukioshi/core/instruction-discovery"
import { Instructions } from "@yukioshi/core/instructions/index"
import { Location } from "@yukioshi/core/location"
import { Mcp } from "@yukioshi/core/mcp/index"
import { Model } from "@yukioshi/core/model"
import { PluginHooks } from "@yukioshi/core/plugin/hooks"
import { Project } from "@yukioshi/core/project"
import { Provider } from "@yukioshi/core/provider"
import { ReferenceInstructions } from "@yukioshi/core/reference/instructions"
import { AbsolutePath } from "@yukioshi/core/schema"
import { Session } from "@yukioshi/core/session"
import { SessionContext } from "@yukioshi/core/session/context"
import { AgentNotFoundError } from "@yukioshi/core/session/error"
import { SkillInstructions } from "@yukioshi/core/skill/instructions"
import { Workspace } from "@yukioshi/core/workspace"
import { LayerNode } from "@yukioshi/util/effect/layer-node"
import { Effect, Layer } from "effect"
import { testEffect } from "./lib/effect"
import { toolIdentity } from "./lib/tool"
import { PluginTestLayer } from "./plugin/fixture"

const workspaceID = Workspace.ID.make("wrk_codemode_api")
const directory = AbsolutePath.make("/workspace")
const project = { id: Project.ID.global, directory, canonical: directory }
const emptyInstructions = () => Effect.succeed(Instructions.empty)

/** What a real server's CodeModeApi returns; the sandbox must never reach it. */
const api = Layer.succeed(CodeModeApi.Service, {
  fetch: () => Effect.succeed(new Response("api-ok")),
})

const makeLayer = (sandbox: boolean) =>
  Layer.mergeAll(
    PluginTestLayer,
    AppNodeBuilder.build(LayerNode.group([SessionContext.node, FileMutation.node, FileWrite.node, Formatter.node]), [
      Location.node.replace(
        sandbox
          ? Layer.succeed(Location.Service, Location.Service.of({ directory, workspaceID, project }))
          : Location.boundNode({ directory: AbsolutePath.make("/project") }),
      ),
      ...(sandbox
        ? [
            Environment.node.replace(
              Layer.succeed(Environment.Service, Environment.workspace(workspaceID, Environment.makeMemoryDriver())),
            ),
          ]
        : []),
      CodeModeApi.node.replace(api),
      Flag.node.replace(Flag.testLayer([], { app: { channel: "local" } })),
      Mcp.node.replace(
        Layer.mock(Mcp.Service, {
          awaitStartup: () => Effect.void,
          instructions: () => Effect.succeed([]),
          tools: () => Effect.succeed([]),
        }),
      ),
      InstructionBuiltIns.node.replace(Layer.mock(InstructionBuiltIns.Service, { load: emptyInstructions })),
      InstructionDiscovery.node.replace(
        Layer.mock(InstructionDiscovery.Service, {
          project: true,
          global: true,
          claude: true,
          load: emptyInstructions,
        }),
      ),
      SkillInstructions.node.replace(Layer.mock(SkillInstructions.Service, { load: emptyInstructions })),
      ReferenceInstructions.node.replace(Layer.mock(ReferenceInstructions.Service, { load: emptyInstructions })),
    ]),
  )

const local = testEffect(makeLayer(false))
const sandbox = testEffect(makeLayer(true))

/** Selects a session in the layer's Location and runs one Code Mode program through its tool snapshot. */
const run = (ref: Location.Ref, code: string) =>
  Effect.gen(function* () {
    const agents = yield* Agent.Service
    const sessions = yield* Session.Service
    const context = yield* SessionContext.Service
    yield* agents.transform((editor) => editor.update(Agent.defaultID, (agent) => void (agent.mode = "primary")))
    const session = yield* sessions.create({
      location: ref,
      model: Model.Ref.make({ providerID: Provider.ID.make("openai"), id: Model.ID.make("gpt-5") }),
    })
    const selected = yield* context.select(session.id)
    const result = yield* selected.tools.execute({
      sessionID: session.id,
      agent: toolIdentity.agent,
      messageID: toolIdentity.messageID,
      call: { type: "tool-call", id: "call-codemode-api", name: "execute", input: { code } },
    })
    return result.content?.map((part) => (part.type === "text" ? part.text : "")).join("")
  })

const localRef = Location.Ref.make({ directory: AbsolutePath.make("/project") })
const sandboxRef = Location.Ref.make({ directory, workspaceID })

describe("SessionContext Code Mode API", () => {
  local.effect("reaches the server's API through yukioshi:// fetch on the local environment", () =>
    Effect.gen(function* () {
      expect(yield* run(localRef, 'return await (await fetch("yukioshi:///api/info")).text()')).toBe("api-ok")
    }),
  )

  sandbox.effect("makes CodeModeApi unavailable in a wrk_ workspace environment", () =>
    Effect.gen(function* () {
      expect(
        yield* run(sandboxRef, 'try { await fetch("yukioshi:///api/info") } catch (error) { return error.message }'),
      ).toContain("yukioshi:// URLs are unavailable in this environment.")
    }),
  )
})

describe("SessionContext agent resolve hook", () => {
  const routed = Agent.ID.make("routed")
  const createSession = Effect.gen(function* () {
    const agents = yield* Agent.Service
    const sessions = yield* Session.Service
    yield* agents.transform((editor) => {
      editor.update(Agent.defaultID, (agent) => void (agent.mode = "primary"))
      editor.update(routed, (agent) => void (agent.mode = "primary"))
    })
    return yield* sessions.create({
      location: localRef,
      model: Model.Ref.make({ providerID: Provider.ID.make("openai"), id: Model.ID.make("gpt-5") }),
    })
  })

  local.effect("lets a plugin run the turn with another agent", () =>
    Effect.gen(function* () {
      const hooks = yield* PluginHooks.Service
      const context = yield* SessionContext.Service
      const seen: Agent.ID[] = []
      yield* hooks.register("session", "experimental.agent.resolve", (event) =>
        Effect.sync(() => {
          seen.push(event.agent)
          event.agent = routed
        }),
      )
      const session = yield* createSession
      const selected = yield* context.select(session.id)
      expect(seen).toEqual([Agent.defaultID])
      expect(selected.agent.id).toBe(routed)
    }).pipe(Effect.scoped),
  )

  local.effect("fails with AgentNotFoundError when the plugin picks an agent that does not exist", () =>
    Effect.gen(function* () {
      const hooks = yield* PluginHooks.Service
      const context = yield* SessionContext.Service
      yield* hooks.register("session", "experimental.agent.resolve", (event) =>
        Effect.sync(() => {
          event.agent = Agent.ID.make("missing-agent")
        }),
      )
      const session = yield* createSession
      const failure = yield* context.select(session.id).pipe(Effect.flip)
      expect(failure).toBeInstanceOf(AgentNotFoundError)
    }).pipe(Effect.scoped),
  )
})
