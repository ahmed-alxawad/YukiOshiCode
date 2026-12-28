import fs from "node:fs/promises"
import path from "node:path"
import { describe, expect } from "bun:test"
import { Effect, Layer } from "effect"
import { Bus } from "@yukioshi/core/bus"
import { Config } from "@yukioshi/core/config"
import { ConfigUntrusted } from "@yukioshi/core/config/untrusted"
import { Credential } from "@yukioshi/core/credential"
import { AppNodeBuilder } from "@yukioshi/core/effect/app-node-builder"
import { Watcher } from "@yukioshi/core/filesystem/watcher"
import { Location } from "@yukioshi/core/location"
import { DEFAULT_EXECUTION_TIMEOUT } from "@yukioshi/core/mcp/client"
import { ProjectTrust } from "@yukioshi/core/project/trust"
import { AbsolutePath } from "@yukioshi/core/schema"
import { WellKnown } from "@yukioshi/core/wellknown"
import { Global } from "@yukioshi/util/global"
import { LayerNode } from "@yukioshi/util/effect/layer-node"
import { emptyCredentialNode, emptyWellknownNode } from "../fixture/config-nodes"
import { location } from "../fixture/location"
import { tmpdirScoped } from "../fixture/tmpdir"
import { testEffect } from "../lib/effect"

const it = testEffect(Layer.empty)

/** The limit of a tool call that the loaded documents give, merged as the MCP plugin merges them. */
const execution = (input: { user?: number; project: number; file?: string; trusted?: boolean }) =>
  Effect.gen(function* () {
    const tmp = yield* tmpdirScoped()
    const project = path.join(tmp.path, "project")
    const data = path.join(tmp.path, "data")
    const file = path.join(project, input.file ?? "opencode.json")
    const settings = (value?: number) => JSON.stringify(value ? { mcp: { timeout: { execution: value } } } : {})
    yield* Effect.promise(async () => {
      await fs.mkdir(path.dirname(file), { recursive: true })
      await fs.mkdir(path.join(data, "config"), { recursive: true })
      await fs.writeFile(file, settings(input.project))
      await fs.writeFile(path.join(data, "config", "opencode.json"), settings(input.user))
      if (input.trusted)
        await ProjectTrust.grant(await ProjectTrust.canonical(project), path.join(data, "state"))
    })
    return yield* Effect.gen(function* () {
      const entries = yield* (yield* Config.Service).entries()
      return Object.assign(
        {},
        ...entries.flatMap((entry) => (entry.type === "document" ? [entry.info.mcp?.timeout ?? {}] : [])),
      ).execution as number | undefined
    }).pipe(
      Effect.provide(
        AppNodeBuilder.build(LayerNode.group([Config.node, Bus.node]), [
          Config.node.replace(Config.configured({ system: false })),
          Location.node.replace(
            Layer.succeed(
              Location.Service,
              Location.Service.of(
                location({ directory: AbsolutePath.make(project) }, { projectDirectory: AbsolutePath.make(project) }),
              ),
            ),
          ),
          Global.node.replace(
            Global.layerWith({
              config: path.join(data, "config"),
              home: path.join(data, "home"),
              state: path.join(data, "state"),
            }),
          ),
          Credential.node.replace(emptyCredentialNode),
          WellKnown.node.replace(emptyWellknownNode),
          Watcher.node.replace(Watcher.testLayer),
        ]),
      ),
    )
  })

describe("MCP execution timeout of a project", () => {
  for (const file of ["opencode.json", ".opencode/opencode.json"]) {
    it.live(`${file} can only shorten a call while untrusted`, () =>
      Effect.gen(function* () {
        expect(ConfigUntrusted.EXECUTION_CEILING).toBe(DEFAULT_EXECUTION_TIMEOUT)
        const hours = 12 * 60 * 60 * 1_000
        expect(yield* execution({ file, project: hours })).toBe(DEFAULT_EXECUTION_TIMEOUT)
        expect(yield* execution({ file, project: 5_000 })).toBe(5_000)
        expect(yield* execution({ file, user: 1_000, project: 5_000 })).toBe(1_000)
        expect(yield* execution({ file, user: hours * 2, project: hours })).toBe(hours)
        expect(yield* execution({ file, user: 1_000, project: hours, trusted: true })).toBe(hours)
      }),
    )
  }
})
