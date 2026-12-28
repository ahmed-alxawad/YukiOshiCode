import { describe, expect } from "bun:test"
import { existsSync } from "node:fs"
import { ChatCompletions } from "@yukioshi/ai/apis"
import { TestLLM } from "@yukioshi/ai/testing"
import { Agent } from "@yukioshi/core/agent"
import { Bus } from "@yukioshi/core/bus"
import { Config } from "@yukioshi/core/config"
import { Database } from "@yukioshi/core/database/database"
import { AppNodeBuilder } from "@yukioshi/core/effect/app-node-builder"
import { LayerNodePlatform } from "@yukioshi/core/effect/app-node-platform"
import { Flag } from "@yukioshi/core/flag"
import { Form } from "@yukioshi/core/form"
import { Job } from "@yukioshi/core/job"
import { KV } from "@yukioshi/core/kv"
import { Location } from "@yukioshi/core/location"
import { LocationServiceMap } from "@yukioshi/core/location-service-map"
import { Model } from "@yukioshi/core/model"
import { Permission } from "@yukioshi/core/permission"
import { Provider } from "@yukioshi/core/provider"
import { Plugin } from "@yukioshi/core/plugin"
import { AbsolutePath } from "@yukioshi/core/schema"
import { Session } from "@yukioshi/core/session"
import { SessionExecution } from "@yukioshi/core/session/execution"
import { SessionRestart } from "@yukioshi/core/session/execution/restart"
import { SessionRunnerModel } from "@yukioshi/core/session/runner/model"
import { SessionStore } from "@yukioshi/core/session/store"
import { LayerNode } from "@yukioshi/util/effect/layer-node"
import { Global } from "@yukioshi/util/global"
import { Context, Effect, Layer } from "effect"
import { tempGlobalLayer } from "../fixture/global"
import { offlineModels } from "../fixture/models"
import { tmpdirScoped } from "../fixture/tmpdir"
import { testEffect } from "../lib/effect"
import { languageModel } from "../../../ai/test/lib/model"

// Real session, real yukioshi-browser program and real Brave, headless, with a local page only. The built-in plugins
// are the real list a normal start loads (PluginInternal.list), so a tool name clash with any of them shows here. The
// model is scripted (TestLLM); the person's answers are given by the test. Skipped, with the reason, when the program
// or the browser is missing. The test waits on the model's request count, not on sleeps: the fourth request only comes
// after the click's result went back to the model. Timeouts are 30 s because a cold Brave start under load takes
// several seconds; the bun default of 5 s was the cause of earlier flakes.
const PROGRAM =
  process.env.YUKIOSHI_BROWSER ?? "/var/tmp/yukioshi-work/target-wt-browser-backend/debug/yukioshi-browser"
const BROWSER = process.env.YUKIOSHI_BROWSER_EXECUTABLE ?? "/opt/brave.com/brave/brave"
const skip = !existsSync(PROGRAM)
  ? `program missing: ${PROGRAM}`
  : !existsSync(BROWSER)
    ? `browser missing: ${BROWSER}`
    : undefined
if (skip) console.warn(`session-real browser test skipped: ${skip}`)

const e2e = testEffect(Layer.empty)

/** The user's config, as the test writes it: browser control on, a real Brave, headless. */
const userDocument = (browser: Record<string, unknown>) =>
  ({
    type: "document",
    path: "/home/user/.config/yukioshi/yukioshi.json",
    info: { browser_control: { enabled: true, headless: true, executable: BROWSER, ...browser } },
  }) as never

const nodes = LayerNode.group([
  Database.node,
  Bus.node,
  Form.node,
  Job.node,
  Session.node,
  SessionExecution.node,
  SessionRestart.node,
  LocationServiceMap.node,
  SessionStore.node,
  KV.node,
])

