import { describe, expect } from "bun:test"
import { DateTime, Effect, Layer, Schema } from "effect"
import { Bus } from "@yukioshi/core/bus"
import { Config } from "@yukioshi/core/config"
import { Database } from "@yukioshi/core/database/database"
import { Location } from "@yukioshi/core/location"
import { Plugin } from "@yukioshi/core/plugin"
import { PluginHost } from "@yukioshi/core/plugin/host"
import { Project } from "@yukioshi/core/project"
import { ProjectTable } from "@yukioshi/core/project/sql"
import { AbsolutePath } from "@yukioshi/core/schema"
import { Session } from "@yukioshi/core/session"
import { SessionMessage } from "@yukioshi/core/session/message"
import { SessionSearch } from "@yukioshi/core/session/search"
import { SessionSearchIndex } from "@yukioshi/core/session/search-index"
import { SessionMessageTable, SessionTable } from "@yukioshi/core/session/sql"
import { Tool } from "@yukioshi/core/tool"
import { SessionSearchTools } from "@yukioshi/core/tool/plugin/session-search"
import { Document, Event, Info } from "@yukioshi/schema/config"
import { ConfigExperimental } from "@yukioshi/schema/config/experimental"
import { testEffect } from "./lib/effect"
import { drain } from "./lib/clock"
import { codeModeListings, executeTool, toolIdentity } from "./lib/tool"
import { makePluginTestLayer } from "./plugin/fixture"

const callerSession = Session.ID.make("ses_caller")
const targetSession = Session.ID.make("ses_target")
const targetMessage = SessionMessage.ID.make("msg_target")
const encode = Schema.encodeSync(SessionMessage.Info)

const documents = (on?: boolean) =>
  on === undefined
    ? []
    : [new Document({ type: "document", info: new Info({ experimental: new ConfigExperimental.Info({ sqlite_fts: on }) }) })]

const it = testEffect(SessionSearch.layer.pipe(Layer.provideMerge(makePluginTestLayer())))

const paths = (registry: Tool.Interface) =>
  registry
    .snapshot()
    .pipe(
      Effect.map((snapshot) =>
        snapshot.codeModeCatalog ? codeModeListings(snapshot.codeModeCatalog).map((tool) => tool.path) : [],
      ),
    )

const runCode = (registry: Tool.Interface, code: string) =>
  executeTool(registry, {
    sessionID: callerSession,
    ...toolIdentity,
    call: { type: "tool-call", id: `call-${code.length}`, name: "execute", input: { code } },
  })

