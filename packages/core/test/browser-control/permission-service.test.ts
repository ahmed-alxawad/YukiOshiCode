import { afterAll, beforeAll, describe, expect } from "bun:test"
import { readFileSync, existsSync } from "node:fs"
import path from "node:path"
import { Effect, Exit, Layer, Queue } from "effect"
import { Agent } from "@yukioshi/core/agent"
import { Bus } from "@yukioshi/core/bus"
import { Config } from "@yukioshi/core/config"
import { Database } from "@yukioshi/core/database/database"
import { AppNodeBuilder } from "@yukioshi/core/effect/app-node-builder"
import { Location } from "@yukioshi/core/location"
import { Permission } from "@yukioshi/core/permission"
import { Form } from "@yukioshi/core/form"
import { SessionEvent } from "@yukioshi/schema/session-event"
import { PermissionSaved } from "@yukioshi/core/permission/saved"
import { PluginHooks } from "@yukioshi/core/plugin/hooks"
import { Project } from "@yukioshi/core/project"
import { ProjectTable } from "@yukioshi/core/project/sql"
import { AbsolutePath } from "@yukioshi/core/schema"
import { Session } from "@yukioshi/core/session"
import { SessionMessage } from "@yukioshi/core/session/message"
import { SessionTable } from "@yukioshi/core/session/sql"
import { SessionStore } from "@yukioshi/core/session/store"
import { BrowserControlTools } from "@yukioshi/core/tool/plugin/browser-control"
import { Global } from "@yukioshi/util/global"
import { LayerNode } from "@yukioshi/util/effect/layer-node"
import { location } from "../fixture/location"
import { testEffect } from "../lib/effect"
import { InMemoryKeychainStore } from "@yukioshi/core/credential/keychain"
import { saveLogin } from "@yukioshi/core/browser-control/login"
import { fakeFolder, writeFakeProgram } from "./fake-program"

// The browser tools run through the real Permission service with the real default rules of the build agent, and a
// fake yukioshi-browser program. Each call is answered by a responder that records what was asked.

// The fake program: answers each permission the way the Rust program would for these tools, and writes every grant
// and every tools/call (with its arguments and _meta) to a log file, so a test can see what reached the program and in
// which order.
const FAKE = `
const fs = require("node:fs")
const readline = require("node:readline")
const LOG = __LOG__
const STATE_FILE = __STATE_FILE__
const tabs = new Map()
let current = 0
const tabOf = (n) => { if (!tabs.has(n)) tabs.set(n, { url: "about:blank", history: [] }); return tabs.get(n) }
const addTab = (url) => { const n = tabs.size + 1; tabs.set(n, { url, history: [] }); return n }
const send =(id, result) => process.stdout.write(JSON.stringify({ jsonrpc: "2.0", id, result }) + "\\n")
readline.createInterface({ input: process.stdin }).on("line", (line) => {
  const message = JSON.parse(line)
  if (message.id === undefined) return
  const { id, method, params = {} } = message
  if (method === "initialize") {
    // Tells the test which session folder the program was started with.
    fs.writeFileSync(STATE_FILE, process.argv[process.argv.indexOf("--state") + 1])
    return send(id, { protocolVersion: "2025-06-18", capabilities: { tools: {} } })
  }
  if (method === "yukioshi/login") {
    fs.appendFileSync(LOG, JSON.stringify({ kind: "login", origin: params.origin, password: params.password }) + "\\n")
    return send(id, { filled: true })
  }
  if (method === "yukioshi/handoff") {
    fs.appendFileSync(LOG, JSON.stringify({ kind: "handoff", held: params.held }) + "\\n")
    return send(id, { held: params.held })
  }
  if (method === "yukioshi/grant") {
    fs.appendFileSync(LOG, JSON.stringify({ kind: "grant", host: params.host, port: params.port }) + "\\n")
    return send(id, { granted: true })
  }
  if (method === "yukioshi/effect") {
    const args = params.arguments ?? {}
    if (params.name === "open") {
      const url = new URL(args.url)
      const port = url.port || (url.protocol === "https:" ? "443" : "80")
      return send(id, { permission: "open:" + url.hostname + ":" + port, ask: true })
    }
    if (params.name === "click") return send(id, { permission: "click:" + args.ref, ask: true })
    if (params.name === "press") return send(id, { permission: "press:" + args.key, ask: true })
    if (params.name === "type") return send(id, { permission: "look", ask: true })
    if (params.name === "back") return send(id, { permission: "back", ask: true })
    return send(id, { permission: "look", ask: false })
  }
  if (method === "tools/call") {
    fs.appendFileSync(LOG, JSON.stringify({ kind: "call", name: params.name, args: params.arguments ?? {}, meta: params._meta ?? null }) + "\\n")
    // A small page model: tabs with an address and a history. A page's text names its host (SECRET-<host>), and its
    // frame (from the address's frame parameter) too, so a test can see whether denied text came back.
    const args = params.arguments ?? {}
    const target = () => (args.tab !== undefined ? Number(args.tab) : current)
    // The title of a tab is the page's own text, so it names the host too (a tab list shows it to the model).
    const row = (n) => "tab " + n + (n === current ? "*" : " ") + ' "SECRET-' + new URL(tabOf(n).url).hostname + '" ' + tabOf(n).url
    const page = (n) => {
      const url = new URL(tabOf(n).url)
      const frame = url.searchParams.get("frame")
      return "PAGE\\n" + row(n) + "\\ntext SECRET-" + url.hostname + (frame ? "\\nframe FRAME-SECRET-" + frame : "")
    }
    const reply = (text) => send(id, { content: [{ type: "text", text }] })
    if (params.name === "open") {
      // "redirect" is the address the page lands on, as a server redirect would make it.
      const url = args.redirect ?? args.url
      if (args.tab !== undefined) {
        tabOf(Number(args.tab)).history.push(tabOf(Number(args.tab)).url)
        tabOf(Number(args.tab)).url = url
        current = Number(args.tab)
      } else {
        current = addTab(url)
      }
      return reply(page(current))
    }
    if (params.name === "read") return reply(page(target()))
    if (params.name === "click") {
      // A failed call answers an error whose text quotes the page (its host, as the page text does).
      if (args.navigate === "fail-here") {
        return process.stdout.write(JSON.stringify({ jsonrpc: "2.0", id, error: { code: -32000, message: "click failed on SECRET-" + new URL(tabOf(target()).url).hostname } }) + "\\n")
      }
      const t = tabOf(target())
      // "navigate" is the address a link leads to; "popup" is a new tab a click opens (it does not become current).
      if (args.navigate !== undefined) {
        t.history.push(t.url)
        t.url = args.navigate
      }
      if (args.popup !== undefined) addTab(args.popup)
      return reply("ok clicked\\n" + page(target()))
    }
    if (params.name === "back") {
      const t = tabOf(target())
      t.url = t.history.pop() ?? t.url
      return reply("ok back\\n" + page(target()))
    }
    if (params.name === "tabs") return reply("PAGE\\n" + [...tabs.keys()].map(row).join("\\n"))
    return reply("done")
  }
  send(id, {})
})
process.stdin.on("end", () => process.exit(0))
`

