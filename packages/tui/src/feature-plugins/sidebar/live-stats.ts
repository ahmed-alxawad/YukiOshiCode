// Live numbers of the running session for the sidebar: tokens in and out, cache read, and speed. Pure.

export type LiveTokens = { input: number; output: number; reasoning: number; cache: { read: number; write: number } }

export type LiveMessage = {
  type: string
  time: { created: number; firstToken?: number; completed?: number }
  tokens?: { output: number; reasoning: number }
}

export type LiveTotals = { input: number; output: number; cacheRead: number }

/** Session totals as the sidebar shows them. Missing or negative counts read as 0. */
export function liveTotals(tokens: LiveTokens | undefined): LiveTotals {
  return {
    input: Math.max(0, tokens?.input ?? 0),
    output: Math.max(0, (tokens?.output ?? 0) + (tokens?.reasoning ?? 0)),
    cacheRead: Math.max(0, tokens?.cache.read ?? 0),
  }
}

/**
 * Output speed of the latest finished step, in tokens per second. Measured from the first streamed token (or the
 * start, when the provider did not say) to completion. Undefined when the step has no usable timing.
 */
export function tokensPerSecond(messages: readonly LiveMessage[]): number | undefined {
  for (let index = messages.length - 1; index >= 0; index--) {
    const message = messages[index]!
    if (message.type !== "assistant" || message.time.completed === undefined || !message.tokens) continue
    const tokens = Math.max(0, message.tokens.output) + Math.max(0, message.tokens.reasoning)
    const started = message.time.firstToken ?? message.time.created
    const seconds = (message.time.completed - started) / 1_000
    if (!(tokens > 0) || !(seconds > 0)) return undefined
    return Math.round((tokens / seconds) * 10) / 10
  }
  return undefined
}

/** `842`, `12.4k`, `1.2M`. */
export function formatTokens(value: number): string {
  return new Intl.NumberFormat("en-US", { notation: "compact", maximumFractionDigits: 1 }).format(value)
}
