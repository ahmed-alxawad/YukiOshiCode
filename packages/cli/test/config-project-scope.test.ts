import { NodeFileSystem } from "@effect/platform-node"
import { Global } from "@yukioshi/util/global"
import { Effect } from "effect"
import { expect, test } from "bun:test"
import path from "path"
import { Config } from "../src/config"
import { tmpdir } from "./fixture/tmpdir"

// The TUI settings are read from the user's own cli.json (or YUKIOSHI_TUI_CONFIG) only. A project's yukioshi.json
// is never read here, so a project cannot switch on a TUI setting such as agent_checkins.
test("a project's yukioshi.json cannot switch on agent_checkins in the TUI settings", async () => {
  await using user = await tmpdir()
  await using project = await tmpdir()
  await Bun.write(path.join(project.path, "yukioshi.json"), JSON.stringify({ agent_checkins: { enabled: true } }))

  const settings = await Effect.runPromise(
    Config.Service.use((service) => service.get()).pipe(
      Effect.provide(Config.layer),
      Effect.provide(Global.layerWith({ config: user.path, state: user.path })),
      Effect.provide(NodeFileSystem.layer),
    ),
  )

  expect(settings.agent_checkins).toBeUndefined()
})
