export * as SessionRunnerModel from "./model.js"

import * as Mode from "../../agent/mode.js"
import path from "node:path"
import { makeLocationNode } from "@yukioshi/util/effect/app-node"
import { Global } from "@yukioshi/util/global"
import type { LanguageModel } from "@yukioshi/ai/effect"
import { Model } from "@yukioshi/schema/model"
import { Context, Effect, Layer, Schema } from "effect"
import type { SessionRequestKind } from "@yukioshi/plugin/effect/session"
import { Agent } from "../../agent.js"
import { Config } from "../../config.js"
import { ConfigUntrusted } from "../../config/untrusted.js"
import { Identity } from "../../identity.js"
import { Integration } from "../../integration.js"
import { Location } from "../../location.js"
import { ModelResolver } from "../../model-resolver.js"
import { PluginHooks } from "../../plugin/hooks.js"
import { Project } from "../../project.js"
import { ProjectTrust } from "../../project/trust.js"
import { Provider } from "../../provider.js"
import { SessionSchema } from "../schema.js"
import { SessionStore } from "../store.js"

export class ModelNotSelectedError extends Schema.TaggedError<ModelNotSelectedError>()(
  "SessionRunnerModel.ModelNotSelectedError",
  {
    sessionID: SessionSchema.ID,
    // Set when the project's own providers were left out because the folder is not trusted yet.
    untrustedProject: Schema.optional(Schema.Boolean),
  },
) {
  override get message() {
    const next = `Sign in with \`yukioshi providers login\`, or pick a model with --model.`
    const base = `No model is available for session ${this.sessionID}. ${next}`
    if (!this.untrustedProject) return base
    return `${base} This project defines a provider that is left out until the project is trusted: run \`yukioshi trust\` in that folder.`
  }
}

export class ModelUnavailableError extends Schema.TaggedError<ModelUnavailableError>()(
  "SessionRunnerModel.ModelUnavailableError",
  { providerID: Provider.ID, modelID: Model.ID },
) {
  override get message() {
    if (this.providerID === "azure-cognitive-services")
      return `Model unavailable: ${this.providerID}/${this.modelID}. This provider has been deprecated; use azure/${this.modelID} instead.`
    if (this.providerID === "google-vertex-anthropic")
      return `Model unavailable: ${this.providerID}/${this.modelID}. This provider has been deprecated; use google-vertex/${this.modelID} instead.`
    return `Model unavailable: ${this.providerID}/${this.modelID}`
  }
}
export type Error = ModelNotSelectedError | ModelUnavailableError | ModelResolver.Error
export type Resolved = ModelResolver.Resolved

export interface Interface {
  readonly select: (
    session: SessionSchema.Info,
    available: () => Effect.Effect<ReadonlyArray<Model.Info>>,
  ) => Effect.Effect<
    { readonly info: Model.Info; readonly variant: Model.VariantID | undefined },
    ModelNotSelectedError | ModelUnavailableError | Integration.AuthorizationError
  >
  /** Availability is sampled lazily for each explicitly selected model resolution. */
  readonly resolve: (
    session: SessionSchema.Info,
    available: () => Effect.Effect<ReadonlyArray<Model.Info>>,
    request: { readonly kind: SessionRequestKind; readonly agent: Agent.ID },
  ) => Effect.Effect<Resolved, Error>
}

export class Service extends Context.Service<Service, Interface>()("@yukioshi/SessionRunnerModel") {}

/** Builds a Resolved whose catalog identity mirrors the route model. Test or embedding seam. */
export const resolved = (
  model: LanguageModel,
  options: {
    readonly capabilities: Model.Capabilities
    readonly variant?: Model.VariantID
    readonly credentialID?: Resolved["credentialID"]
    readonly cost: Model.Info["cost"]
    readonly limit: Model.Info["limit"]
    readonly compaction?: Provider.Compaction
    readonly transport?: Provider.Transport
  },
): Resolved => ({
  model,
  ref: Model.Ref.make({
    id: Model.ID.make(model.id),
    providerID: Provider.ID.make(model.provider),
    ...(options.variant === undefined ? {} : { variant: options.variant }),
  }),
  credentialID: options.credentialID,
  capabilities: options.capabilities,
  cost: options.cost,
  limit: options.limit,
  compaction: options.compaction,
  transport: options.transport,
})