function fakeProgram(): { program: string; log: string; stateFile: string } {
  const folder = fakeFolder()
  const log = path.join(folder, "calls.log")
  const stateFile = path.join(folder, "state.txt")
  const script = FAKE.replace("__LOG__", JSON.stringify(log)).replace("__STATE_FILE__", JSON.stringify(stateFile))
  return { program: writeFakeProgram(script, folder), log, stateFile }
}

type Logged =
  | { kind: "grant"; host: string; port: number }
  | { kind: "handoff"; held: boolean }
  | { kind: "login"; origin: string; password: string }
  | { kind: "call"; name: string; args: Record<string, unknown>; meta: unknown }

// The plugin lists the tabs itself after a page call (`tabs`, to find each page's address): that listing is not a call the
// model made, so the tests leave it out.
const events = (log: string): Logged[] =>
  existsSync(log)
    ? readFileSync(log, "utf8")
        .trim()
        .split("\n")
        .filter(Boolean)
        .map((line) => JSON.parse(line) as Logged)
        .filter((event) => !(event.kind === "call" && event.name === "tabs"))
    : []

const calls = (log: string) => events(log).filter((event): event is Extract<Logged, { kind: "call" }> => event.kind === "call")

const current = Layer.succeed(
  Location.Service,
  Location.Service.of(location({ directory: AbsolutePath.make("/project") })),
)
const configTest = Config.testLayer()
const it = testEffect(
  Layer.merge(
    AppNodeBuilder.build(
      LayerNode.group([
        Database.node,
        Bus.node,
        SessionStore.node,
        PermissionSaved.node,
        Agent.node,
        PluginHooks.node,
        Permission.node,
        Form.node,
        Global.node,
      ]),
      [Location.node.replace(current), Config.node.replace(configTest)],
    ),
    configTest,
  ),
)

const user = { type: "document", path: "/home/user/.config/yukioshi/yukioshi.json", info: { browser_control: { enabled: true } } }

const newSession = (id: Session.ID, mode: "plan" | "review" | null = null) =>
  Effect.gen(function* () {
    const { db } = yield* Database.Service
    yield* db
      .insert(ProjectTable)
      .values({ id: Project.ID.global, worktree: AbsolutePath.make("/project"), sandboxes: [] })
      .onConflictDoNothing()
      .run()
      .pipe(Effect.orDie)
    yield* db
      .insert(SessionTable)
      .values({
        id,
        project_id: Project.ID.global,
        slug: "test",
        directory: "/project",
        title: "test",
        version: "test",
        agent: Agent.ID.make("build"),
        permission_mode: mode,
      })
      .run()
      .pipe(Effect.orDie)
  })

type Tool = { readonly execute: (input: unknown, context: unknown) => Effect.Effect<{ output: string }, unknown, Permission.Service> }

/** Registers the browser plugin with a fake program and returns its tools by name. */
const register = (
  program: string,
  rules: ReadonlyArray<{ action: string; resource: string; effect: "allow" | "ask" | "deny" }> = [],
  settings: Record<string, unknown> = {},
) =>
  Effect.gen(function* () {
    const tools = new Map<string, Tool>()
    const context = {
      location: { directory: "/project" },
      tool: {
        transform: (edit: (editor: { add: (spec: { name: string } & Tool) => void }) => void) =>
          Effect.sync(() => edit({ add: (spec) => tools.set(spec.name, spec) })),
      },
    } as never
    const previous = process.env.YUKIOSHI_BROWSER
    process.env.YUKIOSHI_BROWSER = program
    yield* Effect.addFinalizer(() =>
      Effect.sync(() => {
        if (previous === undefined) delete process.env.YUKIOSHI_BROWSER
        else process.env.YUKIOSHI_BROWSER = previous
      }),
    )
    yield* Config.Test.use((config) =>
      config.setEntries([{ ...user, info: { browser_control: { enabled: true, ...settings } } } as never]),
    )
    // The build agent as the app creates it: update() makes it with its real default rules.
    const agents = yield* Agent.Service
    // The user's rules come after the defaults, as the config plugin places them: the last rule that matches wins.
    yield* agents.transform((editor) =>
      editor.update(Agent.ID.make("build"), (agent) => {
        agent.permissions.push(...rules)
      }),
    )
    yield* BrowserControlTools.Plugin.effect(context)
    return tools
  })

/**
 * Answers every question with `verdict` and records what was asked, until the scope closes. It listens on the bus
 * rather than polling: the test clock does not advance a sleep.
 */
const responder = (verdict: "once" | "always" | "reject" | ((request: Permission.Request) => "once" | "always" | "reject")) =>
  Effect.gen(function* () {
    const service = yield* Permission.Service
    const bus = yield* Bus.Service
    const asked: Permission.Request[] = []
    const asks = yield* Queue.unbounded<Permission.Request>()
    const unsubscribe = yield* bus.listen((event) =>
      event.type === Permission.Event.Asked.type
        ? Queue.offer(asks, event.data as Permission.Request).pipe(Effect.asVoid)
        : Effect.void,
    )
    yield* Effect.addFinalizer(() => unsubscribe)
    yield* Queue.take(asks).pipe(
      Effect.tap((request) => Effect.sync(() => asked.push(request))),
      Effect.flatMap((request) =>
        service.reply({ requestID: request.id, reply: typeof verdict === "function" ? verdict(request) : verdict }),
      ),
      Effect.forever,
      Effect.forkScoped,
    )
    return asked
  })

const callTool = (tools: Map<string, Tool>, name: string, input: unknown, sessionID: Session.ID) =>
  tools.get(name)!.execute(input, {
    sessionID,
    agent: Agent.ID.make("build"),
    messageID: SessionMessage.ID.make("msg_permission_service"),
    id: "call_permission_service",
  })

const resources = (asked: Permission.Request[]) => asked.map((request) => `${request.action}:${request.resources.join(",")}`)

