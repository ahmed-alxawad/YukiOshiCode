export * as Permission from "./permission.js"

import { makeLocationNode } from "@yukioshi/util/effect/app-node"
import { isRecord } from "@yukioshi/util/record"
import path from "node:path"
import { Cause, Context, Deferred, Effect, Layer, Option, Schema, Scope, Stream } from "effect"
import { Permission } from "@yukioshi/schema/permission"
import { ConfigBrowserControl } from "@yukioshi/schema/config/browser-control"
import type { Tool } from "@yukioshi/schema/tool"
import { Bus } from "./bus.js"
import { Config } from "./config.js"
import { Environment } from "./environment/index.js"
import { Location } from "./location.js"
import { Machines } from "./machine/machines.js"
import { ManagedPolicy } from "./managed-policy.js"
import { Agent } from "./agent.js"
import { SessionErrors } from "./session/error.js"
import { SessionEvent } from "./session/event.js"
import { InteractionSettlement } from "./session/interaction-settlement.js"
import { SessionSchema } from "./session/schema.js"
import { SessionStore } from "./session/store.js"
import { PermissionCeiling } from "./permission/ceiling.js"
import { PermissionMode } from "./permission/mode.js"
import { McpParameters } from "./permission/mcp-parameters.js"
import { PermissionPolicy } from "./permission/policy.js"
import { PermissionSaved } from "./permission/saved.js"
import { SafetyGuards } from "./permission/guards.js"
import { refusalText } from "./permission/private-address.js"
import { UnreadableCommand } from "./permission/unreadable-command.js"
import { PluginHooks } from "./plugin/hooks.js"
import { Global } from "@yukioshi/util/global"

export * as Policy from "./permission/policy.js"
const PermissionEffect = Permission.Effect
export { PermissionEffect as Effect }
export { Rule, Ruleset } from "@yukioshi/schema/permission"
const missingAgentPermissions: Permission.Ruleset = [{ action: "*", resource: "*", effect: "deny" }]

export const ID = Permission.ID
export type ID = typeof ID.Type

export const Source = Permission.Source
export type Source = typeof Source.Type

export const Request = Permission.Request
export type Request = typeof Request.Type

export const Reply = Permission.Reply
export type Reply = typeof Reply.Type

export interface AssertInput extends Omit<Request, "id" | "message"> {
  readonly id?: ID
  readonly agent?: Agent.ID
  /**
   * Rules of the agent to leave out of this check, matched by identity: a built-in default that asks for this call
   * is left out, while the user's rules, saved approvals and review mode still apply.
   */
  readonly leaveOut?: Permission.Ruleset
}

/** The requester fields of a permission request made by a tool call. */
export const invocation = (context: Pick<Tool.Context, "sessionID" | "agent" | "messageID" | "id">) => ({
  sessionID: context.sessionID,
  agent: context.agent,
  source: { type: "tool" as const, messageID: context.messageID, id: context.id },
})

export interface ReplyInput {
  readonly requestID: ID
  readonly reply: Reply
  readonly message?: string
}

export interface AskResult {
  readonly id: ID
  readonly effect: Permission.Effect
}

export { Event } from "@yukioshi/schema/permission"

/** The permission for a model's change to an automation. See `PermissionPolicy.AUTOMATION_CHANGE`. */
export const AUTOMATION_CHANGE = PermissionPolicy.AUTOMATION_CHANGE

/**
 * Rules that settle a request which would otherwise ask, for work nobody is present to answer, such as a schedule's
 * check. A request they do not allow is denied. Configured denies still win, as they are evaluated first.
 */
export const Unattended = Context.Reference<Permission.Ruleset | undefined>("@yukioshi/Permission/Unattended", {
  defaultValue: () => undefined,
})

export class DeclinedError extends Schema.TaggedError<DeclinedError>()("Permission.DeclinedError", {}) {}

export class CancelledError extends Schema.TaggedError<CancelledError>()("Permission.CancelledError", {}) {
  override get message() {
    return "Permission request cancelled because the location shut down."
  }
}

export class CorrectedError extends Schema.TaggedError<CorrectedError>()("Permission.CorrectedError", {
  feedback: Schema.String,
}) {
  override get message() {
    return this.feedback
  }
}

