import { Service, type Endpoint } from "@yukioshi/client/effect/service"
import { ClientError, YukiOshi, type YukiOshiClient } from "@yukioshi/client/promise"
import type { MiniFrontendInput } from "@yukioshi/tui/mini"
import { noTimeoutFetch } from "@yukioshi/util/no-timeout-fetch"
import { setTimeout } from "node:timers/promises"
import { readStdin, readStdinIfReady } from "./util/io"
import { createMiniHost, INTERACTIVE_INPUT_ERROR, usingInteractiveStdin } from "./mini-host"
import { parseSessionTargetModel, resolveSessionTarget, type SessionTargetPreparation } from "./session-target"
import { resolveRunAgent } from "./run/agent-check"
import { Env } from "./env"

export type MiniCommandInput = {
  server: {
    endpoint: Endpoint
    reconnect?: (signal: AbortSignal) => Promise<Endpoint>
  }
  continue?: boolean
  session?: string
  fork?: boolean
  model?: string
  agent?: string
  prompt?: string
  replay?: boolean
  replayLimit?: number
  demo?: boolean
  tuiConfig?: MiniFrontendInput["tuiConfig"]
  config?: MiniFrontendInput["config"]
  paths: { home: string; state: string; log: string }
}

type Model = MiniFrontendInput["model"]

class MiniInputError extends Error {}

const PIPED_INPUT_GRACE_MS = 1000

// With a prompt on the command line, stdin is optional context. An open but silent stdin, as a child
// process gets from spawn, must not hold the start, so only data that arrives within the grace is read.
async function readPipedContext(hasPrompt: boolean) {
  if (process.stdin.isTTY) return undefined
  return hasPrompt ? readStdinIfReady(PIPED_INPUT_GRACE_MS) : readStdin()
}

export async function runMini(input: MiniCommandInput) {
  try {
    validate(input)
    await usingInteractiveStdin(async (terminal) => {
      const initialInput = mergeInput(await readPipedContext(Boolean(input.prompt)), input.prompt)
      const frontendTask = import("@yukioshi/tui/mini")
      const directory = process.cwd()
      const connection = createMiniConnection(input.server)
      const sdk = connection.sdk
      const environment = input.server.reconnect ? Env.session() : undefined
      const requested = parseModel(input.model)
      const model = requested ? { providerID: requested.providerID, modelID: requested.id } : undefined
      const prepare = prepareTarget(input.agent)
      const resolveTarget = async (initial: YukiOshiClient, signal: AbortSignal) => {
        const resolved = await resolveMiniTarget({
          sdk: initial,
          reconnect: connection.reconnect,
          signal,
          resolve: (client) =>
            resolveSessionTarget({
              client,
              location: { directory },
              continue: input.continue,
              session: input.session,
              fork: input.fork,
              model: requested,
              agent: input.agent,
              environment,
              prepare,
              signal,
            }).catch((error) => {
              if (error instanceof Error && error.message === "Session not found")
                throw new MiniInputError(error.message)
              throw error
            }),
        })
        const target = resolved.value
        return {
          sdk: resolved.sdk,
          sessionID: target.session.id,
          sessionTitle: target.session.title,
          location: target.location,
          model: target.model ? { providerID: target.model.providerID, modelID: target.model.id } : undefined,
          variant: target.model?.variant,
          agent: target.agent,
          resume: target.resume,
        }
      }
      const create = (
        client: YukiOshiClient,
        next: {
          location: { directory: string }
          agent: string | undefined
          model: Model
          variant: string | undefined
        },
        signal?: AbortSignal,
      ) =>
        resolveSessionTarget({
          client,
          location: { directory: next.location.directory },
          agent: next.agent,
          environment,
          model: next.model
            ? { providerID: next.model.providerID, id: next.model.modelID, variant: next.variant }
            : undefined,
          prepare,
          signal,
        }).then((target) => ({
          sessionID: target.session.id,
          sessionTitle: target.session.title,
          location: target.location,
          model: target.model ? { providerID: target.model.providerID, modelID: target.model.id } : undefined,
          variant: target.model?.variant,
          agent: target.agent,
          resume: false,
        }))
      const frontend = await frontendTask
      const { Redact } = await import("@yukioshi/core/redact")
      return frontend.runMiniFrontend({
        redact: (text) => Redact.scrubKnown(Redact.mask(text)),
        host: createMiniHost({ terminal, directory, paths: input.paths }),
        sdk,
        directory,
        target: resolveTarget,
        reconnect: connection.reconnect,
        createSession: create,
        agent: input.agent,
        model,
        variant: requested?.variant,
        files: [],
        initialInput,
        replay: input.replay ?? true,
        replayLimit: input.replayLimit,
        demo: input.demo,
        tuiConfig: input.tuiConfig,
        config: input.config,
      })
    })
  } catch (error) {
    if (error instanceof MiniInputError || (error instanceof Error && error.message === INTERACTIVE_INPUT_ERROR))
      fail(error.message)
    throw error
  }
}

