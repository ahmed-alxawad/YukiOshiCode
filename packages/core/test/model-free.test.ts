import { Agent } from "@yukioshi/core/agent"
import { expect } from "bun:test"
import { mkdtemp } from "node:fs/promises"
import os from "node:os"
import path from "node:path"
import { DateTime, Effect, Layer, Stream } from "effect"
import { Config } from "@yukioshi/core/config"
import { Document, Info } from "@yukioshi/schema/config"
import { AppNodeBuilder } from "@yukioshi/core/effect/app-node-builder"
import { LayerNode } from "@yukioshi/util/effect/layer-node"
import { Location } from "@yukioshi/core/location"
import { Model } from "@yukioshi/core/model"
import { ModelResolver } from "@yukioshi/core/model-resolver"
import { Project } from "@yukioshi/core/project"
import { Provider } from "@yukioshi/core/provider"
import { AbsolutePath } from "@yukioshi/core/schema"
import { Session } from "@yukioshi/core/session"
import { SessionRunnerModel } from "@yukioshi/core/session/runner/model"
import { Money } from "@yukioshi/schema/money"
import { withEnv } from "./fixture/env"
import { location } from "./fixture/location"
import { it } from "./lib/effect"

const ref = location({ directory: AbsolutePath.make("test") })
const layer = AppNodeBuilder.build(
  LayerNode.group([Provider.node, Model.node, ModelResolver.node, SessionRunnerModel.node]),
  [Location.node.replace(Layer.succeed(Location.Service, Location.Service.of(ref)))],
)
const free = Model.ID.make("big-pickle")
const paid = Model.ID.make("paid")
const local = Model.ID.make("local")
const other = Provider.ID.make("other")

for (const flag of [undefined, "1"]) {
  for (const providerID of [Provider.ID.opencode, Provider.ID.make("opencode-go")])
    it.effect(`${providerID} catalog with YUKIOSHI_DISABLE_FREE_MODELS=${flag}`, () =>
      withEnv({ YUKIOSHI_DISABLE_FREE_MODELS: flag }, () =>
        Effect.gen(function* () {
          const providers = yield* Provider.Service
          const models = yield* Model.Service
          const runner = yield* SessionRunnerModel.Service
          const resolver = yield* ModelResolver.Service
          yield* providers.transform((editor) => {
            editor.update(providerID, () => {})
            editor.models.update(providerID, free, (model) => {
              model.time.released = 3000
              model.family = Model.Family.make("gpt-luna")
              model.capabilities = { ...model.capabilities, input: ["text"], output: ["text"] }
            })
            editor.models.update(providerID, paid, (model) => {
              model.time.released = 2000
              model.cost = [
                {
                  input: Money.USDPerMillionTokens.make(1),
                  output: Money.USDPerMillionTokens.zero,
                  cache: { read: Money.USDPerMillionTokens.zero, write: Money.USDPerMillionTokens.zero },
                },
              ]
            })
            editor.update(other, () => {})
            editor.models.update(other, local, () => {})
          })
          yield* models.transform((editor) => editor.default.set(providerID, free))
          const disabled = flag === "1" || flag === "true"
          expect((yield* models.all()).map((model) => model.id)).toEqual(disabled ? [paid, local] : [free, paid, local])
          expect(yield* models.available()).toEqual(yield* models.all())
          expect((yield* models.default())?.id).toBe(disabled ? paid : free)
          expect((yield* models.get(providerID, free))?.id).toBe(disabled ? undefined : free)
          expect((yield* models.small(providerID))?.id).toBe(disabled ? undefined : free)
          if (!disabled) return
          const session = Session.Info.make({
            id: Session.ID.make("ses_free_model"),
            projectID: Project.ID.global,
            title: "test",
            model: { id: free, providerID },
            cost: Money.USD.zero,
            tokens: { input: 0, output: 0, reasoning: 0, cache: { read: 0, write: 0 } },
            time: { created: DateTime.makeUnsafe(0), updated: DateTime.makeUnsafe(0) },
            location: ref,
          })
          const failure = yield* runner
            .resolve(session, models.available, { kind: "primary", agent: Agent.ID.make("build") })
            .pipe(Effect.flip)
          expect(failure.message).toBe(`Model unavailable: ${providerID}/big-pickle`)
          expect(yield* resolver.resolve(Model.Ref.make({ providerID, id: free }))).toBeUndefined()
          // Later transforms cannot restore a free model, even when all paid models are removed.
          yield* models.transform((editor) => {
            editor.update(providerID, free, (model) => {
              model.enabled = true
            })
            editor.remove(providerID, paid)
          })
          expect((yield* models.default())?.providerID).toBe(other)
          expect(yield* models.get(providerID, free)).toBeUndefined()
        }).pipe(Effect.provide(layer)),
      ),
    )
}