export class BlockedError extends Schema.TaggedError<BlockedError>()("Permission.BlockedError", {
  rules: Permission.Ruleset,
  permission: Schema.String,
  resources: Schema.Array(Schema.String),
  reason: Schema.String.pipe(Schema.optional),
}) {
  override get message() {
    return this.reason ?? `Permission denied: ${this.permission}`
  }
}

export class NotFoundError extends Schema.TaggedError<NotFoundError>()("Permission.NotFoundError", {
  requestID: ID,
}) {}

export class AlreadyExistsError extends Schema.TaggedError<AlreadyExistsError>()("Permission.AlreadyExistsError", {
  requestID: ID,
}) {
  override get message() {
    return `Permission request already pending: ${this.requestID}`
  }
}

export type Error = BlockedError | CorrectedError

export { type EvaluateOptions, ignoresCase, pathActions } from "./permission/policy.js"

/** Path case-sensitivity options for the enclosing Location and any paired machines. */
export const evaluateOptions = Effect.gen(function* () {
  const environment = Option.getOrUndefined(yield* Effect.serviceOption(Environment.Service))
  const location = Option.getOrUndefined(yield* Effect.serviceOption(Location.Service))
  const machines = Option.getOrUndefined(yield* Effect.serviceOption(Machines.Service))
  const isServerLocation =
    (!environment || environment.id === Environment.localID) && location?.workspaceID === undefined
  const caseInsensitive = locationCaseInsensitive(environment, location)
  const machineCaseInsensitive =
    isServerLocation && machines
      ? (machine: string) => machines.caseInsensitive(Environment.ID.make(machine))
      : undefined
  if (caseInsensitive === undefined && machineCaseInsensitive === undefined) return undefined
  return {
    ...(caseInsensitive !== undefined ? { caseInsensitive } : {}),
    ...(machineCaseInsensitive ? { machineCaseInsensitive } : {}),
  } satisfies PermissionPolicy.EvaluateOptions
})

function locationCaseInsensitive(environment?: Environment.Interface, location?: Location.Interface) {
  if (environment && !environment.local) return environment.caseInsensitive ?? environment.path === path.win32
  if (location?.workspaceID !== undefined) return false
  return environment?.caseInsensitive
}

/**
 * What "Allow always" saves for a web URL: its site, so approving one page doesn't allow every URL. Rules match the URL
 * as written, so the site is kept as written, with and without a path. The site ends where URL parsing ends it,
 * including at `\`, which parsers treat as `/`. A URL with credentials or whitespace in its site
 * (`https://opencode.ai@evil.com` goes to evil.com) saves only itself. Rules treat `*` and `?` as wildcards, so a site
 * with either, such as `https://*`, gets no pattern, and neither does an unusual URL with either: no "Allow always".
 */