const layer = Layer.effect(
  Service,
  Effect.gen(function* () {
    const resolver = yield* ModelResolver.Service
    const agents = yield* Agent.Service
    const hooks = yield* PluginHooks.Service
    const store = yield* SessionStore.Service
    const providers = yield* Provider.Service
    const identities = yield* Identity.Service
    const config = yield* Config.Service
    const global = yield* Global.Service
    const location = yield* Location.Service
    // Location plugins populate and filter the catalog asynchronously during layer startup.
    const select = Effect.fn("SessionRunnerModel.select")(function* (
      session: SessionSchema.Info,
      available: () => Effect.Effect<ReadonlyArray<Model.Info>>,
    ) {
      const find = (ref: Model.Ref) =>
        available().pipe(
          Effect.map((models) => models.find((model) => model.providerID === ref.providerID && model.id === ref.id)),
        )
      if (session.model) {
        const info = yield* find(session.model)
        if (info) return { info, variant: session.model.variant }
        // A provider that uses an identity has no models while it is signed out, so it asks for the sign-in, as chat does.
        const named = (yield* providers.get(session.model.providerID))?.experimental?.identity
        if (named !== undefined)
          yield* identities.token(named).pipe(Effect.mapError((cause) => new Integration.AuthorizationError({ cause })))
        return yield* new ModelUnavailableError({ providerID: session.model.providerID, modelID: session.model.id })
      }
      const agent = (yield* agents.select(session.agent)).info?.model
      const preferred = agent && (yield* find(agent))
      if (preferred) return { info: preferred, variant: agent.variant }
      // The server default follows the latest Session used anywhere, so a Session without a model stays on the model
      // its last step ran on instead of moving to a newer default mid-conversation.
      const ran = yield* store.lastModel(session.id)
      const previous = ran && (yield* find(ran))
      if (previous) return { info: previous, variant: ran.variant }
      const info = yield* resolver.fallback()
      if (info) return { info, variant: undefined }
      const untrustedProject = yield* leftOutByTrust()
      return yield* new ModelNotSelectedError({
        sessionID: session.id,
        ...(untrustedProject ? { untrustedProject } : {}),
      })
    })
    // An untrusted project's providers are kept out of the catalog, so a missing model may be the project's fault.
    const leftOutByTrust = Effect.fnUntraced(function* () {
      const root = ConfigUntrusted.trustRoot(
        location.directory,
        location.project.id === Project.ID.global ? undefined : location.project.directory,
      )
      const status = yield* Effect.promise(() => ProjectTrust.status(root, global.state)).pipe(
        Effect.catch(() => Effect.succeed("untrusted" as const)),
      )
      if (status === "trusted") return false
      const entries = yield* config.entries()
      return entries.some(
        (entry) =>
          entry.type === "document" &&
          entry.path !== undefined &&
          !path.relative(root, entry.path).startsWith("..") &&
          // The user's own settings need no trust, also when the folder that is not trusted contains them.
          path.relative(global.config, entry.path).startsWith("..") &&
          Object.keys(entry.info.providers ?? {}).length > 0,
      )
    })
    return Service.of({
      select,
      resolve: Effect.fn("SessionRunnerModel.resolve")(function* (session, available, request) {
        const chosen = yield* select(session, available)
        const mode = (yield* agents.select(request.agent)).info
        const selected = { info: chosen.info, variant: Mode.variant(mode, chosen.info.variants ?? [], chosen.variant) }
        const ref = Model.Ref.make({
          providerID: selected.info.providerID,
          id: selected.info.id,
          ...(selected.variant === undefined ? {} : { variant: selected.variant }),
        })
        const model = (yield* hooks.trigger("session", "experimental.model.resolve", {
          sessionID: session.id,
          agent: request.agent,
          kind: request.kind,
          model: ref,
        })).model
        if (model.providerID === ref.providerID && model.id === ref.id && model.variant === ref.variant)
          return yield* resolver.resolveModel(selected.info, selected.variant)
        // Same provider only: the model may be hidden from the picker, and its credentials and hooks stay the selection's.
        const resolved = model.providerID === ref.providerID ? yield* resolver.resolve(model) : undefined
        if (resolved) return resolved
        return yield* new ModelUnavailableError({ providerID: model.providerID, modelID: model.id })
      }),
    })
  }),
)

export const node = makeLocationNode({
  service: Service,
  layer,
  deps: [
    ModelResolver.node,
    Agent.node,
    PluginHooks.node,
    SessionStore.node,
    Provider.node,
    Identity.node,
    Config.node,
    Global.node,
    Location.node,
  ],
})
