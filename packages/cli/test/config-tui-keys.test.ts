import { NodeFileSystem } from "@effect/platform-node"
import { Global } from "@yukioshi/util/global"
import { Effect } from "effect"
import { expect, test } from "bun:test"
import path from "path"
import { Config } from "../src/config"
import { tmpdir } from "./fixture/tmpdir"

const load = (directory: string) =>
  Effect.runPromise(
    Config.Service.use((service) => service.get()).pipe(
      Effect.provide(Config.layer),
      Effect.provide(Global.layerWith({ config: directory, state: directory })),
      Effect.provide(NodeFileSystem.layer),
    ),
  )

const source = `{
  // my settings
  "theme": "tokyonight",
  "keybinds": { "app_exit": "ctrl+q" },
  "tui": { "scroll_speed": 3, "diff_style": "stacked" },
  "model": "acme/one"
}
`

for (const name of ["yukioshi.json", "yukioshi.jsonc"])
  test(`takes over the TUI keys of ${name} and leaves the file as it is`, async () => {
    await using directory = await tmpdir()
    const file = path.join(directory.path, name)
    await Bun.write(file, source)

    expect(await load(directory.path)).toMatchObject({
      theme: { name: "tokyonight" },
      keybinds: { "app.exit": "ctrl+q" },
      scroll: { speed: 3 },
    })
    expect(await Bun.file(file).text()).toBe(source)
  })

test("tui.json wins over the TUI keys of yukioshi.json", async () => {
  await using directory = await tmpdir()
  await Bun.write(path.join(directory.path, "yukioshi.json"), source)
  await Bun.write(path.join(directory.path, "tui.json"), JSON.stringify({ theme: "nord" }))

  expect(await load(directory.path)).toMatchObject({ theme: { name: "nord" } })
})
