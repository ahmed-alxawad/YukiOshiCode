import { expect, test } from "bun:test"
import fs from "fs/promises"
import path from "path"
import { Effect, Layer } from "effect"
import { HttpClient, HttpClientResponse } from "effect/http"
import { LayerNode } from "@yukioshi/util/effect/layer-node"
import { AppNodeBuilder } from "@yukioshi/core/effect/app-node-builder"
import { Environment } from "@yukioshi/core/environment/index"
import { Location } from "@yukioshi/core/location"
import { Ripgrep } from "@yukioshi/core/ripgrep"
import { RipgrepBinary } from "@yukioshi/core/ripgrep/binary"
import { tmpdirScoped } from "./fixture/tmpdir"
import { tempLocationLayer } from "./fixture/location"
import { testEffect } from "./lib/effect"

const missing = Layer.succeed(
  RipgrepBinary.Service,
  RipgrepBinary.Service.of({
    filepath: Effect.fail(new Error("no ripgrep")),
    installed: Effect.succeed(undefined),
  }),
)
const it = testEffect(
  AppNodeBuilder.build(LayerNode.group([Ripgrep.node, Environment.node]), [
    Location.node.replace(tempLocationLayer),
    RipgrepBinary.node.replace(missing),
  ]),
)

it.live("searches without ripgrep, honouring ignore files and staying inside the directory", () =>
  Effect.gen(function* () {
    const tmp = yield* tmpdirScoped()
    const outside = yield* tmpdirScoped()
    yield* Effect.promise(async () => {
      await fs.mkdir(path.join(tmp.path, "src"))
      await fs.mkdir(path.join(tmp.path, "out"))
      await fs.writeFile(path.join(tmp.path, ".gitignore"), "out/\n")
      await fs.writeFile(path.join(tmp.path, "src", "a.ts"), "one\né Needle(1)\n")
      await fs.writeFile(path.join(tmp.path, "out", "b.ts"), "needle\n")
      await fs.writeFile(path.join(outside.path, "secret.ts"), "needle\n")
      await fs.symlink(path.join(outside.path, "secret.ts"), path.join(tmp.path, "link.ts"))
    })
    const environment = yield* Environment.Service
    const ripgrep = yield* Ripgrep.Service
    const input = { environment, cwd: tmp.path, pattern: "*.ts", limit: 10, follow: true }

    expect((yield* ripgrep.glob(input)).map((item) => String(item.path))).toEqual(["src/a.ts"])
    const seen: string[] = []
    yield* ripgrep.find({ ...input, onEntry: (entry) => Effect.sync(() => void seen.push(entry.path)) })
    expect(seen).toEqual(["src/a.ts"])
    const matches = yield* ripgrep.grep({ ...input, pattern: "needle(", literal: true, caseSensitive: false })
    expect(matches.map((item) => [String(item.entry.path), item.line, item.offset, item.submatches[0]?.start])).toEqual([
      ["src/a.ts", 2, 4, 3],
    ])
    expect(yield* ripgrep.grep({ ...input, pattern: "needle", file: "link.ts" })).toEqual([])
    const invalid = yield* Effect.flip(ripgrep.grep({ ...input, pattern: "(" }))
    expect(invalid._tag).toBe("Ripgrep.InvalidPatternError")
  }),
)

const respond = (answer: (url: string) => Response) =>
  HttpClient.make((request) => Effect.succeed(HttpClientResponse.fromWeb(request, answer(request.url))))

test("the ripgrep download follows GitHub redirects and refuses any other host", async () => {
  const to = (location: string) => new Response(null, { status: 302, headers: { location } })
  const good = respond((url) =>
    url.startsWith("https://github.com/") ? to("https://release-assets.githubusercontent.com/rg") : new Response("rg"),
  )
  const bytes = await Effect.runPromise(RipgrepBinary.download(good, "https://github.com/x"))
  expect(new TextDecoder().decode(bytes)).toBe("rg")

  for (const target of ["https://evil.example/rg", "http://github.com/rg", "https://notgithub.com/rg"])
    await expect(
      Effect.runPromise(RipgrepBinary.download(respond(() => to(target)), "https://github.com/x")),
    ).rejects.toThrow("disallowed host")
})
