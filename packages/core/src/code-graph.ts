export * as CodeGraph from "./code-graph.js"

import {
  CodeGraphService,
  FallbackCodeGraphProvider,
  GraphifyProvider,
  LocalSymbolGraphProvider,
  type CodeGraphProvider,
  type CodeGraphStatus,
  type GraphNeighbor,
  type GraphProviderName,
  type GraphSymbol,
  type ImportantFile,
  type NeighborQuery,
  type SymbolQuery,
} from "@yukioshi/code-graph"
import type { Entry, Info } from "@yukioshi/schema/config"
import { makeLocationNode } from "@yukioshi/util/effect/app-node"
import { Global } from "@yukioshi/util/global"
import { Effect, Layer } from "effect"
import { Config } from "./config.js"
import { ConfigUntrusted } from "./config/untrusted.js"
import { Location } from "./location.js"
import { Project } from "./project.js"
import { ProjectTrust } from "./project/trust.js"

export type Settings = NonNullable<Info["code_graph"]>

/**
 * The code_graph settings, each key taken from the last document that sets it. A project that sets only `timeoutMs`
 * keeps the `enabled` and `command` of the user's config.
 */
export function settings(entries: readonly Entry[]): Settings {
  const merged: Record<string, unknown> = {}
  for (const entry of entries) {
    if (entry.type !== "document") continue
    const section = entry.info.code_graph
    if (section === undefined) continue
    for (const [key, value] of Object.entries(section)) if (value !== undefined) merged[key] = value
  }
  return merged as Settings
}

/**
 * The graph provider for one project. Graphify runs its command only for a trusted project: that command is project
 * or user code the repository may have chosen, and an untrusted repository must not start it.
 */
export function providerFor(input: Settings, target: { readonly root: string; readonly trusted: boolean }) {
  const run = target.trusted
  return new FallbackCodeGraphProvider(
    new GraphifyProvider({
      workspaceRoot: target.root,
      ...(input.graphPath ? { graphPath: input.graphPath } : {}),
      ...(run && input.command ? { command: input.command } : {}),
      ...(run && input.args ? { args: [...input.args] } : {}),
      ...(input.timeoutMs !== undefined ? { timeoutMs: input.timeoutMs } : {}),
      ...(input.maxGraphBytes !== undefined ? { maxGraphBytes: input.maxGraphBytes } : {}),
    }),
    new LocalSymbolGraphProvider(),
  )
}

/** Delegates each query to the provider of the settings and trust in force when the query runs. */
class CurrentProvider implements CodeGraphProvider {
  private active: CodeGraphProvider | undefined

  constructor(private readonly resolve: () => Promise<CodeGraphProvider>) {}

  get name(): GraphProviderName {
    return this.active?.name ?? "none"
  }
  private async current() {
    this.active = await this.resolve()
    return this.active
  }
  async status(): Promise<CodeGraphStatus> {
    return (await this.current()).status()
  }
  async refresh(signal?: AbortSignal): Promise<CodeGraphStatus> {
    return (await this.current()).refresh(signal)
  }
  async findSymbols(query: SymbolQuery): Promise<GraphSymbol[]> {
    return (await this.current()).findSymbols(query)
  }
  async neighbors(query: NeighborQuery): Promise<GraphNeighbor[]> {
    return (await this.current()).neighbors(query)
  }
  async path(fromPath: string, toPath: string): Promise<string[] | undefined> {
    return (await this.current()).path(fromPath, toPath)
  }
  async importantFiles(limit: number): Promise<ImportantFile[]> {
    return (await this.current()).importantFiles(limit)
  }
}

const layer = Layer.effect(
  CodeGraphService,
  Effect.gen(function* () {
    const location = yield* Location.Service
    const config = yield* Config.Service
    const global = yield* Global.Service
    const root = location.project.directory === "/" ? location.directory : location.project.directory
    const trustRoot = ConfigUntrusted.trustRoot(
      location.directory,
      location.project.id === Project.ID.global ? undefined : location.project.directory,
    )
    let built: { readonly key: string; readonly provider: CodeGraphProvider } | undefined

    const resolve = async () => {
      const input = settings(await Effect.runPromise(config.entries()))
      const trusted = await ProjectTrust.canonical(trustRoot)
        .then((canonical) => ProjectTrust.status(canonical, global.state))
        .then((status) => status === "trusted", () => false)
      const key = JSON.stringify([input, root, trusted])
      if (built?.key !== key) built = { key, provider: providerFor(input, { root, trusted }) }
      return built.provider
    }

    return CodeGraphService.of({ provider: new CurrentProvider(resolve) })
  }),
)

export const node = makeLocationNode({
  service: CodeGraphService,
  layer,
  deps: [Location.node, Config.node, Global.node],
})