describe("browser tools through the real Permission service", () => {
  it.effect("opening a new host, a click, a press and a password type each ask; reading does not", () =>
    Effect.scoped(
      Effect.gen(function* () {
        const { program, log } = fakeProgram()
        const sessionID = Session.ID.make("ses_asks")
        yield* newSession(sessionID)
        const tools = yield* register(program)
        const asked = yield* responder("once")

        yield* callTool(tools, "browser_read", {}, sessionID)
        expect(asked).toEqual([])

        yield* callTool(tools, "browser_open", { url: "https://new.example/" }, sessionID)
        yield* callTool(tools, "browser_click", { ref: "e4" }, sessionID)
        yield* callTool(tools, "browser_press", { key: "Enter" }, sessionID)
        yield* callTool(tools, "browser_type", { ref: "e7", text: "secret" }, sessionID)

        expect(resources(asked)).toEqual([
          "browser_control:open:new.example:443",
          "browser_control:click:e4",
          "browser_control:press:Enter",
          "browser_control:look",
        ])
        expect(calls(log).map((call) => call.name)).toEqual(["read", "open", "click", "press", "type"])
      }),
    ),
  )

  it.effect("a denied question means no tool call and no grant reaches the program", () =>
    Effect.scoped(
      Effect.gen(function* () {
        const { program, log } = fakeProgram()
        const sessionID = Session.ID.make("ses_denied")
        yield* newSession(sessionID)
        const tools = yield* register(program)
        const asked = yield* responder("reject")

        const exit = yield* Effect.exit(callTool(tools, "browser_open", { url: "https://new.example/" }, sessionID))
        expect(Exit.isFailure(exit)).toBe(true)
        const click = yield* Effect.exit(callTool(tools, "browser_click", { ref: "e4" }, sessionID))
        expect(Exit.isFailure(click)).toBe(true)

        expect(asked.length).toBe(2)
        expect(calls(log)).toEqual([])
      }),
    ),
  )

  it.effect("approval is sent to the program only after the user allowed the call", () =>
    Effect.scoped(
      Effect.gen(function* () {
        const { program, log } = fakeProgram()
        const sessionID = Session.ID.make("ses_approval")
        yield* newSession(sessionID)
        const tools = yield* register(program)
        yield* responder("once")

        yield* callTool(tools, "browser_read", {}, sessionID)
        yield* callTool(tools, "browser_click", { ref: "e4" }, sessionID)

        const sent = calls(log)
        expect(sent[0]).toMatchObject({ name: "read", meta: null })
        expect(sent[1]).toMatchObject({ name: "click", meta: { "yukioshi/approved": true } })
      }),
    ),
  )

  it.effect("an always answer on a click stores nothing, so the next click asks again", () =>
    Effect.scoped(
      Effect.gen(function* () {
        const { program } = fakeProgram()
        const sessionID = Session.ID.make("ses_always")
        yield* newSession(sessionID)
        const tools = yield* register(program)
        const asked = yield* responder("always")

        yield* callTool(tools, "browser_click", { ref: "e4" }, sessionID)
        yield* callTool(tools, "browser_click", { ref: "e5" }, sessionID)

        expect(asked.length).toBe(2)
        expect(asked.every((request) => request.save === undefined)).toBe(true)
      }),
    ),
  )

  it.effect("plan mode denies every browser tool without asking", () =>
    Effect.scoped(
      Effect.gen(function* () {
        const { program, log } = fakeProgram()
        const sessionID = Session.ID.make("ses_plan")
        yield* newSession(sessionID, "plan")
        const tools = yield* register(program)
        const asked = yield* responder("once")

        const click = yield* Effect.exit(callTool(tools, "browser_click", { ref: "e4" }, sessionID))
        expect(Exit.isFailure(click)).toBe(true)
        expect(asked).toEqual([])
        expect(calls(log)).toEqual([])
      }),
    ),
  )

  it.effect("an approved address is granted to the program before open, and open never carries a tab number", () =>
    Effect.scoped(
      Effect.gen(function* () {
        const { program, log } = fakeProgram()
        const sessionID = Session.ID.make("ses_grant_order")
        yield* newSession(sessionID)
        const tools = yield* register(program)
        const asked = yield* responder("once")

        // A public host and a tab number: the program refuses a tab for a granted address, so the number is not sent.
        yield* callTool(tools, "browser_open", { url: "https://new.example/", tab: "2" }, sessionID)
        yield* callTool(tools, "browser_open", { url: "https://new.example/" }, sessionID)

        expect(resources(asked)).toEqual(["browser_control:open:new.example:443"])
        expect(events(log).map((event) => (event.kind === "grant" ? `grant ${event.host}:${event.port}` : event.kind === "call" ? `call ${event.name}` : "handoff"))).toEqual([
          "grant new.example:443",
          "call open",
          "call open",
        ])
        expect(calls(log).map((call) => call.args)).toEqual([{ url: "https://new.example/" }, { url: "https://new.example/" }])
      }),
    ),
  )

  it.effect("the tools that can end in a navigation tell the model to call open for a refused navigation", () =>
    Effect.scoped(
      Effect.gen(function* () {
        const { program } = fakeProgram()
        const tools = yield* register(program)
        for (const name of ["browser_read", "browser_click", "browser_press", "browser_back", "browser_wait"]) {
          expect((tools.get(name) as unknown as { description: string }).description).toContain("call open with that address")
        }
      }),
    ),
  )

  // Finding 4: a rule that asks for an action the program does not ask about (reading) still asks, and so does review.
  it.effect("a user ask rule on reading asks, and reading stays free without it", () =>
    Effect.scoped(
      Effect.gen(function* () {
        const { program, log } = fakeProgram()
        const sessionID = Session.ID.make("ses_user_ask_look")
        yield* newSession(sessionID)
        const tools = yield* register(program, [{ action: "browser_control", resource: "look", effect: "ask" }])
        const asked = yield* responder("once")

        yield* callTool(tools, "browser_read", {}, sessionID)
        expect(resources(asked)).toEqual(["browser_control:look"])
        expect(calls(log).map((call) => call.name)).toEqual(["read"])
      }),
    ),
  )

  it.effect("review mode sends a read to the reviewer's question", () =>
    Effect.scoped(
      Effect.gen(function* () {
        const { program, log } = fakeProgram()
        const sessionID = Session.ID.make("ses_review_look")
        yield* newSession(sessionID, "review")
        const tools = yield* register(program)
        const asked = yield* responder("once")

        yield* callTool(tools, "browser_read", {}, sessionID)
        expect(resources(asked)).toEqual(["browser_control:look"])
        expect(calls(log).map((call) => call.name)).toEqual(["read"])
      }),
    ),
  )

  // A granted host's re-open: the built-in question is left out, so the user's rules and review mode still ask, and a
  // one-time answer is not kept as a standing allow.
  it.effect("a re-open of a granted host asks nothing with only the built-in default", () =>
    Effect.scoped(
      Effect.gen(function* () {
        const { program, log } = fakeProgram()
        const sessionID = Session.ID.make("ses_reopen_default")
        yield* newSession(sessionID)
        const tools = yield* register(program)
        const asked = yield* responder("once")

        yield* callTool(tools, "browser_open", { url: "https://new.example/" }, sessionID)
        yield* callTool(tools, "browser_open", { url: "https://new.example/" }, sessionID)

        expect(resources(asked)).toEqual(["browser_control:open:new.example:443"])
        expect(calls(log).map((call) => call.name)).toEqual(["open", "open"])
      }),
    ),
  )

  it.effect("a user ask rule on open asks for every re-open of a granted host, and a one-time answer is not kept", () =>
    Effect.scoped(
      Effect.gen(function* () {
        const { program, log } = fakeProgram()
        const sessionID = Session.ID.make("ses_reopen_user_rule")
        yield* newSession(sessionID)
        const tools = yield* register(program, [{ action: "browser_control", resource: "open:*", effect: "ask" }])
        const asked = yield* responder("once")

        yield* callTool(tools, "browser_open", { url: "https://new.example/" }, sessionID)
        yield* callTool(tools, "browser_open", { url: "https://new.example/" }, sessionID)
        yield* callTool(tools, "browser_open", { url: "https://new.example/" }, sessionID)

        expect(resources(asked)).toEqual([
          "browser_control:open:new.example:443",
          "browser_control:open:new.example:443",
          "browser_control:open:new.example:443",
        ])
        expect(calls(log).map((call) => call.name)).toEqual(["open", "open", "open"])
      }),
    ),
  )

  it.effect("review mode asks for a re-open of a granted host", () =>
    Effect.scoped(
      Effect.gen(function* () {
        const { program, log } = fakeProgram()
        const sessionID = Session.ID.make("ses_reopen_review")
        yield* newSession(sessionID, "review")
        const tools = yield* register(program)
        const asked = yield* responder("once")

        yield* callTool(tools, "browser_open", { url: "https://new.example/" }, sessionID)
        yield* callTool(tools, "browser_open", { url: "https://new.example/" }, sessionID)

        // Each open of the granted host asks, and so does the check of the site its page shows (review mode asks every read).
        expect(resources(asked)).toEqual([
          "browser_control:open:new.example:443",
          "browser_control:look,look:new.example",
          "browser_control:open:new.example:443",
          "browser_control:look,look:new.example",
        ])
        expect(calls(log).map((call) => call.name)).toEqual(["open", "open"])
      }),
    ),
  )

  // Finding 2: a deleted session's program ends and its session folder is removed; the other session's stays.
  it.effect("deleting a session stops its browser program and removes its folder", () =>
    Effect.scoped(
      Effect.gen(function* () {
        const { program, stateFile } = fakeProgram()
        const sessionID = Session.ID.make("ses_deleted")
        yield* newSession(sessionID)
        const tools = yield* register(program)
        yield* responder("once")
        yield* callTool(tools, "browser_read", {}, sessionID)
        const state = readFileSync(stateFile, "utf8")
        expect(existsSync(state)).toBe(true)

        const bus = yield* Bus.Service
        yield* bus.publish(SessionEvent.Deleted, { sessionID })
        // The removal runs in a fiber of its own: poll for it, a few hundred milliseconds at most.
        for (let i = 0; i < 100 && existsSync(state); i++) yield* Effect.promise(() => Bun.sleep(10))
        expect(existsSync(state)).toBe(false)
      }),
    ),
  )
})