/** @internal Exported for CLI boundary tests. */
export function createMiniConnection(input: MiniCommandInput["server"]) {
  const make = (endpoint: Endpoint) =>
    YukiOshi.make({
      baseUrl: endpoint.url,
      headers: Service.headers(endpoint),
      // Session waits can remain idle until background work finishes.
      fetch: noTimeoutFetch,
    })
  const reconnect = input.reconnect
  return {
    sdk: make(input.endpoint),
    reconnect: reconnect
      ? async (signal: AbortSignal) => {
          const endpoint = await reconnect(signal)
          return make(endpoint)
        }
      : undefined,
  }
}

/** @internal Exported for reconnect lifecycle tests. */
export async function resolveMiniTarget<A>(input: {
  sdk: YukiOshiClient
  reconnect?: (signal: AbortSignal) => Promise<YukiOshiClient>
  signal: AbortSignal
  resolve: (sdk: YukiOshiClient) => Promise<A>
}) {
  let sdk = input.sdk
  while (true) {
    try {
      return { sdk, value: await input.resolve(sdk) }
    } catch (error) {
      if (!input.reconnect || !(error instanceof ClientError) || error.reason !== "Transport") throw error
      while (true) {
        try {
          sdk = await input.reconnect(input.signal)
          break
        } catch (resolveError) {
          if (input.signal.aborted) throw resolveError
          await setTimeout(250, undefined, { signal: input.signal })
        }
      }
    }
  }
}

export function validateMiniTerminal() {
  if (!process.stdout.isTTY) fail("yukioshi mini requires a TTY stdout")
}

/** @internal Exported for testing. */
export function mergeInput(piped: string | undefined, prompt: string | undefined) {
  if (!prompt) return piped || undefined
  if (!piped) return prompt
  return piped + "\n" + prompt
}

function validate(input: MiniCommandInput) {
  validateMiniTerminal()
  if (input.replayLimit !== undefined && (!Number.isInteger(input.replayLimit) || input.replayLimit <= 0)) {
    fail("--replay-limit must be a positive integer")
  }
  if (input.fork && !input.continue && !input.session) fail("--fork requires --continue or --session")
}

function parseModel(value?: string) {
  try {
    return parseSessionTargetModel(value)
  } catch {
    throw new MiniInputError("--model must use the format provider/model[#variant]")
  }
}

function prepareTarget(requestedAgent?: string): SessionTargetPreparation {
  return async (input) => ({
    model: input.model,
    agent:
      requestedAgent === undefined
        ? input.agent
        : await resolveRunAgent(input.client, input.location.directory, requestedAgent),
  })
}

function fail(message: string): never {
  // Colour only on a terminal, so a redirected or piped run gets plain text.
  process.stderr.write(process.stderr.isTTY ? `\x1b[91m\x1b[1mError: \x1b[0m${message}\n` : `Error: ${message}\n`)
  process.exit(1)
}