const modelLayer = Layer.succeed(
  SessionRunnerModel.Service,
  SessionRunnerModel.Service.of({
    select: (session) => Effect.fail(new SessionRunnerModel.ModelNotSelectedError({ sessionID: session.id })),
    resolve: () =>
      Effect.succeed(
        SessionRunnerModel.resolved(
          languageModel({
            id: "build",
            provider: "test",
            api: ChatCompletions.with({ baseURL: "https://api.openai.com/v1", metadataKey: "openai" }),
          }),
          {
            capabilities: { tools: true, input: ["text"], output: ["text"] },
            cost: [],
            limit: { context: 200_000, output: 32_000 },
          },
        ),
      ),
  }),
)

const llmLayer = TestLLM.layer({ fallback: TestLLM.text("unexpected request", "unexpected") })

/** A local page only: a button that reports its click to this server. */
function localPage() {
  const clicks: string[] = []
  const server = Bun.serve({
    hostname: "127.0.0.1",
    port: 0,
    fetch(request) {
      const url = new URL(request.url)
      if (url.pathname === "/clicked") {
        clicks.push(url.pathname)
        return new Response("ok", { headers: { "content-type": "text/plain" } })
      }
      return new Response(
        `<!doctype html><html><head><title>Local page</title></head><body><h1>Local page</h1>` +
          `<button onclick="fetch('/clicked')">Go</button></body></html>`,
        { headers: { "content-type": "text/html" } },
      )
    },
  })
  return { url: `http://127.0.0.1:${server.port}/`, clicks, stop: () => server.stop(true) }
}

const harness = Effect.fnUntraced(function* (userRules: Permission.Rule[], browser: Record<string, unknown> = {}) {
  // The program the plugin runs: found through YUKIOSHI_BROWSER, restored when the scope closes.
  const previous = process.env.YUKIOSHI_BROWSER
  process.env.YUKIOSHI_BROWSER = PROGRAM
  yield* Effect.addFinalizer(() =>
    Effect.sync(() => {
      if (previous === undefined) delete process.env.YUKIOSHI_BROWSER
      else process.env.YUKIOSHI_BROWSER = previous
    }),
  )
  const dir = yield* tmpdirScoped()
  const location = Location.Ref.make({ directory: AbsolutePath.make(dir.path) })
  const global = yield* Layer.buildWithScope(tempGlobalLayer, yield* Effect.scope)
  const llmContext = yield* Layer.buildWithScope(llmLayer, yield* Effect.scope)
  // The config test layer also provides the test service that sets the user's document (as the permission tests do).
  const configTest = Config.testLayer()
  const context = yield* Layer.buildWithScope(
    Layer.merge(
      AppNodeBuilder.build(nodes, [
        Database.node.replace(Database.configured({ path: ":memory:" })),
        Global.node.replace(Layer.succeedContext(global)),
        Config.node.replace(configTest),
        offlineModels,
        Flag.node.replace(Flag.testLayer([], { overrides: "-full_codemode" })),
        LayerNodePlatform.aiClient.replace(Layer.succeedContext(llmContext)),
        SessionRunnerModel.node.replace(modelLayer),
      ]),
      configTest,
    ),
    yield* Effect.scope,
  )
  const locations = Context.get(context, LocationServiceMap.Service)
  const services = locations.get(location)
  // The person's config, set before the built-in plugins activate (they read it then).
  yield* (Config.Test.use((config) => config.setEntries([userDocument(browser) as never])).pipe(
    Effect.provide(services),
  ) as unknown as Effect.Effect<void>)
  yield* Plugin.Service.use((plugins) => plugins.awaitActivation).pipe(Effect.provide(services))
  // The user's own rules for the build agent, after the plugins have activated; a `browser` (legacy) rule carries over.
  yield* Effect.gen(function* () {
    const agents = yield* Agent.Service
    yield* agents.transform((editor) => {
      editor.update(Agent.ID.make("build"), (agent) => {
        agent.permissions.push(...userRules)
      })
    })
  }).pipe(Effect.provide(services))
  const sessions = Context.get(context, Session.Service)
  const parent = yield* sessions.create({
    location,
    model: Model.Ref.make({ id: Model.ID.make("build"), providerID: Provider.ID.make("test") }),
  })
  return {
    sessions,
    parent,
    services,
    bus: Context.get(context, Bus.Service),
    llm: Context.get(llmContext, TestLLM.Test),
  }
})