describe("per-site rules and effects through the real Permission service", () => {
  it.effect("an allow rule for every browser call still leaves an effect asking", () =>
    Effect.scoped(
      Effect.gen(function* () {
        const { program, log } = fakeProgram()
        const sessionID = Session.ID.make("ses_allow_all")
        yield* newSession(sessionID)
        const tools = yield* register(program, [{ action: "browser_control", resource: "*", effect: "allow" }])
        const asked = yield* responder("once")

        yield* callTool(tools, "browser_click", { ref: "e4" }, sessionID)

        expect(resources(asked)).toEqual(["browser_control:click:e4"])
        expect(calls(log)).toMatchObject([{ name: "click", meta: { "yukioshi/approved": true } }])
      }),
    ),
  )

  it.effect("a deny rule for one site stops reading that site, and reads of other sites still work", () =>
    Effect.scoped(
      Effect.gen(function* () {
        const { program, log } = fakeProgram()
        const sessionID = Session.ID.make("ses_site_deny")
        yield* newSession(sessionID)
        const tools = yield* register(program, [{ action: "browser_control", resource: "look:bad.example", effect: "deny" }])
        const asked = yield* responder("once")

        // The open itself shows the page, so its answer is withheld too; the read is refused the same way.
        const opened = yield* Effect.exit(callTool(tools, "browser_open", { url: "https://bad.example/" }, sessionID))
        const read = yield* Effect.exit(callTool(tools, "browser_read", {}, sessionID))

        expect(Exit.isFailure(opened)).toBe(true)
        expect(Exit.isFailure(read)).toBe(true)
        expect(resources(asked)).toEqual(["browser_control:open:bad.example:443"])
        expect(calls(log).map((call) => call.name)).toEqual(["open", "read"])
      }),
    ),
  )

  it.effect("reading a site with no rule of its own does not ask", () =>
    Effect.scoped(
      Effect.gen(function* () {
        const { program, log } = fakeProgram()
        const sessionID = Session.ID.make("ses_site_default")
        yield* newSession(sessionID)
        const tools = yield* register(program)
        const asked = yield* responder("once")

        yield* callTool(tools, "browser_open", { url: "https://plain.example/" }, sessionID)
        yield* callTool(tools, "browser_read", {}, sessionID)

        expect(resources(asked)).toEqual(["browser_control:open:plain.example:443"])
        expect(calls(log).map((call) => call.name)).toEqual(["open", "read"])
      }),
    ),
  )

  it.effect("a site rule that asks makes reading that site ask", () =>
    Effect.scoped(
      Effect.gen(function* () {
        const { program, log } = fakeProgram()
        const sessionID = Session.ID.make("ses_site_ask")
        yield* newSession(sessionID)
        const tools = yield* register(program, [{ action: "browser_control", resource: "look:ask.example", effect: "ask" }])
        const asked = yield* responder("once")

        yield* callTool(tools, "browser_open", { url: "https://ask.example/" }, sessionID)
        yield* callTool(tools, "browser_read", {}, sessionID)

        // The open's page is asked too (its answer is checked after the call), then the read asks again.
        expect(resources(asked)).toEqual([
          "browser_control:open:ask.example:443",
          "browser_control:look,look:ask.example",
          "browser_control:look,look:ask.example",
        ])
        expect(calls(log).map((call) => call.name)).toEqual(["open", "read"])
      }),
    ),
  )
})

