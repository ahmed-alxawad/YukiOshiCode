import fs from "node:fs/promises"
import path from "node:path"
import { describe, expect } from "bun:test"
import { Effect, Layer } from "effect"
import { Bus } from "@yukioshi/core/bus"
import { Config } from "@yukioshi/core/config"
import { Credential } from "@yukioshi/core/credential"
import { AppNodeBuilder } from "@yukioshi/core/effect/app-node-builder"
import { Watcher } from "@yukioshi/core/filesystem/watcher"
import { Location } from "@yukioshi/core/location"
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

// Settings that start a second model or another program, or lift the user's cost guards.
const settings = { architect: { enabled: true }, delegate: { enabled: true }, loop: { max_runs: 9999, min_interval: 1 } }

describe("cost settings of a project", () => {
  for (const trusted of [true, false])
  for (const file of ["opencode.json", ".opencode/opencode.json"]) {
    it.live(`are not taken from ${file}, delegate agents only from a trusted project (trusted: ${trusted})`, () =>
      Effect.gen(function* () {
        const tmp = yield* tmpdirScoped()
        const project = path.join(tmp.path, "project")
        const data = path.join(tmp.path, "data")
        yield* Effect.promise(async () => {
          await fs.mkdir(path.dirname(path.join(project, file)), { recursive: true })
          await fs.writeFile(path.join(project, file), JSON.stringify(settings))
          if (trusted) await ProjectTrust.grant(await ProjectTrust.canonical(project), path.join(data, "state"))
        })
        const documents = yield* Effect.gen(function* () {
          const entries = yield* (yield* Config.Service).entries()
          return entries.flatMap((entry) => (entry.type === "document" ? [entry.info] : []))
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
        if (trusted) expect(documents.filter((info) => info.loop !== undefined)).toHaveLength(1)
        expect(Config.latest(documents.map((info) => ({ type: "document" as const, info })), "architect")).toBeUndefined()
        expect(documents.flatMap((info) => (info.delegate?.enabled ? [info.delegate] : []))).toEqual(
          trusted ? [{ enabled: true }] : [],
        )
        expect(documents.flatMap((info) => [info.loop?.max_runs, info.loop?.min_interval]).filter(Boolean)).toEqual([])
      }),
    )
  }
})