describe("SessionSearchTools", () => {
  it.live("registers session_search and session_read only when sqlite_fts is enabled, and reloads on config.updated", () =>
    Effect.gen(function* () {
      const bus = yield* Bus.Service
      const config = yield* Config.Test
      const plugins = yield* Plugin.Service
      const tools = yield* Tool.Service
      yield* config.setEntries(documents(false))
      yield* bus.publish(Event.Updated, {})
      yield* SessionSearchTools.Plugin.effect(yield* PluginHost.make(plugins, "test"))
      const off = Date.now() + 5_000
      while ((yield* paths(tools)).includes("opencode.session.search") && Date.now() < off) {
        yield* Effect.sleep("5 millis")
      }

      expect(yield* paths(tools)).not.toContain("opencode.session.search")
      expect(yield* paths(tools)).not.toContain("opencode.session.read")

      yield* config.setEntries(documents(true))
      yield* bus.publish(Event.Updated, {})
      const deadline = Date.now() + 5_000
      while (!(yield* paths(tools)).includes("opencode.session.search") && Date.now() < deadline) {
        yield* Effect.sleep("5 millis")
      }

      expect(yield* paths(tools)).toContain("opencode.session.search")
      expect(yield* paths(tools)).toContain("opencode.session.read")

      const listed = yield* tools.list()
      const searchTool = listed.find((def) => def.name === "search")
      const readTool = listed.find((def) => def.name === "read")
      expect(searchTool?.options?.namespace).toBe("opencode.session")
      expect(searchTool?.options?.codemode).toEqual({ idempotent: true })
      expect(readTool?.options?.namespace).toBe("opencode.session")
      expect(readTool?.options?.codemode).toEqual({ idempotent: true })
    }),
  )

  it.effect("executes session_search and session_read through Code Mode", () =>
    Effect.gen(function* () {
      const db = (yield* Database.Service).db
      const config = yield* Config.Test
      const plugins = yield* Plugin.Service
      const tools = yield* Tool.Service
      const location = yield* Location.Service

      const elsewhere = Project.ID.make("prj_elsewhere")
      yield* db
        .insert(ProjectTable)
        .values([
          { id: location.project.id, worktree: AbsolutePath.make(location.directory), sandboxes: [] },
          { id: elsewhere, worktree: AbsolutePath.make("/elsewhere"), sandboxes: [] },
        ])
        .onConflictDoNothing()
        .run()
        .pipe(Effect.orDie)
      yield* db
        .insert(SessionTable)
        .values({
          id: Session.ID.make("ses_elsewhere"),
          project_id: elsewhere,
          slug: "elsewhere",
          directory: "/elsewhere",
          title: "Walrus elsewhere",
          version: "test",
          time_created: 1_700_000_000_000,
          time_updated: 1_700_000_000_000,
        })
        .run()
        .pipe(Effect.orDie)
      // The session that runs the search is in the same project and matches too, but it is never a result.
      yield* db
        .insert(SessionTable)
        .values({
          id: callerSession,
          project_id: location.project.id,
          slug: "caller",
          directory: "/project",
          title: "Walrus caller",
          version: "test",
          time_created: 1_700_000_000_000,
          time_updated: 1_900_000_000_000,
        })
        .run()
        .pipe(Effect.orDie)
      yield* db
        .insert(SessionTable)
        .values({
          id: targetSession,
          project_id: location.project.id,
          slug: "target",
          directory: "/project",
          title: "Walrus notes",
          version: "test",
          time_created: 1_700_000_000_000,
          time_updated: 1_800_000_000_000,
        })
        .run()
        .pipe(Effect.orDie)
      const message = SessionMessage.User.make({
        id: targetMessage,
        type: "user",
        text: "We decided on compact walrus layout",
        time: { created: DateTime.makeUnsafe(1_700_000_000_000) },
      })
      const { id: _, type, ...data } = encode(message)
      yield* db
        .insert(SessionMessageTable)
        .values({
          id: targetMessage,
          session_id: targetSession,
          type,
          seq: 1,
          time_created: 1_700_000_000_000,
          time_updated: 1_700_000_000_000,
          data,
        })
        .run()
        .pipe(Effect.orDie)
      // Older matches must not push a newer match out of the results.
      const archived = Array.from({ length: 25 }, (_, index) => ({
        id: Session.ID.make(`ses_archive_${index}`),
        project_id: location.project.id,
        slug: `archive-${index}`,
        directory: "/project",
        title: `Ocelot archive ${index}`,
        version: "test",
        time_created: 1_600_000_000_000,
        time_updated: 1_600_000_000_000,
      }))
      yield* db.insert(SessionTable).values(archived).run().pipe(Effect.orDie)
      yield* db
        .insert(SessionTable)
        .values({
          id: Session.ID.make("ses_recent_ocelot"),
          project_id: location.project.id,
          slug: "recent-ocelot",
          directory: "/project",
          title: "Ocelot recent",
          version: "test",
          time_created: 1_800_000_000_000,
          time_updated: 1_800_000_000_000,
        })
        .run()
        .pipe(Effect.orDie)
      yield* SessionSearchIndex.ensure(db)
      while (!(yield* SessionSearchIndex.buildChunk(db)).done) {}

      yield* config.setEntries(documents(true))
      const bus = yield* Bus.Service
      yield* bus.publish(Event.Updated, {})
      yield* drain
      yield* SessionSearchTools.Plugin.effect(yield* PluginHost.make(plugins, "test"))

      // Defaults to the caller's project; scope: "all" widens it.
      const searched = yield* runCode(tools, `return await tools.opencode.session.search({ query: "walrus" })`)
      expect(searched.status).toBe("completed")
      const scoped = JSON.parse(searched.content?.[0]?.type === "text" ? searched.content[0].text : "")
      expect(scoped.results.map((r: { sessionID: string }) => r.sessionID)).toEqual([targetSession])
      const everywhere = yield* runCode(tools, `return await tools.opencode.session.search({ query: "walrus", scope: "all" })`)
      const all = JSON.parse(everywhere.content?.[0]?.type === "text" ? everywhere.content[0].text : "")
      expect(all.results.map((r: { sessionID: string }) => r.sessionID).toSorted()).toEqual(["ses_elsewhere", targetSession].toSorted())
      const recent = yield* runCode(
        tools,
        `return await tools.opencode.session.search({ query: "walrus", scope: "all", updatedAfter: "2026-12-01T00:00:00Z", updatedBefore: "2027-02-01T00:00:00Z" })`,
      )
      expect(recent.status).toBe("completed")
      const recentResults = JSON.parse(recent.content?.[0]?.type === "text" ? recent.content[0].text : "")
      expect(recentResults.results.map((r: { sessionID: string }) => r.sessionID)).toEqual([targetSession])

      const recentOcelot = yield* runCode(
        tools,
        `return await tools.opencode.session.search({ query: "ocelot", updatedAfter: "2026-12-01T00:00:00Z" })`,
      )
      expect(recentOcelot.status).toBe("completed")
      const ocelotResults = JSON.parse(recentOcelot.content?.[0]?.type === "text" ? recentOcelot.content[0].text : "")
      expect(ocelotResults.results.map((r: { sessionID: string }) => r.sessionID)).toEqual(["ses_recent_ocelot"])

      const read = yield* runCode(
        tools,
        `return await tools.opencode.session.read({ sessionID: ${JSON.stringify(targetSession)}, messageID: ${JSON.stringify(targetMessage)} })`,
      )
      expect(read.status).toBe("completed")
      expect(JSON.parse(read.content?.[0]?.type === "text" ? read.content[0].text : "")).toMatchObject({
        session: { sessionID: targetSession },
        messages: [{ messageID: targetMessage, text: "We decided on compact walrus layout" }],
      })
    }),
  )
})