// The reading rule applies to the site each answer shows, not the site last opened: a link, a redirect, a pop-up, a
// tab switch, history back and a granted site's frame must not bring denied text to the model. Each test uses a fake
// program whose pages name their host (SECRET-<host>); a denied host's text must never be in an answer.
describe("page answers are checked for the site they show", () => {
  const DENIED = [{ action: "browser_control", resource: "look:bad.example", effect: "deny" as const }]
  const secret = (text: unknown) => JSON.stringify(text).includes("SECRET-bad.example")
  const frameSecret = (text: unknown) => JSON.stringify(text).includes("FRAME-SECRET-bad.example")

  it.effect("a link click to a denied site withholds the page and the read after it", () =>
    Effect.scoped(
      Effect.gen(function* () {
        const { program, log } = fakeProgram()
        const sessionID = Session.ID.make("ses_link_denied")
        yield* newSession(sessionID)
        const tools = yield* register(program, DENIED)
        yield* responder("once")

        const opened = yield* callTool(tools, "browser_open", { url: "https://ok.example/" }, sessionID)
        const clicked = yield* Effect.exit(
          callTool(tools, "browser_click", { ref: "e4", navigate: "https://bad.example/" }, sessionID),
        )
        const read = yield* Effect.exit(callTool(tools, "browser_read", {}, sessionID))

        expect(secret(opened)).toBe(false)
        expect(Exit.isFailure(clicked)).toBe(true)
        expect(Exit.isFailure(read)).toBe(true)
        expect(secret(clicked)).toBe(false)
        expect(secret(read)).toBe(false)
        expect(calls(log).map((call) => call.name)).toEqual(["open", "click", "read"])
      }),
    ),
  )

  it.effect("a redirect to a denied site withholds the open that landed there", () =>
    Effect.scoped(
      Effect.gen(function* () {
        const { program } = fakeProgram()
        const sessionID = Session.ID.make("ses_redirect_denied")
        yield* newSession(sessionID)
        const tools = yield* register(program, DENIED)
        const asked = yield* responder("once")

        const opened = yield* Effect.exit(
          callTool(tools, "browser_open", { url: "https://ok.example/", redirect: "https://bad.example/" }, sessionID),
        )

        expect(Exit.isFailure(opened)).toBe(true)
        expect(JSON.stringify(opened)).not.toContain("SECRET-bad.example")
        // The open of the address asked; the landing site is denied, so it is refused without a question.
        expect(resources(asked)).toEqual(["browser_control:open:ok.example:443"])
      }),
    ),
  )

  it.effect("a pop-up of a denied site is refused when read, and the current tab's read is not", () =>
    Effect.scoped(
      Effect.gen(function* () {
        const { program } = fakeProgram()
        const sessionID = Session.ID.make("ses_popup_denied")
        yield* newSession(sessionID)
        const tools = yield* register(program, DENIED)
        yield* responder("once")

        yield* callTool(tools, "browser_open", { url: "https://ok.example/" }, sessionID)
        // The click opens a pop-up of the denied site in tab 2; tab 1 (the current tab) stays on the allowed site.
        const clicked = yield* callTool(tools, "browser_click", { ref: "e4", popup: "https://bad.example/" }, sessionID)
        const current = yield* callTool(tools, "browser_read", {}, sessionID)
        const popup = yield* Effect.exit(callTool(tools, "browser_read", { tab: "2" }, sessionID))

        expect(secret(clicked)).toBe(false)
        expect(JSON.stringify(current)).toContain("SECRET-ok.example")
        expect(secret(current)).toBe(false)
        expect(Exit.isFailure(popup)).toBe(true)
      }),
    ),
  )

  it.effect("history back to a site the user now asks about asks, and a refusal withholds its page", () =>
    Effect.scoped(
      Effect.gen(function* () {
        const { program } = fakeProgram()
        const sessionID = Session.ID.make("ses_back_ask")
        yield* newSession(sessionID)
        const tools = yield* register(program, [{ action: "browser_control", resource: "look:bad.example", effect: "ask" }])
        // Questions about reading: the open's page, then the click's check (bad.example is granted by the open, so every
        // page of the session is checked for it as a frame site), then the back's page. The back's is refused.
        let reading = 0
        yield* responder((request) => {
          if (!request.resources.includes("look")) return "once"
          reading += 1
          return reading === 3 ? "reject" : "once"
        })

        yield* callTool(tools, "browser_open", { url: "https://bad.example/" }, sessionID)
        yield* callTool(tools, "browser_click", { ref: "e4", navigate: "https://ok.example/" }, sessionID)
        const back = yield* Effect.exit(callTool(tools, "browser_back", {}, sessionID))

        expect(reading).toBe(3)
        expect(Exit.isFailure(back)).toBe(true)
        expect(JSON.stringify(back)).not.toContain("SECRET-bad.example")
      }),
    ),
  )

  it.effect("the tab list shows no title or text of a denied site, even one the current tab left", () =>
    Effect.scoped(
      Effect.gen(function* () {
        const { program } = fakeProgram()
        const sessionID = Session.ID.make("ses_tabs_denied")
        yield* newSession(sessionID)
        const tools = yield* register(program, DENIED)
        yield* responder("once")

        yield* callTool(tools, "browser_open", { url: "https://ok.example/" }, sessionID)
        yield* Effect.exit(callTool(tools, "browser_click", { ref: "e4", navigate: "https://bad.example/" }, sessionID))
        // The tab of the denied site is still open (tab 1); the listing names every tab's title and address.
        const listed = yield* Effect.exit(callTool(tools, "browser_tabs", {}, sessionID))

        expect(JSON.stringify(listed)).not.toContain("SECRET-bad.example")
      }),
    ),
  )

  it.effect("a failed call on a denied site answers no error text quoting its page", () =>
    Effect.scoped(
      Effect.gen(function* () {
        const { program } = fakeProgram()
        const sessionID = Session.ID.make("ses_error_denied")
        yield* newSession(sessionID)
        const tools = yield* register(program, DENIED)
        yield* responder("always")

        yield* callTool(tools, "browser_open", { url: "https://ok.example/" }, sessionID)
        yield* Effect.exit(callTool(tools, "browser_click", { ref: "e4", navigate: "https://bad.example/" }, sessionID))
        // The current tab is the denied site: its failure text quotes the page, and must not reach the model.
        const failed = yield* Effect.exit(callTool(tools, "browser_click", { ref: "e4", navigate: "fail-here" }, sessionID))

        expect(JSON.stringify(failed)).not.toContain("SECRET-bad.example")
      }),
    ),
  )

  it.effect("a frame of a granted denied site withholds the page it sits in", () =>
    Effect.scoped(
      Effect.gen(function* () {
        const { program } = fakeProgram()
        const sessionID = Session.ID.make("ses_frame_denied")
        yield* newSession(sessionID)
        const tools = yield* register(program, DENIED)
        yield* responder("once")

        // The site is granted (its open is allowed) but its page is refused: the grant stays for the session.
        const first = yield* Effect.exit(callTool(tools, "browser_open", { url: "https://bad.example/" }, sessionID))
        const framed = yield* Effect.exit(
          callTool(tools, "browser_open", { url: "https://ok.example/?frame=bad.example" }, sessionID),
        )

        expect(Exit.isFailure(first)).toBe(true)
        expect(Exit.isFailure(framed)).toBe(true)
        expect(frameSecret(framed)).toBe(false)
      }),
    ),
  )

  it.effect("browser_run stops at a click that lands on a denied site and reads nothing after it", () =>
    Effect.scoped(
      Effect.gen(function* () {
        const { program, log } = fakeProgram()
        const sessionID = Session.ID.make("ses_run_denied")
        yield* newSession(sessionID)
        const tools = yield* register(program, DENIED)
        yield* responder("once")

        const run = yield* callTool(
          tools,
          "browser_run",
          {
            steps: [
              { tool: "open", args: { url: "https://ok.example/" } },
              { tool: "click", args: { ref: "e4", navigate: "https://bad.example/" } },
            ],
          },
          sessionID,
        )

        expect(JSON.stringify(run)).not.toContain("SECRET-bad.example")
        expect(JSON.stringify(run)).toContain("click failed")
        expect(calls(log).map((call) => call.name)).toEqual(["open", "click"])
      }),
    ),
  )
})