it.effect("a model's speeds are offered only while the model is", () =>
  Effect.gen(function* () {
    const providers = yield* Provider.Service
    const models = yield* Model.Service
    const base = Model.ID.make("base")
    const fast = Model.ID.make("base-fast")
    const orphan = Model.ID.make("gone-fast")
    yield* providers.transform((editor) => {
      editor.update(other, () => {})
      editor.models.update(other, base, () => {})
      editor.models.update(other, fast, (model) => {
        model.experimental = { speed: { base, id: "fast", faster: true } }
      })
      // Its model was removed, for example by a provider that does not offer it.
      editor.models.update(other, orphan, (model) => {
        model.experimental = { speed: { base: Model.ID.make("gone"), id: "fast", faster: true } }
      })
    })
    const available = () => models.available().pipe(Effect.map((list) => list.map((model) => model.id).sort()))
    expect(yield* available()).toEqual([base, fast])

    // Disabling the model, as a workspace's settings do by its ID, takes its speeds with it.
    yield* models.transform((editor) => editor.update(other, base, (model) => void (model.enabled = false)))
    expect(yield* available()).toEqual([])
  }).pipe(Effect.provide(layer)),
)

it.effect("no model says how to sign in, and asks for a trust when a project provider was left out", () =>
  Effect.gen(function* () {
    const session = Session.Info.make({
      id: Session.ID.make("ses_no_model"),
      projectID: Project.ID.global,
      title: "test",
      cost: Money.USD.zero,
      tokens: { input: 0, output: 0, reasoning: 0, cache: { read: 0, write: 0 } },
      time: { created: DateTime.makeUnsafe(0), updated: DateTime.makeUnsafe(0) },
      location: ref,
    })
    const runner = yield* SessionRunnerModel.Service
    const models = yield* Model.Service
    const signedOut = yield* runner.select(session, models.available).pipe(Effect.flip)
    expect(signedOut.message).toContain("yukioshi providers login")
    expect(signedOut.message).not.toContain("yukioshi trust")
  }).pipe(Effect.provide(layer)),
)

it.effect("an untrusted project's provider is named with the trust command", () =>
  Effect.gen(function* () {
    const directory = yield* Effect.promise(() => mkdtemp(path.join(os.tmpdir(), "yukioshi-untrusted-")))
    const folder = AbsolutePath.make(directory)
    const projectLayer = AppNodeBuilder.build(
      LayerNode.group([Provider.node, Model.node, ModelResolver.node, SessionRunnerModel.node]),
      [
        Location.node.replace(Layer.succeed(Location.Service, Location.Service.of(location({ directory: folder })))),
        Config.node.replace(
          Layer.succeed(
            Config.Service,
            Config.Service.of({
              entries: () =>
                Effect.succeed([
                  new Document({
                    type: "document",
                    path: AbsolutePath.make(path.join(directory, "yukioshi.json")),
                    info: Info.make({ providers: { acme: {} } }),
                  }),
                ]),
              changes: () => Stream.empty,
            }),
          ),
        ),
      ],
    )
    return yield* Effect.gen(function* () {
      const session = Session.Info.make({
        id: Session.ID.make("ses_untrusted"),
        projectID: Project.ID.global,
        title: "test",
        cost: Money.USD.zero,
        tokens: { input: 0, output: 0, reasoning: 0, cache: { read: 0, write: 0 } },
        time: { created: DateTime.makeUnsafe(0), updated: DateTime.makeUnsafe(0) },
        location: location({ directory: folder }),
      })
      const runner = yield* SessionRunnerModel.Service
      const models = yield* Model.Service
      const failure = yield* runner.select(session, models.available).pipe(Effect.flip)
      expect(failure.message).toContain("yukioshi providers login")
      expect(failure.message).toContain("`yukioshi trust`")
    }).pipe(Effect.provide(projectLayer))
  }),
)
