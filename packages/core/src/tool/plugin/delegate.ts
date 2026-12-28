export * as DelegateTool from "./delegate.js"

import type { PermissionOption, RequestPermissionOutcome, ToolCallUpdate } from "@agentclientprotocol/sdk"
import { ToolFailure } from "@yukioshi/ai/effect"
import type { Context } from "@yukioshi/plugin/effect/plugin"
import { Effect, Exit, Schema } from "effect"
import { Config, latest } from "../../config.js"
import { ConfigEntryObserver } from "../../config/plugin/entry-observer.js"
import { runDelegate } from "../../delegate/client.js"
import { Location } from "../../location.js"
import { Permission } from "../../permission.js"

export const name = "delegate"

export const Input = Schema.Struct({
  agent: Schema.String.annotate({
    description: "The name of the configured external agent to delegate to",
  }),
  prompt: Schema.String.annotate({
    description: "The task or prompt for the external agent to perform",
  }),
})

export const Output = Schema.Struct({
  agent: Schema.String,
  filesChanged: Schema.Array(Schema.String),
  stopReason: Schema.String,
})
export type Output = typeof Output.Type

const description = [
  "Hand a task to a configured external coding agent (over the Agent Client Protocol) and return its final answer.",
  "The agent works in this project directory with its own login and tools. Use it only for the agents listed in config.",
].join(" ")

/**
 * The other agent's option that matches the user's answer, for this one request only: picking an "always"
 * option would make that agent remember a standing permission in its own settings, beyond what the user
 * approved here. With no matching option the request is cancelled, never allowed.
 */
export function permissionAnswer(options: readonly PermissionOption[], allowed: boolean): RequestPermissionOutcome {
  if (!allowed) {
    const reject = options.find((o) => o.kind === "reject_once") || options.find((o) => o.kind === "reject_always")
    return reject ? { outcome: "selected", optionId: reject.optionId } : { outcome: "cancelled" }
  }
  const allowOnce = options.find((o) => o.kind === "allow_once")
  return allowOnce ? { outcome: "selected", optionId: allowOnce.optionId } : { outcome: "cancelled" }
}

export const Plugin = {
  id: "opencode.tool.delegate",
  effect: Effect.fn("DelegateTool.Plugin")(function* (ctx: Context) {
    const config = yield* Config.Service
    const location = yield* Location.Service
    const permission = yield* Permission.Service
    const failure = (message: string) => (error: { readonly message: string }) =>
      new ToolFailure({ message: `${message}: ${error.message}`, error })

    // Registered only while delegation is on and at least one agent is configured.
    const loaded = yield* ConfigEntryObserver.observe(config, ctx.event, ctx.tool.reload(), (entries) =>
      latest(entries, "delegate"),
    )

    const run = Effect.fnUntraced(function* (input: Schema.Schema.Type<typeof Input>, invocation: Parameters<typeof Permission.invocation>[0]) {
      const delegate = latest(yield* config.entries(), "delegate")
      const agents = delegate?.agents ?? {}
      const agent = agents[input.agent]
      if (!agent) {
        const available = Object.keys(agents).join(", ")
        return yield* new ToolFailure({
          message: `Agent "${input.agent}" is not configured. Available agents: ${available || "none"}`,
        })
      }

      // The delegation itself, then each action the external agent asks for, with the same choice the user gets for a tool call.
      yield* permission.assert({
        action: "delegate",
        resources: [input.agent],
        save: [input.agent],
        ...Permission.invocation(invocation),
      })

      const runtime = yield* Effect.context()
      const askPermission = (toolCall: ToolCallUpdate, options: PermissionOption[]) => {
        const action = toolCall.title || toolCall.kind || "external action"
        return Effect.runPromiseWith(runtime)(
          Effect.exit(
            permission.assert({
              action: "delegate",
              resources: [`${input.agent}:${toolCall.toolCallId}`],
              save: [],
              metadata: { agent: input.agent, toolCallId: toolCall.toolCallId, action, kind: toolCall.kind },
              ...Permission.invocation(invocation),
            }),
          ),
        ).then((exit) => permissionAnswer(options, Exit.isSuccess(exit)))
      }

      const result = yield* Effect.tryPromise({
        // The signal aborts when this tool call is interrupted, which stops the external agent.
        try: (signal) =>
          runDelegate({
            agentName: input.agent,
            agentConfig: agent,
            prompt: input.prompt,
            cwd: location.directory,
            abortSignal: signal,
            clientVersion: process.env.YUKIOSHI_VERSION ?? "dev",
            askPermission,
          }),
        catch: (cause) => (cause instanceof Error ? cause : new Error(String(cause))),
      }).pipe(Effect.mapError(failure("Delegation failed")))

      const body = result.finalMessage || `Agent "${input.agent}" completed with stopReason: ${result.stopReason}`
      const files = result.filesChanged.length
        ? `\n\nFiles changed:\n${result.filesChanged.map((file) => `- ${file}`).join("\n")}`
        : ""
      return {
        output: { agent: input.agent, filesChanged: result.filesChanged, stopReason: result.stopReason },
        content: body + files,
      }
    })

    yield* ctx.tool
      .transform((editor) => {
        const delegate = latest(loaded.entries, "delegate")
        if (!delegate?.enabled || Object.keys(delegate.agents ?? {}).length === 0) return
        editor.add({
          name,
          description,
          input: Input,
          output: Output,
          options: { codemode: false },
          execute: (input, context) =>
            run(input, context).pipe(
              Effect.mapError((error) =>
                error instanceof ToolFailure ? error : new ToolFailure({ message: error.message, error }),
              ),
            ),
        })
      })
      .pipe(Effect.orDie)
  }),
}