describe("browser_run through the real Permission service", () => {
  it.effect("an effect step in a run still asks, and the run ends with one outline", () =>
    Effect.scoped(
      Effect.gen(function* () {
        const { program, log } = fakeProgram()
        const sessionID = Session.ID.make("ses_run_effect")
        yield* newSession(sessionID)
        const tools = yield* register(program)
        const asked = yield* responder("once")

        const result = (yield* callTool(
          tools,
          "browser_run",
          { steps: [{ tool: "open", args: { url: "https://run.example/" } }, { tool: "click", args: { ref: "e4" } }] },
          sessionID,
        )) as { output: string }

        expect(resources(asked)).toEqual(["browser_control:open:run.example:443", "browser_control:click:e4"])
        expect(calls(log).map((call) => call.name)).toEqual(["open", "click", "read"])
        expect(result.output).toContain("1 open ok\n2 click ok")
        expect(result.output).toContain("outline:")
      }),
    ),
  )

  it.effect("a denied step stops the run: later steps and the final read are not sent", () =>
    Effect.scoped(
      Effect.gen(function* () {
        const { program, log } = fakeProgram()
        const sessionID = Session.ID.make("ses_run_denied")
        yield* newSession(sessionID)
        const tools = yield* register(program, [{ action: "browser_control", resource: "click:*", effect: "deny" }])
        const asked = yield* responder("once")

        const result = (yield* callTool(
          tools,
          "browser_run",
          {
            steps: [
              { tool: "open", args: { url: "https://run.example/" } },
              { tool: "click", args: { ref: "e4" } },
              { tool: "press", args: { key: "Enter" } },
            ],
          },
          sessionID,
        )) as { output: string }

        expect(resources(asked)).toEqual(["browser_control:open:run.example:443"])
        expect(calls(log).map((call) => call.name)).toEqual(["open"])
        expect(result.output).toContain("2 click failed")
        expect(result.output).toContain("stopped")
        expect(result.output).not.toContain("outline:")
      }),
    ),
  )

  it.effect("the step limit holds, and only browser steps can run", () =>
    Effect.scoped(
      Effect.gen(function* () {
        const { program, log } = fakeProgram()
        const sessionID = Session.ID.make("ses_run_limits")
        yield* newSession(sessionID)
        const tools = yield* register(program)
        yield* responder("once")

        const tooMany = yield* Effect.exit(
          callTool(tools, "browser_run", { steps: Array.from({ length: 9 }, () => ({ tool: "tabs" })) }, sessionID),
        )
        expect(Exit.isFailure(tooMany)).toBe(true)
        const result = (yield* callTool(tools, "browser_run", { steps: [{ tool: "run" }, { tool: "tabs" }] }, sessionID)) as {
          output: string
        }

        expect(result.output).toContain("1 run: not a browser step; stopped")
        expect(calls(log)).toEqual([])
      }),
    ),
  )
})

/**
 * Answers the user's question of a handoff (the form that asks them to say done, or to cancel it), once, until the scope
 * closes. The user's answer is the only thing the test sends; the form is never read by the plugin.
 */
const handoffAnswer = (answer: "done" | "cancel") =>
  Effect.gen(function* () {
    const forms = yield* Form.Service
    const bus = yield* Bus.Service
    const asks = yield* Queue.unbounded<Form.ID>()
    const unsubscribe = yield* bus.listen((event) =>
      event.type === Form.Event.Created.type
        ? Queue.offer(asks, (event.data as { form: Form.Info }).form.id).pipe(Effect.asVoid)
        : Effect.void,
    )
    yield* Effect.addFinalizer(() => unsubscribe)
    yield* Queue.take(asks).pipe(
      Effect.flatMap((id) =>
        answer === "done" ? forms.reply({ id, answer: { done: "done" } }) : forms.cancel(id),
      ),
      Effect.forkScoped,
    )
  })

const HANDOFF_FIELD = "handoff"

describe("browser handoff through the real Permission and Form services", () => {
  it.effect("the user must accept even under an allow rule; the browser is held until done, then read once", () =>
    Effect.scoped(
      Effect.gen(function* () {
        const { program, log } = fakeProgram()
        const sessionID = Session.ID.make("ses_handoff_done")
        yield* newSession(sessionID)
        const tools = yield* register(program, [{ action: "browser_control", resource: "*", effect: "allow" }])
        const asked = yield* responder("once")
        yield* handoffAnswer("done")

        const output = yield* callTool(tools, "browser_handoff", { reason: "sign in by hand" }, sessionID)

        // Forced to ask: an allow rule does not answer the handoff for the user.
        expect(resources(asked)).toEqual(["browser_control:handoff"])
        expect(events(log).map((event) => (event.kind === "handoff" ? `held:${event.held}` : `${event.kind}:${event.kind === "call" ? event.name : ""}`))).toEqual([
          "held:true",
          "held:false",
          "call:read",
        ])
        expect(output.output).toContain("SECRET-")
      }),
    ),
  )

  it.effect("a cancelled question gives the browser back at once and reads nothing", () =>
    Effect.scoped(
      Effect.gen(function* () {
        const { program, log } = fakeProgram()
        const sessionID = Session.ID.make("ses_handoff_cancel")
        yield* newSession(sessionID)
        const tools = yield* register(program)
        yield* responder("once")
        yield* handoffAnswer("cancel")

        const output = yield* callTool(tools, "browser_handoff", { reason: "captcha" }, sessionID)

        expect(output.output).toContain("Nothing was read")
        expect(events(log).map((event) => (event.kind === "handoff" ? `held:${event.held}` : event.kind))).toEqual([
          "held:true",
          "held:false",
        ])
      }),
    ),
  )

  // The user reads the question, so it must say plainly who asks, and the model's reason must be marked as its own
  // words and be plain text (no control characters, escape codes, line breaks or bidi overrides).
  it.effect("the handoff question says the agent asks, and shows its reason as plain text", () =>
    Effect.scoped(
      Effect.gen(function* () {
        const { program } = fakeProgram()
        const sessionID = Session.ID.make("ses_handoff_words")
        yield* newSession(sessionID)
        const forms = yield* Form.Service
        const bus = yield* Bus.Service
        const asks = yield* Queue.unbounded<Form.Info>()
        const unsubscribe = yield* bus.listen((event) =>
          event.type === Form.Event.Created.type
            ? Queue.offer(asks, (event.data as { form: Form.Info }).form).pipe(Effect.asVoid)
            : Effect.void,
        )
        yield* Effect.addFinalizer(() => unsubscribe)
        const tools = yield* register(program)
        yield* responder("once")
        const seen = yield* Queue.unbounded<Form.Info>()
        yield* Queue.take(asks).pipe(
          Effect.flatMap((form) => Queue.offer(seen, form).pipe(Effect.andThen(forms.cancel(form.id)))),
          Effect.forkScoped,
        )

        yield* callTool(tools, "browser_handoff", { reason: "Sign in\u001b[31m now\u0007\n\u202e<b>\u2066x" }, sessionID)

        const form = yield* Queue.take(seen)
        expect(form.title).toBe("The agent asks you to take over the browser")
        const text = form.fields.map((field) => `${field.title} ${field.description ?? ""}`).join("\n")
        expect(text).toContain("The agent's own words")
        expect(text).toContain('"Sign in now <b>x"')
        // eslint-disable-next-line no-control-regex
        expect(text).not.toMatch(/[\u0000-\u001f\u007f-\u009f\u202a-\u202e\u2066-\u2069]/)
        expect(text).not.toContain("[31m")
      }),
    ),
  )

  // A defect (not a typed failure or an interrupt) from the question must still give the browser back: it is held.
  it.effect("a question that dies gives the browser back and reads nothing", () =>
    Effect.scoped(
      Effect.gen(function* () {
        const { program, log } = fakeProgram()
        const sessionID = Session.ID.make("ses_handoff_defect")
        yield* newSession(sessionID)
        const forms = yield* Form.Service
        const dying = Form.Service.of({ ...forms, ask: () => Effect.die(new Error("the form broke")) })
        const tools = yield* register(program).pipe(Effect.provideService(Form.Service, dying))
        yield* responder("once")

        const exit = yield* callTool(tools, "browser_handoff", { reason: "sign in" }, sessionID).pipe(Effect.exit)

        expect(Exit.isFailure(exit)).toBe(true)
        expect(events(log).map((event) => (event.kind === "handoff" ? `held:${event.held}` : event.kind))).toEqual([
          "held:true",
          "held:false",
        ])
      }),
    ),
  )

  it.effect("with no person present the handoff is refused and the browser is not held", () =>
    Effect.scoped(
      Effect.gen(function* () {
        const { program, log } = fakeProgram()
        const sessionID = Session.ID.make("ses_handoff_unattended")
        yield* newSession(sessionID)
        const tools = yield* register(program, [{ action: "browser_control", resource: "*", effect: "allow" }])
        const asked = yield* responder("once")

        const exit = yield* callTool(tools, "browser_handoff", { reason: "sign in" }, sessionID).pipe(
          Effect.provideService(Permission.Unattended, []),
          Effect.exit,
        )

        expect(Exit.isFailure(exit)).toBe(true)
        expect(asked).toEqual([])
        expect(events(log)).toEqual([])
      }),
    ),
  )

  it.effect("a deny rule for the handoff wins, and nothing is asked or held", () =>
    Effect.scoped(
      Effect.gen(function* () {
        const { program, log } = fakeProgram()
        const sessionID = Session.ID.make("ses_handoff_deny")
        yield* newSession(sessionID)
        const tools = yield* register(program, [{ action: "browser_control", resource: HANDOFF_FIELD, effect: "deny" }])
        const asked = yield* responder("once")

        const exit = yield* callTool(tools, "browser_handoff", { reason: "sign in" }, sessionID).pipe(Effect.exit)

        expect(Exit.isFailure(exit)).toBe(true)
        expect(asked).toEqual([])
        expect(events(log)).toEqual([])
      }),
    ),
  )

  it.effect("a refused handoff holds nothing", () =>
    Effect.scoped(
      Effect.gen(function* () {
        const { program, log } = fakeProgram()
        const sessionID = Session.ID.make("ses_handoff_refused")
        yield* newSession(sessionID)
        const tools = yield* register(program)
        const asked = yield* responder("reject")

        const exit = yield* callTool(tools, "browser_handoff", { reason: "sign in" }, sessionID).pipe(Effect.exit)

        expect(Exit.isFailure(exit)).toBe(true)
        expect(resources(asked)).toEqual(["browser_control:handoff"])
        expect(events(log)).toEqual([])
      }),
    ),
  )

  it.effect("a handoff with no reason is refused before any question", () =>
    Effect.scoped(
      Effect.gen(function* () {
        const { program, log } = fakeProgram()
        const sessionID = Session.ID.make("ses_handoff_empty")
        yield* newSession(sessionID)
        const tools = yield* register(program)
        const asked = yield* responder("once")

        const exit = yield* callTool(tools, "browser_handoff", { reason: "   " }, sessionID).pipe(Effect.exit)

        expect(Exit.isFailure(exit)).toBe(true)
        expect(asked).toEqual([])
        expect(events(log)).toEqual([])
      }),
    ),
  )
})

