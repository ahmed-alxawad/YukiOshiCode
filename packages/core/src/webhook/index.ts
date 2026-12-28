export * as Webhook from "./index.js"

import { createHmac } from "node:crypto"
import type { ConfigWebhook } from "@yukioshi/schema/config/webhook"
import { Redact } from "../redact.js"

export type Event = ConfigWebhook.Event

export interface Payload {
  readonly event: Event
  readonly time: string
  readonly session: { readonly id: string; readonly title: string }
  readonly project: { readonly directory: string }
  readonly detail?: Record<string, unknown>
}

export const ALL_EVENTS: readonly Event[] = ["turn.finished", "turn.failed", "permission.asked", "question.asked"]
export const MAX_WEBHOOK_BODY_BYTES = 64 * 1024
const RETRIES = 2
const TIMEOUT_MS = 10_000
const DETAIL_MAX = 300

export interface DeliveryOptions {
  readonly fetch?: typeof globalThis.fetch
  readonly timeoutMs?: number
}

/** Text that goes into a webhook: secrets masked and long text shortened (a command can hold both). */
export function text(value: string) {
  const masked = Redact.scrubKnown(Redact.mask(value))
  return masked.length > DETAIL_MAX ? `${masked.slice(0, DETAIL_MAX)}…` : masked
}

export function wants(config: ConfigWebhook.Info, event: Event) {
  return (config.events ?? ALL_EVENTS).includes(event)
}

export function body(payload: Payload) {
  return JSON.stringify(payload)
}

export function signature(value: string, secret: string) {
  return `sha256=${createHmac("sha256", secret).update(value).digest("hex")}`
}

/** The message of a session error, for the webhook detail. Session titles are never sent: they can hold prompt text. */
export function errorMessage(error: unknown) {
  if (!error || typeof error !== "object") return "session error"
  const value = error as { name?: unknown; message?: unknown; data?: unknown }
  let msg = "session error"
  if (value.data && typeof value.data === "object") {
    const message = (value.data as { message?: unknown }).message
    if (typeof message === "string") msg = message
  } else if (typeof value.message === "string") {
    msg = value.message
  } else if (typeof value.name === "string") {
    msg = value.name
  }
  return msg.slice(0, 4096)
}

export class DeliveryError extends Error {
  readonly retryable: boolean

  constructor(message: string, retryable: boolean) {
    super(message)
    this.name = "WebhookDeliveryError"
    this.retryable = retryable
  }
}

/**
 * One POST with redirects followed only to the same host, so the signature and headers never reach another URL.
 * Private addresses are allowed on purpose: webhooks live only in the user's own config (a project cannot add one).
 */
async function sendOnce(config: ConfigWebhook.Info, payload: string, attempt: number, options: DeliveryOptions) {
  if (Buffer.byteLength(payload, "utf8") > MAX_WEBHOOK_BODY_BYTES) {
    throw new DeliveryError(`Webhook body exceeds maximum size of ${MAX_WEBHOOK_BODY_BYTES} bytes`, false)
  }
  for (const [key, value] of Object.entries(config.headers ?? {})) {
    if (/[\r\n]/.test(key) || /[\r\n]/.test(value)) {
      throw new DeliveryError(
        `Invalid header "${key}": header names and values must not contain newline characters`,
        false,
      )
    }
  }
  let parsedUrl: URL
  try {
    parsedUrl = new URL(config.url)
  } catch {
    throw new DeliveryError("Invalid webhook URL", false)
  }
  if (parsedUrl.protocol !== "http:" && parsedUrl.protocol !== "https:") {
    throw new DeliveryError(`Webhook URL must be http: or https:, got: ${parsedUrl.protocol}`, false)
  }

  const controller = new AbortController()
  const timer = setTimeout(() => controller.abort(), options.timeoutMs ?? TIMEOUT_MS)
  try {
    let currentUrl = parsedUrl
    let redirects = 0
    while (true) {
      const sameHost = currentUrl.host === parsedUrl.host
      const headers = {
        "content-type": "application/json",
        ...(sameHost ? (config.headers ?? {}) : {}),
        ...(sameHost && config.secret ? { "X-YukiOshi-Signature": signature(payload, config.secret) } : {}),
      }
      const response = await (options.fetch ?? globalThis.fetch)(currentUrl.toString(), {
        method: "POST",
        headers,
        body: payload,
        redirect: "manual",
        signal: controller.signal,
      })
      if (response.status >= 301 && response.status <= 308) {
        const location = response.headers.get("location")
        await response.body?.cancel().catch(() => {})
        if (!location) throw new DeliveryError(`HTTP ${response.status} redirect without location header`, false)
        redirects++
        if (redirects > 5) throw new DeliveryError("Too many redirects (max 5)", false)
        const next = new URL(location, currentUrl)
        if (next.protocol !== "http:" && next.protocol !== "https:") {
          throw new DeliveryError(`Redirect URL must be http: or https:, got: ${next.protocol}`, false)
        }
        if (parsedUrl.protocol === "https:" && next.protocol === "http:") {
          throw new DeliveryError("Refusing to follow redirect downgrading HTTPS to HTTP", false)
        }
        if (next.host !== parsedUrl.host) {
          throw new DeliveryError(
            `Refusing to follow redirect to different host "${next.host}" with webhook signature`,
            false,
          )
        }
        currentUrl = next
        continue
      }
      await response.body?.cancel().catch(() => {})
      if (response.ok) return
      if (response.status >= 400 && response.status < 500) throw new DeliveryError(`HTTP ${response.status}`, false)
      throw new DeliveryError(`HTTP ${response.status}`, attempt < RETRIES)
    }
  } finally {
    clearTimeout(timer)
  }
}

/** Sends one event, retrying server errors and network failures twice. Rejects with the last error. */
export async function deliver(config: ConfigWebhook.Info, payload: Payload, options: DeliveryOptions = {}) {
  const data = body(payload)
  for (let attempt = 0; attempt <= RETRIES; attempt++) {
    try {
      await sendOnce(config, data, attempt, options)
      return
    } catch (error) {
      const retryable = error instanceof DeliveryError ? error.retryable : true
      if (!retryable || attempt === RETRIES) throw error
      await new Promise((resolve) => setTimeout(resolve, 100 * (attempt + 1)))
    }
  }
}

/** Starts a delivery without waiting for it; failures are dropped so they never reach the session. */
export function enqueue(config: ConfigWebhook.Info, payload: Payload, options?: DeliveryOptions) {
  void deliver(config, payload, options).catch(() => undefined)
}
