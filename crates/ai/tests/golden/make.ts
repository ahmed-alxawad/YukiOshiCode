// Records what the TypeScript package builds and emits while its recorded tests replay offline.
// Run from the repository root:  bun crates/ai/tests/golden/make.ts
// Writes crates/ai/tests/golden/calls.json. Cassettes are never changed and nothing leaves the computer.
import { $ } from "bun"
import { readFileSync, readdirSync, rmSync, statSync, writeFileSync } from "node:fs"
import path from "node:path"

const here = import.meta.dir
const root = path.resolve(here, "../../../..")
const pkg = path.join(root, "packages/ai")
const recordings = path.join(pkg, "test/fixtures/recordings")

if (process.env.GOLDEN_OUT) {
  const { plugin } = await import("bun")
  plugin({
    name: "capture-llm-calls",
    setup(build) {
      build.onLoad({ filter: /packages[\\/]ai[\\/]src[\\/]route[\\/]client\.ts$/ }, (args) => {
        const source = readFileSync(args.path, "utf8")
        const needle = "      const cost = compiled.request.model.cost\n"
        if (!source.includes(needle)) throw new Error("route/client.ts changed: update make.ts")
        const hook = `      const __tap = (globalThis as any).__capture(request, compiled)\n`
        const tapped = source
          .replace(needle, hook + needle)
          .replace("      return cost === undefined\n        ? stream\n", "      const __s = __tap(stream)\n      return cost === undefined\n        ? __s\n")
          .replace(": stream.pipe(Stream.map((event) => priced", ": __s.pipe(Stream.map((event) => priced")
        return { contents: tapped, loader: "ts" }
      })
    },
  })
  const { Effect, Stream } = await import(Bun.resolveSync("effect", pkg))
  const { internal, isCustom } = await import(path.join(pkg, "src/api-internal.ts"))
  const calls: any[] = []
  const replacer = (_key: string, value: any) => {
    if (value instanceof Uint8Array) return { $bytes: Buffer.from(value).toString("base64") }
    if (typeof value === "function") return undefined
    if (typeof value === "bigint") return Number(value)
    return value
  }
  const plain = (value: unknown) => (value === undefined ? undefined : JSON.parse(JSON.stringify(value, replacer)))
  const describe = (model: any) => {
    const api = internal(model.api)
    return plain({
      id: model.id,
      provider: model.provider,
      api: model.api.name,
      metadataKey: model.api.metadataKey,
      protocol: isCustom(api) ? api.name : api.protocol.id,
      baseURL: typeof model.api.baseURL === "string" ? model.api.baseURL : undefined,
      path: typeof api.path === "string" ? api.path : undefined,
      query: model.api.query,
      options: model.options,
      capabilities: model.capabilities,
      compatibility: model.compatibility,
      limits: model.limits,
    })
  }
  const describeRequest = (request: any) => {
    const { model, ...rest } = request
    return { ...plain(rest), model: describe(model) }
  }
  ;(globalThis as any).__capture = (request: any, compiled: any) => {
    const call: any = {
      request: describeRequest(request),
      body: plain(compiled.body),
      events: [],
    }
    calls.push(call)
    return (stream: any) =>
      stream.pipe(
        Stream.tap((event: any) => Effect.sync(() => call.events.push(plain(event)))),
        Stream.tapError((error: any) =>
          Effect.sync(() => {
            const reason = error?.reason
            call.error = plain({ tag: reason?._tag, message: reason?.message, code: reason?.code })
          }),
        ),
      )
  }
  const { afterAll } = await import("bun:test")
  afterAll(() => writeFileSync(process.env.GOLDEN_OUT!, JSON.stringify(calls)))
} else {
  const out = path.join(here, ".raw.json")
  const files = readdirSync(path.join(pkg, "test/provider"))
    .filter((name) => name.endsWith(".recorded.test.ts"))
    .sort()
  const all: any[] = []
  for (const file of files) {
    rmSync(out, { force: true })
    await $`bun test --preload ${import.meta.path} ${"./test/provider/" + file}`
      .cwd(pkg)
      .env({ ...process.env, GOLDEN_OUT: out, RECORD: "" })
      .quiet()
      .nothrow()
    try {
      all.push(...JSON.parse(readFileSync(out, "utf8")))
    } catch {
      // Media-only test files make no text calls.
    }
  }
  rmSync(out, { force: true })

  // A call belongs to the cassette interaction whose recorded request body it built.
  const canonical = (value: any): string =>
    Array.isArray(value)
      ? `[${value.map(canonical)}]`
      : value && typeof value === "object"
        ? `{${Object.keys(value).sort().map((key) => JSON.stringify(key) + ":" + canonical(value[key]))}}`
        : JSON.stringify(value)
  interface Candidate {
    cassette: string
    index: number
    response: string
    used?: boolean
  }
  const byBody = new Map<string, Candidate[]>()
  const walk = (dir: string) => {
    for (const name of readdirSync(dir).sort()) {
      const file = path.join(dir, name)
      if (statSync(file).isDirectory()) walk(file)
      else if (name.endsWith(".json")) {
        const data = JSON.parse(readFileSync(file, "utf8"))
        data.interactions.forEach((item: any, index: number) => {
          if (item.transport !== "http" || typeof item.request.body !== "string") return
          try {
            const key = canonical(JSON.parse(item.request.body))
            const cassette = path.relative(recordings, file).replaceAll("\\", "/")
            const list = byBody.get(key) ?? []
            list.push({ cassette, index, response: item.response?.body ?? "" })
            byBody.set(key, list)
          } catch {}
        })
      }
    }
  }
  walk(recordings)
  // Two cassettes can hold the same request; the ids the provider answered with tell them apart.
  const answered = (events: any[], response: string) =>
    events.every((event) => typeof event.id !== "string" || event.id.length < 16 || response.includes(event.id.replace(/:\d+$/, "")))
  const calls = all.flatMap((call) => {
    const candidates = call.body === undefined ? undefined : byBody.get(canonical(call.body))
    const hit =
      candidates?.find((item) => !item.used && answered(call.events, item.response)) ??
      candidates?.find((item) => !item.used)
    if (!hit) return []
    hit.used = true
    const { body: _, ...rest } = call
    return [{ cassette: hit.cassette, index: hit.index, ...rest }]
  })
  calls.sort((a, b) => (a.cassette + a.index).localeCompare(b.cassette + b.index))
  writeFileSync(path.join(here, "calls.json"), JSON.stringify(calls))
  const count: Record<string, number> = {}
  for (const call of calls) count[call.request.model.protocol] = (count[call.request.model.protocol] ?? 0) + 1
  console.log("captured", all.length, "matched", calls.length, count)
}