// The handoff question cannot be answered in advance: not by the model's own input, a wildcard allow, or auto-all.
describe("browser handoff cannot be answered in advance", () => {
  it.effect("a model that passes an answer in the tool input is still asked, and nothing is held", () =>
    Effect.scoped(
      Effect.gen(function* () {
        const { program, log } = fakeProgram()
        const sessionID = Session.ID.make("ses_handoff_model_answer")
        yield* newSession(sessionID)
        const tools = yield* register(program, [{ action: "browser_control", resource: "*", effect: "allow" }])
        const asked = yield* responder("reject")

        const exit = yield* callTool(
          tools,
          "browser_handoff",
          { reason: "sign in", done: "done", answer: { done: "done" }, handoff: true },
          sessionID,
        ).pipe(Effect.exit)

        expect(Exit.isFailure(exit)).toBe(true)
        expect(resources(asked)).toEqual(["browser_control:handoff"])
        expect(events(log)).toEqual([])
      }),
    ),
  )

  it.effect("a wildcard allow rule (allow *) does not answer the handoff", () =>
    Effect.scoped(
      Effect.gen(function* () {
        const { program, log } = fakeProgram()
        const sessionID = Session.ID.make("ses_handoff_allow_star")
        yield* newSession(sessionID)
        const tools = yield* register(program, [{ action: "*", resource: "*", effect: "allow" }])
        const asked = yield* responder("reject")

        const exit = yield* callTool(tools, "browser_handoff", { reason: "sign in" }, sessionID).pipe(Effect.exit)

        expect(Exit.isFailure(exit)).toBe(true)
        expect(resources(asked)).toEqual(["browser_control:handoff"])
        expect(events(log)).toEqual([])
      }),
    ),
  )

  it.effect("auto-all mode does not answer the handoff", () =>
    Effect.scoped(
      Effect.gen(function* () {
        const { program, log } = fakeProgram()
        const sessionID = Session.ID.make("ses_handoff_auto_all")
        yield* newSession(sessionID, "auto-all" as never)
        const tools = yield* register(program)
        const asked = yield* responder("reject")

        const exit = yield* callTool(tools, "browser_handoff", { reason: "sign in" }, sessionID).pipe(Effect.exit)

        expect(Exit.isFailure(exit)).toBe(true)
        expect(resources(asked)).toEqual(["browser_control:handoff"])
        expect(events(log)).toEqual([])
      }),
    ),
  )
})

// The sign-in tool: a fake keychain (the real one is never used here) and a fake password.
const SIGN_IN_SITE = "https://shop.example"
const SIGN_IN_PASSWORD = "fake-pass-7731"

class CountingStore extends InMemoryKeychainStore {
  reads = 0
  override get(key: string) {
    this.reads++
    return super.get(key)
  }
}