export function site(url: string) {
  const origin = /^https?:\/\/[^/\\?#@\s*]+(?=[/\\?#]|$)/i.exec(url)?.[0]
  if (origin) return [origin, `${origin}/*`]
  return /[*?]/.test(url) ? [] : [url]
}

/**
 * Metadata key of a request that must be asked even when a rule, a saved approval or the mode allows it, such as an
 * effect on a web page. A deny rule still refuses it first.
 */
export const ALWAYS_ASK = "always_ask"

export function evaluate(action: string, resource: string, ...rulesets: Permission.Ruleset[]): Permission.Rule {
  return PermissionPolicy.evaluate(PermissionPolicy.fromRules(...rulesets), action, resource)
}

/** True when every resource for `action` is denied; trailing narrow denies preserve a blanket deny while any `allow` or `ask` keeps the action reachable. */
export function isActionDenied(action: string, ...rulesets: Permission.Ruleset[]): boolean {
  return PermissionPolicy.isActionDenied(PermissionPolicy.fromRules(...rulesets), action)
}

/** Shell commands that start or steer a session through the CLI. Reading through the API stays allowed. */
const DRIVES_SESSIONS = /\b(yukioshi|opencode)\b.*\s(run\b|api\s+(?!get\b))/i

export interface Interface {
  readonly close: Effect.Effect<void>
  /**
   * Why this session may not start, prompt or steer `target` (or anything new, without one), or `undefined` if it may.
   * Every tool that reaches past the calling session asks here.
   */
  readonly outside: (input: {
    readonly sessionID: SessionSchema.ID
    readonly target?: SessionSchema.ID
  }) => Effect.Effect<string | undefined>
  readonly ask: (input: AssertInput) => Effect.Effect<AskResult, SessionErrors.NotFoundError | AlreadyExistsError>
  readonly assert: (input: AssertInput) => Effect.Effect<void, Error | SessionErrors.NotFoundError>
  /** Fails only when the rules deny the request; never asks the user. */
  readonly assertNotDenied: (input: AssertInput) => Effect.Effect<void, BlockedError | SessionErrors.NotFoundError>
  /** True only when the rules already allow the request; never asks the user. */
  readonly allows: (input: AssertInput) => Effect.Effect<boolean, SessionErrors.NotFoundError>
  readonly reply: (input: ReplyInput) => Effect.Effect<void, NotFoundError>
  readonly get: (id: ID) => Effect.Effect<Request | undefined>
  readonly forSession: (sessionID: SessionSchema.ID) => Effect.Effect<ReadonlyArray<Request>>
  readonly list: () => Effect.Effect<ReadonlyArray<Request>>
  /**
   * Marks `call` as made by `parent`, such as a call inside a Code Mode program. It has an ID of its own but no row,
   * so until the scope closes, requests naming it as their source show on `parent`'s row.
   */
  readonly nested: (call: Tool.CallID, parent: Tool.CallID) => Effect.Effect<void, never, Scope.Scope>
}

export class Service extends Context.Service<Service, Interface>()("@yukioshi/Permission") {}

interface Pending {
  readonly request: Request
  readonly agent?: Agent.ID
  readonly deferred: Deferred.Deferred<void, DeclinedError | CancelledError | CorrectedError>
}

const layer = Layer.effect(
  Service,
  Effect.gen(function* () {
    const bus = yield* Bus.Service
    const config = yield* Config.Service
    const location = yield* Location.Service
    const agents = yield* Agent.Service
    const sessions = yield* SessionStore.Service
    const saved = yield* PermissionSaved.Service
    const hooks = yield* PluginHooks.Service
    const options = yield* evaluateOptions
    const pending = new Map<ID, Pending>()
    const parents = new Map<string, Tool.CallID>()
    let closed = false

    const close = Effect.gen(function* () {
      closed = true
      yield* Effect.forEach(Array.from(pending.values()), (item) =>
        bus
          .publish(Permission.Event.Replied, {
            sessionID: item.request.sessionID,
            requestID: item.request.id,
            reply: "reject",
          })
          .pipe(Effect.ensuring(Deferred.fail(item.deferred, new CancelledError()))),
      )
      pending.clear()
    }).pipe(Effect.uninterruptible)
    yield* Effect.addFinalizer(() => close)

    const savedPolicy = Effect.fnUntraced(function* () {
      return PermissionPolicy.fromRules(
        (yield* saved.list({ projectID: location.project.id })).map(
          (item): Permission.Rule => ({
            action: item.action,
            resource: item.resource,
            effect: "allow",
          }),
        ),
      )
    })

    /**
     * Whether the user's own answer covers an automation change: an allow rule for it in the global config, or a saved
     * "Allow always". A project's config and agent files, and every mode, never do.
     */
    const userAllowsChange = Effect.fnUntraced(function* (input: AssertInput) {
      const globalDirectory = path.resolve(process.env.YUKIOSHI_CONFIG_DIR ?? Global.Path.config)
      const own = (yield* config.entries()).flatMap((entry) =>
        entry.type === "document" &&
        entry.path !== undefined &&
        path.resolve(path.dirname(entry.path)) === globalDirectory
          ? (entry.info.permissions ?? []).filter(
              (rule) => rule.action === AUTOMATION_CHANGE && rule.effect === "allow",
            )
          : [],
      )
      if (PermissionPolicy.evaluateAll(PermissionPolicy.fromRules(own), input.action, input.resources, options) === "allow")
        return true
      const saved = yield* savedPolicy()
      return PermissionPolicy.evaluateAll(saved, input.action, input.resources, options) === "allow"
    })

    const configured = Effect.fnUntraced(function* (
      sessionID: SessionSchema.ID,
      agentID?: Agent.ID,
      leaveOut: Permission.Ruleset = [],
    ) {
      const session = yield* sessions.get(sessionID)
      if (!session) return yield* new SessionErrors.NotFoundError({ sessionID })
      const agent = yield* agents.resolve(agentID ?? session.agent)
      const rules = agent?.permissions ?? missingAgentPermissions
      // The user's browser deny and ask rules also cover browser control (see carryOver); its allows never do.
      return PermissionPolicy.fromRules(
        ConfigBrowserControl.carryOver(leaveOut.length === 0 ? rules : rules.filter((rule) => !leaveOut.includes(rule))),
        ConfigBrowserControl.carryOver(session.permissions ?? []),
      )
    })

    const nested: Interface["nested"] = (call, parent) =>
      Effect.acquireRelease(
        // A call nested in a nested call shows on the row the outer one shows on.
        Effect.sync(() => void parents.set(call, parents.get(parent) ?? parent)),
        () => Effect.sync(() => void parents.delete(call)),
      )

    function row(source: AssertInput["source"]) {
      const parent = source && parents.get(source.id)
      return parent ? { ...source, id: parent } : source
    }

    const outside: Interface["outside"] = (input) =>
      PermissionCeiling.outside(sessions, agents, input.sessionID, input.target)

    const evaluateInput = Effect.fnUntraced(function* (input: AssertInput) {
      const hardBlock = SafetyGuards.check(input.action, input.resources)
      if (hardBlock) {
        yield* Effect.logWarning("hard safety block", { permission: input.action, reason: hardBlock.reason })
        return {
          effect: "deny" as const,
          message: hardBlock.reason,
          policy: PermissionPolicy.fromRules([{ action: input.action, resource: "*", effect: "deny" }]),
        }
      }
      const statements = ManagedPolicy.statements(yield* config.entries())
      const base = yield* configured(input.sessionID, input.agent, input.leaveOut)
      if (PermissionPolicy.evaluateAll(base, input.action, input.resources, options) === "deny")
        return { effect: "deny" as const, policy: base }
      // A deny or ask on one parameter of an MCP call only tightens it; see permission/mcp-parameters.ts.
      const parameter = McpParameters.effect(base, input.action, input.metadata)
      if (parameter === "deny") return { effect: "deny" as const, policy: base }
      // A subagent of a read-only mode stays inside it, whatever its own agent, saved approvals or hooks say.
      const ceiling = (yield* PermissionCeiling.resolve(sessions, agents, input.sessionID)).find(
        (item) => PermissionPolicy.evaluateAll(item.policy, input.action, input.resources, options) === "deny",
      )
      if (ceiling) return { effect: "deny" as const, message: ceiling.message, policy: ceiling.policy }
      // Another agent, or a second client of this server, would do what a read-only session may not.
      if (
        input.action === "delegate" ||
        (input.action === "shell" && input.resources.some((resource) => DRIVES_SESSIONS.test(resource)))
      ) {
        const refusal = yield* outside({ sessionID: input.sessionID })
        if (refusal)
          return {
            effect: "deny" as const,
            message: refusal,
            policy: PermissionPolicy.fromRules([{ action: input.action, resource: "*", effect: "deny" }]),
          }
      }
      const policy = ManagedPolicy.toolPolicy(statements, input, options)
      if (policy?.effect === "deny") return { effect: "deny" as const, message: policy.message, policy: base }
      const mode = yield* PermissionMode.resolve(sessions.get, input.sessionID)
      const lowRisk = PermissionMode.isLowRisk(input)
      // Ahead of the hooks and the forced questions, so that neither can turn the refusal into anything else.
      if (mode === "plan" && !lowRisk)
        return { effect: "deny" as const, message: PermissionMode.PLAN_REFUSAL, policy: base }
      const saveDenied = ManagedPolicy.saveDenied(statements, input, options)
      const effective = saveDenied ? base : PermissionPolicy.fallback(base, yield* savedPolicy())
      const privateAddress = input.metadata?.["private_address"]
      const unconfined = input.metadata?.[PermissionCeiling.UNCONFINED_SHELL] === true
      // A model's change to an automation is asked, whatever the rules, saved approvals or mode say, unless the
      // user's own allow covers it. Modes and reviewers never answer it.
      const change = input.action === AUTOMATION_CHANGE
      const changeAllowed = change && (yield* userAllowsChange(input))
      const forcePrompt =
        unconfined ||
        parameter === "ask" ||
        (change && !changeAllowed) ||
        input.metadata?.[ALWAYS_ASK] === true ||
        (isRecord(privateAddress) && privateAddress["force_prompt"] === true) ||
        // Leaving the sandbox is a person's decision: no mode, rule or saved approval answers it.
        input.action === "sandbox_escape" ||
        UnreadableCommand.isUnreadableCommandAsk(input.metadata)
      const evaluated = forcePrompt
        ? "ask"
        : changeAllowed
          ? "allow"
          : PermissionPolicy.evaluateAll(effective, input.action, input.resources, options)
      const unattended = yield* Unattended
      // What unattended work refuses by rule stays refused, whatever the mode says.
      const refusedUnattended =
        unattended !== undefined &&
        PermissionPolicy.evaluateAll(PermissionPolicy.fromRules(unattended), input.action, input.resources, options) ===
          "deny"
      const promoted =
        evaluated === "ask" &&
        !forcePrompt &&
        !refusedUnattended &&
        policy?.effect !== "ask" &&
        PermissionMode.approves(mode, input.action, lowRisk)
      const effect = promoted ? "allow" : evaluated
      const event = yield* hooks.trigger("permission", "evaluate", {
        sessionID: input.sessionID,
        agent: input.agent,
        action: input.action,
        resources: input.resources,
        metadata: input.metadata,
        source: row(input.source),
        effect,
      })
      if (forcePrompt) {
        if (event.effect === "deny") return { effect: "deny" as const, message: event.message, policy: effective }
        if (unattended !== undefined) {
          return {
            effect: "deny" as const,
            message: unconfined
              ? PermissionCeiling.UNCONFINED_NOTICE
              : change
                ? `Permission ${input.action} needs approval, and nobody is present to give it`
                : refusalText(input.action, input.resources),
            policy: effective,
          }
        }
        const message = unconfined ? PermissionCeiling.UNCONFINED_NOTICE : event.message
        return {
          effect: "ask" as const,
          message,
          policy: effective,
          required: true,
          ...(change && !saveDenied && input.save ? { save: input.save } : {}),
        }
      }
      if (event.effect !== "deny" && policy?.effect === "ask") {
        if (unattended === undefined)
          return { effect: "ask" as const, message: event.message, policy: effective, required: true }
        return {
          effect: "deny" as const,
          message: `Permission ${input.action} needs approval, and nobody is present to give it`,
          policy: effective,
        }
      }
      const save = saveDenied ? undefined : input.save
      // Review mode: every action that is not low-risk goes to the reviewer, even one the rules allow. A hook that
      // turned an allow into a question wants a person, so that one is not the reviewer's to answer.
      if (
        mode === "review" &&
        !lowRisk &&
        !change &&
        (event.effect === "allow" || (event.effect === "ask" && effect === "ask"))
      ) {
        if (refusedUnattended)
          return {
            effect: "deny" as const,
            message: `Permission ${input.action} is refused for unattended work`,
            policy: effective,
          }
        return { effect: "ask" as const, review: true, policy: effective, save }
      }
      if (event.effect !== "ask" || unattended === undefined)
        return { effect: event.effect, message: event.message, policy: effective, save }
      // When an evaluate hook downgraded `allow` to `ask`, unattended rules must explicitly allow the request
      // rather than inheriting the pre-hook `allow` from `effective`.
      const settled =
        effect === "ask" ? PermissionPolicy.override(effective, unattended) : PermissionPolicy.fromRules(unattended)
      if (
        (effect === "ask" || input.resources.length > 0) &&
        PermissionPolicy.evaluateAll(settled, input.action, input.resources, options) === "allow"
      )
        return { effect: "allow" as const, policy: effective }
      return {
        effect: "deny" as const,
        message: `Permission ${input.action} needs approval, and nobody is present to give it`,
        policy: effective,
      }
    })

    /**
     * Asks the reviewer about a request that review mode holds back. Only `ask` and `assert` call it: the checks that
     * never ask a person must not spend a model call, and treat such a request as not allowed yet.
     */
    const reviewed = Effect.fnUntraced(function* (
      input: AssertInput,
      result: Effect.Success<ReturnType<typeof evaluateInput>>,
    ) {
      if (!("review" in result)) return result
      const event = yield* hooks
        .trigger("permission", "review", {
          sessionID: input.sessionID,
          agent: input.agent,
          action: input.action,
          resources: input.resources,
          metadata: input.metadata,
          verdict: "ask",
          reason: "No reviewer is available.",
        })
        .pipe(
          Effect.catchCause((cause) =>
            Cause.hasInterrupts(cause)
              ? Effect.interrupt
              : Effect.logWarning("permission review failed", { cause }).pipe(
                  Effect.as({ verdict: "ask" as const, reason: "The review failed." }),
                ),
          ),
        )
      yield* Effect.logInfo("reviewed", { permission: input.action, verdict: event.verdict, reason: event.reason })
      if (event.verdict === "allow") return { effect: "allow" as const, policy: result.policy }
      if (event.verdict === "deny")
        return {
          effect: "deny" as const,
          message: `Permission review refused this action: ${event.reason}`,
          policy: result.policy,
        }
      if ((yield* Unattended) !== undefined)
        return {
          effect: "deny" as const,
          message: `Permission ${input.action} needs approval, and nobody is present to give it`,
          policy: result.policy,
        }
      return { effect: "ask" as const, message: event.reason, policy: result.policy, required: true, save: result.save }
    })

    const blocked = (
      input: AssertInput,
      result: { readonly policy: PermissionPolicy.Policy; readonly message?: string },
    ) =>
      new BlockedError({
        rules: PermissionPolicy.relevant(result.policy, input.action),
        permission: input.action,
        resources: input.resources,
        reason: result.message,
      })

    function request(
      input: AssertInput,
      result: { readonly message?: string; readonly required?: boolean; readonly save?: readonly string[] },
    ): Request {
      const base = input.metadata && withoutUndefined(input.metadata)
      const metadata = result.required ? { ...base, required: true } : base
      return {
        id: input.id ?? ID.create(),
        sessionID: input.sessionID,
        action: input.action,
        resources: input.resources,
        // Narrowed here, so that "Allow always" and the list the TUI shows as saved are the same, and a broad pattern
        // is never remembered. The call itself is still allowed once.
        save: result.save && PermissionSaved.narrow(input.action, result.save),
        metadata,
        source: row(input.source),
        message: result.message,
      }
    }

    const create = (request: Request, agent?: Agent.ID) =>
      Effect.uninterruptible(
        Effect.gen(function* () {
          const deferred = yield* Deferred.make<void, DeclinedError | CancelledError | CorrectedError>()
          const item = { request, agent, deferred }
          if (closed) {
            yield* Deferred.fail(deferred, new CancelledError())
            return item
          }
          if (pending.has(request.id)) return yield* new AlreadyExistsError({ requestID: request.id })
          pending.set(request.id, item)
          yield* bus
            .publish(Permission.Event.Asked, request)
            .pipe(Effect.onError(() => Effect.sync(() => pending.delete(request.id))))
          return item
        }),
      )

    const ask = Effect.fn("Permission.ask")(function* (input: AssertInput) {
      if (closed) return { id: input.id ?? ID.create(), effect: "deny" as const }
      const result = yield* reviewed(input, yield* evaluateInput(input))
      const value = request(input, result)
      if (result.effect === "ask") yield* create(value, input.agent)
      return { id: value.id, effect: result.effect }
    })

    const assert = Effect.fn("Permission.assert")((input: AssertInput) =>
      Effect.gen(function* () {
        // A running step still borrows this Location after reload. Only creating a prompt needs an open Location.
        const result = yield* reviewed(input, yield* evaluateInput(input))
        return yield* Effect.uninterruptibleMask((restore) =>
          Effect.gen(function* () {
            if (result.effect === "deny") return yield* blocked(input, result)
            if (result.effect === "allow") return
            const item = yield* create(request(input, result), input.agent).pipe(
              // Internal callers never supply a request ID, so a duplicate is a defect here, not caller input.
              Effect.catchTag("Permission.AlreadyExistsError", (error) => Effect.die(error)),
            )
            return yield* restore(Deferred.await(item.deferred)).pipe(
              // Raise defects so tool mapError handlers can't turn a stop into a regular tool result.
              // SessionModelRequest recovers them. Corrections stay typed so the model gets the feedback.
              Effect.catchTag(["Permission.DeclinedError", "Permission.CancelledError"], Effect.die),
              Effect.ensuring(
                Effect.sync(() => {
                  pending.delete(item.request.id)
                }),
              ),
            )
          }),
        )
      }),
    )

    const assertNotDenied = Effect.fn("Permission.assertNotDenied")(function* (input: AssertInput) {
      const result = yield* evaluateInput(input)
      if (result.effect !== "deny") return
      return yield* blocked(input, result)
    })

    const allows = Effect.fn("Permission.allows")(function* (input: AssertInput) {
      return (yield* evaluateInput(input)).effect === "allow"
    })

    const reply = Effect.fn("Permission.reply")((input: ReplyInput) =>
      Effect.uninterruptible(
        Effect.gen(function* () {
          const existing = pending.get(input.requestID)
          if (!existing) return yield* new NotFoundError({ requestID: input.requestID })
          yield* bus.publish(Permission.Event.Replied, {
            sessionID: existing.request.sessionID,
            requestID: existing.request.id,
            reply: input.reply,
          })

          if (input.reply === "reject") {
            yield* Deferred.fail(
              existing.deferred,
              input.message ? new CorrectedError({ feedback: input.message }) : new DeclinedError(),
            )
            pending.delete(input.requestID)
            for (const [id, item] of pending) {
              if (item.request.sessionID !== existing.request.sessionID) continue
              if (item.request.source?.messageID !== existing.request.source?.messageID) continue
              yield* bus.publish(Permission.Event.Replied, {
                sessionID: item.request.sessionID,
                requestID: item.request.id,
                reply: "reject",
              })
              // Feedback applies to the whole batch, so parallel asks don't end the step.
              yield* Deferred.fail(
                item.deferred,
                input.message ? new CorrectedError({ feedback: input.message }) : new DeclinedError(),
              )
              pending.delete(id)
            }
            return
          }

          if (input.reply === "always" && existing.request.save?.length) {
            yield* saved.add({
              projectID: location.project.id,
              action: existing.request.action,
              resources: existing.request.save,
            })
          }
          yield* Deferred.succeed(existing.deferred, undefined)
          pending.delete(input.requestID)
          if (input.reply !== "always" || !existing.request.save?.length) return

          for (const [id, item] of pending) {
            if (item.request.metadata?.required === true) continue
            const result = yield* evaluateInput({ ...item.request, agent: item.agent }).pipe(
              Effect.catchTag("Session.NotFoundError", () => Effect.undefined),
            )
            if (result?.effect !== "allow") continue
            yield* bus.publish(Permission.Event.Replied, {
              sessionID: item.request.sessionID,
              requestID: item.request.id,
              reply: "always",
            })
            yield* Deferred.succeed(item.deferred, undefined)
            pending.delete(id)
          }
        }),
      ),
    )

    const list = Effect.fn("Permission.list")(function* () {
      return Array.from(pending.values(), (item) => item.request)
    })

    const get = Effect.fn("Permission.get")(function* (id: ID) {
      return pending.get(id)?.request
    })

    const forSession = Effect.fn("Permission.forSession")(function* (sessionID: SessionSchema.ID) {
      return Array.from(pending.values(), (item) => item.request).filter((request) => request.sessionID === sessionID)
    })

    // Standalone asks have no awaiting fiber, so a Session delete must reject them at the owner.
    yield* bus.subscribe(SessionEvent.Deleted).pipe(
      Stream.runForEach((event) =>
        InteractionSettlement.settle({ sessionID: event.data.sessionID, permission: { forSession, reply } }),
      ),
      Effect.forkScoped({ startImmediately: true }),
    )

    return Service.of({ ask, assert, assertNotDenied, allows, reply, get, forSession, list, nested, close, outside })
  }),
)

// Tools copy optional inputs straight into metadata, nested objects included; undefined values are not JSON
// and would fail the HttpApi response encoder when clients list pending requests.
function withoutUndefined(record: Record<string, unknown>): Record<string, unknown> {
  return Object.fromEntries(
    Object.entries(record)
      .filter(([, value]) => value !== undefined)
      .map(([key, value]) => [key, isRecord(value) ? withoutUndefined(value) : value]),
  )
}

export const node = makeLocationNode({
  service: Service,
  layer,
  deps: [
    Bus.node,
    Config.node,
    Environment.node,
    Location.node,
    Machines.node,
    Agent.node,
    SessionStore.node,
    PermissionSaved.node,
    PluginHooks.node,
  ],
})