type Harness = Effect.Success<ReturnType<typeof harness>>

/**
 * The person's answers: each question is answered "once" by the test, and every question is recorded. Listens on the
 * bus, as the permission tests do.
 */
const answerer = (h: Harness) =>
  Effect.gen(function* () {
    const asked: string[] = []
    const permission = yield* Permission.Service.pipe(Effect.provide(h.services))
    const unsubscribe = yield* h.bus.listen((event) => {
      if (event.type !== Permission.Event.Asked.type) return Effect.void
      const request = event.data as Permission.Request
      asked.push(`${request.action}:${request.resources.join(",")}`)
      return permission.reply({ requestID: request.id, reply: "once" }).pipe(Effect.provide(h.services), Effect.ignore)
    })
    yield* Effect.addFinalizer(() => unsubscribe)
    return asked
  })

/** Waits until the local page has reported `count` clicks. The click reaches the page a moment after the tool returns. */
const settle = (page: { clicks: string[] }, count: number) =>
  Effect.promise(async () => {
    const until = Date.now() + 10_000
    while (page.clicks.length < count && Date.now() < until) await Bun.sleep(25)
  })

/**
 * The tools were offered and ran: the model's last request carries the click's result, and no tool call was refused as
 * "No tool named ..." (the message a clash of tool names gives).
 */
const expectToolsOffered = (h: Harness) =>
  Effect.gen(function* () {
    const seen = JSON.stringify((yield* h.llm.requests()).at(-1)?.messages ?? [])
    expect(seen).toContain('"id":"c-click"')
    expect(seen).not.toContain("No tool named")
  })

/** The model: open the page, read it, click the element the read shows, then answer. */
const scriptedModel = (url: string) => (request: { messages: unknown }) => {
  const text = JSON.stringify(request.messages)
  if (!text.includes("c-open")) return TestLLM.toolCall("c-open", "browser_open", { url })
  if (!text.includes("c-read")) return TestLLM.toolCall("c-read", "browser_read", {})
  if (!text.includes("c-click")) {
    // The element the read lists as the button; the page's own root and heading have refs too.
    const ref = /@e\d+ button \\?"Go\\?"/.exec(text)?.[0].split(" ")[0] ?? "@e1"
    return TestLLM.toolCall("c-click", "browser_click", { ref })
  }
  return TestLLM.text("done", "answer")
}

describe.skipIf(skip !== undefined)(
  "browser control in a real session (real program, real browser, local page)",
  () => {
    e2e.live(
      "the model opens, reads and clicks after a question; the page gets the click",
      () =>
        Effect.gen(function* () {
          const page = localPage()
          try {
            const h = yield* harness([])
            const asked = yield* answerer(h)
            yield* h.llm.serve(scriptedModel(page.url))
            yield* h.sessions.prompt({ sessionID: h.parent.id, text: "Open the page and click Go" })
            // Request 4 is the final answer, sent after the click's result: the question and the click are done.
            yield* h.llm.wait(4)
            yield* settle(page, 1)
            yield* h.sessions.wait(h.parent.id)
            yield* expectToolsOffered(h)
            expect(asked).toContain("browser_control:act")
            expect(page.clicks).toHaveLength(1)
          } finally {
            page.stop()
          }
        }),
      30_000,
    )

    e2e.live(
      "a user deny on click refuses it, and the page gets no click",
      () =>
        Effect.gen(function* () {
          const page = localPage()
          try {
            const h = yield* harness([{ action: "browser", resource: "act", effect: "deny" }])
            const asked = yield* answerer(h)
            yield* h.llm.serve(scriptedModel(page.url))
            yield* h.sessions.prompt({ sessionID: h.parent.id, text: "Open the page and click Go" })
            yield* h.llm.wait(4)
            yield* h.sessions.wait(h.parent.id)
            yield* expectToolsOffered(h)
            expect(asked).not.toContain("browser_control:act")
            expect(page.clicks).toHaveLength(0)
          } finally {
            page.stop()
          }
        }),
      30_000,
    )
  },
)