// The test-only switch of the sign-in tool is on here only (see signInSwitch); the product keeps it off.
describe("browser sign-in through the real Permission service", () => {
  const previous = BrowserControlTools.signInSwitch.enabled
  beforeAll(() => {
    BrowserControlTools.signInSwitch.enabled = true
  })
  afterAll(() => {
    BrowserControlTools.signInSwitch.enabled = previous
  })
  const swapStore = (store: CountingStore) =>
    Effect.acquireRelease(
      Effect.sync(() => {
        const original = BrowserControlTools.signInStore.make
        BrowserControlTools.signInStore.make = () => store
        return original
      }),
      (original) => Effect.sync(() => void (BrowserControlTools.signInStore.make = original)),
    )

  it.effect(
    "the question is asked even under an allow rule; the password reaches the program only after the answer",
    () =>
      Effect.scoped(
        Effect.gen(function* () {
          const { program, log } = fakeProgram()
          const store = new CountingStore()
          yield* Effect.promise(() => saveLogin(store, SIGN_IN_SITE, { password: SIGN_IN_PASSWORD }))
          store.reads = 0
          yield* swapStore(store)
          const sessionID = Session.ID.make("ses_sign_in_ask")
          yield* newSession(sessionID)
          const tools = yield* register(program, [{ action: "browser_control", resource: "*", effect: "allow" }], {
            sign_in: true,
          })
          const asked = yield* responder("once")

          const output = yield* callTool(tools, "browser_sign_in", { origin: SIGN_IN_SITE }, sessionID)

          expect(resources(asked)).toEqual([`browser_control:sign-in:${SIGN_IN_SITE}`])
          expect(events(log)).toEqual([{ kind: "login", origin: SIGN_IN_SITE, password: SIGN_IN_PASSWORD }])
          expect(output.output).toBe("filled")
          expect(output.output).not.toContain(SIGN_IN_PASSWORD)
        }),
      ),
  )

  it.effect("a deny rule wins: nothing is asked, the keychain is not read and the program gets no password", () =>
    Effect.scoped(
      Effect.gen(function* () {
        const { program, log } = fakeProgram()
        const store = new CountingStore()
        yield* Effect.promise(() => saveLogin(store, SIGN_IN_SITE, { password: SIGN_IN_PASSWORD }))
        store.reads = 0
        yield* swapStore(store)
        const sessionID = Session.ID.make("ses_sign_in_deny")
        yield* newSession(sessionID)
        const tools = yield* register(program, [{ action: "browser_control", resource: "*", effect: "deny" }], {
          sign_in: true,
        })
        const asked = yield* responder("once")

        const exit = yield* callTool(tools, "browser_sign_in", { origin: SIGN_IN_SITE }, sessionID).pipe(Effect.exit)

        expect(Exit.isFailure(exit)).toBe(true)
        expect(asked).toEqual([])
        expect(store.reads).toBe(0)
        expect(events(log)).toEqual([])
      }),
    ),
  )

  it.effect("a plain http address is refused before any question", () =>
    Effect.scoped(
      Effect.gen(function* () {
        const { program, log } = fakeProgram()
        const sessionID = Session.ID.make("ses_sign_in_http")
        yield* newSession(sessionID)
        const tools = yield* register(program, [], { sign_in: true })
        const asked = yield* responder("once")

        const exit = yield* callTool(tools, "browser_sign_in", { origin: "http://shop.example" }, sessionID).pipe(
          Effect.exit,
        )

        expect(Exit.isFailure(exit)).toBe(true)
        expect(asked).toEqual([])
        expect(events(log)).toEqual([])
      }),
    ),
  )

  it.effect("the tool is offered only when the user's own setting turns it on", () =>
    Effect.scoped(
      Effect.gen(function* () {
        const { program } = fakeProgram()
        const off = yield* register(program)
        expect(off.has("browser_sign_in")).toBe(false)
        const on = yield* register(program, [], { sign_in: true })
        expect(on.has("browser_sign_in")).toBe(true)
      }),
    ),
  )
})

// The real program, built with the test-only feature `sign-in-test-only` (never a default build). The sign-in tool
// fills a local page through the real program with a fake keychain and fake passwords. Skipped otherwise.
describe.skipIf(process.env.YUKIOSHI_SIGN_IN_TEST_BROWSER === undefined)("browser_sign_in with the real program", () => {
  const previous = BrowserControlTools.signInSwitch.enabled
  beforeAll(() => {
    BrowserControlTools.signInSwitch.enabled = true
  })
  afterAll(() => {
    BrowserControlTools.signInSwitch.enabled = previous
  })

  const USER = "fake.user@example.test"
  const swapStore = (store: CountingStore) =>
    Effect.acquireRelease(
      Effect.sync(() => {
        const original = BrowserControlTools.signInStore.make
        BrowserControlTools.signInStore.make = () => store
        return original
      }),
      (original) => Effect.sync(() => void (BrowserControlTools.signInStore.make = original)),
    )
  const PAGE = `<!doctype html><title>Sign in</title><h1 id="state">Sign in</h1><form><input type="text" name="user" autocomplete="username"><input type="password" id="pw" name="pw" autocomplete="current-password"></form><script>document.getElementById('pw').addEventListener('input', (e) => { document.getElementById('state').textContent = 'typed ' + e.target.value.length; });</script>`

  it.effect("fills the username and the password of a local page; neither shows in any answer", () =>
    Effect.scoped(
      Effect.gen(function* () {
        const program = process.env.YUKIOSHI_SIGN_IN_TEST_BROWSER!
        const server = Bun.serve({
          hostname: "127.0.0.1",
          port: 0,
          fetch: () => new Response(PAGE, { headers: { "content-type": "text/html" } }),
        })
        yield* Effect.addFinalizer(() => Effect.sync(() => void server.stop(true)))
        const origin = `http://127.0.0.1:${server.port}`
        const store = new CountingStore()
        yield* Effect.promise(() => saveLogin(store, origin, { username: USER, password: SIGN_IN_PASSWORD }))
        store.reads = 0
        yield* swapStore(store)
        const sessionID = Session.ID.make("ses_sign_in_real")
        yield* newSession(sessionID)
        const tools = yield* register(program, [{ action: "browser_control", resource: "*", effect: "allow" }], {
          sign_in: true,
        })
        yield* responder("once")

        const opened = yield* callTool(
          tools,
          "browser_run",
          { steps: [{ tool: "open", args: { url: `${origin}/login` } }] },
          sessionID,
        )
        const answer = yield* callTool(tools, "browser_sign_in", { origin }, sessionID)
        const read = yield* callTool(tools, "browser_run", { steps: [{ tool: "read" }] }, sessionID)

        expect(answer.output).toBe("filled")
        expect(read.output).toContain("typed 14")
        const everything = `${opened.output}\n${answer.output}\n${read.output}`
        expect(everything).not.toContain(USER)
        expect(everything).not.toContain(SIGN_IN_PASSWORD)
        expect(store.reads).toBe(1)
      }),
    ),
    120_000,
  )
})

// A non-interactive run (run, batch, scheduled or background job) has no person to accept the handoff. Its ask is
// refused before any take request: a run without --auto rejects a required ask, and an unattended job is refused by
// the Unattended rules. Either way the step ends with the clear message, and the fake program hears nothing.
describe("browser handoff in a run that cannot ask a person", () => {
  it.effect("a rejected ask (run without --auto) sends no take request and says a user is needed", () =>
    Effect.scoped(
      Effect.gen(function* () {
        const { program, log } = fakeProgram()
        const sessionID = Session.ID.make("ses_handoff_run")
        yield* newSession(sessionID)
        const tools = yield* register(program, [{ action: "browser_control", resource: "*", effect: "allow" }])
        const asked = yield* responder("reject")

        const error = yield* callTool(tools, "browser_handoff", { reason: "sign in" }, sessionID).pipe(Effect.flip)

        expect(resources(asked)).toEqual(["browser_control:handoff"])
        expect(asked[0]!.metadata?.required).toBe(true)
        expect(String((error as { message?: unknown }).message)).toContain("A user at the screen is needed")
        expect(events(log)).toEqual([])
      }),
    ),
  )

  it.effect("an unattended job (no person present) gets the same message and sends no take request", () =>
    Effect.scoped(
      Effect.gen(function* () {
        const { program, log } = fakeProgram()
        const sessionID = Session.ID.make("ses_handoff_job")
        yield* newSession(sessionID)
        const tools = yield* register(program, [{ action: "browser_control", resource: "*", effect: "allow" }])
        const asked = yield* responder("once")

        const error = yield* callTool(tools, "browser_handoff", { reason: "sign in" }, sessionID).pipe(
          Effect.provideService(Permission.Unattended, []),
          Effect.flip,
        )

        expect(asked).toEqual([])
        expect(String((error as { message?: unknown }).message)).toContain("A user at the screen is needed")
        expect(events(log)).toEqual([])
      }),
    ),
  )
})
