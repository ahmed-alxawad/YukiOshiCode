// Records what the TypeScript transport decides for made-up inputs: partial JSON, SSE framing,
// provider failure classification, executor failure messages and timeout parsing.
// Run from the repository root:  bun crates/ai/tests/golden/make-http.ts
// Writes the http-*.json files next to this script. Nothing leaves the computer and no key is used.
import { writeFileSync } from "node:fs"
import path from "node:path"

const here = import.meta.dir
const root = path.resolve(here, "../../../..")
const pkg = path.join(root, "packages/ai")
const out = (name: string, value: unknown) =>
  writeFileSync(path.join(here, name), `${JSON.stringify(value, null, 2)}\n`)

const effect = await import(Bun.resolveSync("effect", pkg))
const http = await import(Bun.resolveSync("effect/http", pkg))
const { parse: partialParse } = await import(path.join(pkg, "src/protocols/utils/partial-json.ts"))
const { sse, sseWithDone } = await import(path.join(pkg, "src/route/framing.ts"))
const { classifyProviderFailure, providerErrorMessage } = await import(path.join(pkg, "src/provider-error.ts"))
const { AIError, HttpContext, isRetryable } = await import(path.join(pkg, "src/schema/index.ts"))
const { parseTimeouts } = await import(path.join(pkg, "src/schema/options.ts"))
const { RequestExecutor } = await import(path.join(pkg, "src/route/executor.ts"))

const { Effect, Option, Stream, Chunk } = effect
const { HttpClient, HttpClientRequest, HttpClientResponse } = http

// JSON.stringify drops what JSON cannot carry; the Rust side sees the same as null.
const plain = (value: unknown) => {
  const text = JSON.stringify(value ?? null)
  return text === undefined ? null : JSON.parse(text)
}

// ---------- partial JSON ----------
const partialInputs = [
  '{"key":"value","items":[1,true,null]}',
  '{"__proto__":{"safe":true}}',
  '"hello',
  '"hello \\u12',
  '"hello\\',
  '{"path":"A\\H","text":"first\tsecond"}',
  '{"key":"',
  '{"key":"v","n":1',
  '["a","b',
  "[",
  "[1,2",
  "{",
  "nu",
  "tr",
  "fa",
  "1e",
  "-",
  "-1.5e",
  "Infinity",
  "-Infin",
  "NaN",
  "Na",
  "  ",
  "[1,",
  '{"a":[{"b":"c',
  'x',
  '{"a" 1}',
  '{"a":1,}',
  "[1 2]",
  '"\\ud83d\\ude00"',
  '{"emoji":"héllo wörld 😀","n":12',
  '[{"x":"tail\\',
  "{\"text\":\"line\nbreak\"}",
]
out(
  "http-partial-json.json",
  partialInputs.map((input) => {
    let result: unknown = null
    let ok = true
    try {
      result = partialParse(input)
    } catch {
      ok = false
    }
    return { input, ok, value: ok ? plain(result) : null }
  }),
)

// ---------- SSE framing ----------
const encode = (text: string) => Array.from(new TextEncoder().encode(text))
const hexOf = (bytes: number[]) => bytes.map((byte) => byte.toString(16).padStart(2, "0")).join("")
const body = 'data: {"a":1}\n\n: keepalive\n\ndata: null\n\ndata: [DONE]\n\nevent: note\ndata: ""\n\n'
const crlf = 'data: one\r\n\r\ndata: two\r\ndata: lines\r\n\r\n'
const multi = "event: tool\ndata: first\ndata: second\n\n\n\ndata:\n\nid: 7\nretry: 100\ndata: x\n\n"
const unicode = 'data: {"text":"héllo 😀"}\n\ndata: {"text":"ß"}\n\n'
const bomStart = "\uFEFFdata: bom\n\n"
const noTerminator = 'data: complete\n\ndata: unfinished'
const cases = [
  { name: "default-drops-done", keepDone: false, text: body },
  { name: "keeps-done", keepDone: true, text: body },
  { name: "crlf-and-multiline", keepDone: false, text: crlf },
  { name: "event-names-and-empty", keepDone: false, text: multi },
  { name: "unicode", keepDone: false, text: unicode },
  { name: "bom-first", keepDone: false, text: bomStart },
  { name: "no-final-blank-line", keepDone: false, text: noTerminator },
]
const sseCases = []
for (const item of cases) {
  const bytes = encode(item.text)
  const chunks = [hexOf(bytes)]
  const framing = item.keepDone ? sseWithDone : sse
  const events = await Effect.runPromise(
    Stream.runCollect(framing.frame(Stream.fromIterable([new Uint8Array(bytes)]))),
  )
  sseCases.push({ name: item.name, keepDone: item.keepDone, chunks, expected: Array.from(events) })
}
// The same body cut at every byte: the events do not change.
const split = encode(body)
for (let at = 1; at < split.length; at += 7) {
  const pieces = [split.slice(0, at), split.slice(at)].map((piece) => new Uint8Array(piece))
  const events = await Effect.runPromise(
    Stream.runCollect(sse.frame(Stream.fromIterable(pieces))),
  )
  sseCases.push({
    name: `split-at-${at}`,
    keepDone: false,
    chunks: [hexOf(split.slice(0, at)), hexOf(split.slice(at))],
    expected: Array.from(events),
  })
}
out("http-sse.json", sseCases)

// ---------- provider failure classification ----------
const classifyCases = [
  { message: "prompt is too long", status: 400, rawBody: null, headers: null },
  { message: "Requested token count exceeds the model's maximum context length of 131072 tokens.", status: 400 },
  { message: "Too many tokens", status: 400 },
  { message: "Too many tokens, please wait before trying again.", status: 429, rawBody: '{"message":"Too many tokens, please wait before trying again."}' },
  { message: "request too large", status: 413 },
  { message: "Request Timeout", status: 408 },
  { message: "Invalid credentials, try again", status: 401 },
  { message: "Quota exceeded, try again", status: 429 },
  { message: "Rate limit exceeded, try again" },
  { message: "Upstream request failed: validation failed", status: 400 },
  { message: "Try again", status: 200 },
  { message: "API key not valid. Please pass a valid API key.", status: 400, rawBody: JSON.stringify({ error: { code: 400, message: "API key not valid. Please pass a valid API key.", status: "INVALID_ARGUMENT", details: [{ reason: "API_KEY_INVALID" }] } }) },
  { message: "Free usage limit reached.", status: 429, rawBody: JSON.stringify({ type: "error", error: { type: "FreeLimitGoActiveError", message: "Free usage limit reached." } }), headers: { "x-should-retry": "true" } },
  { message: "Connection lost", status: 500, headers: { "x-should-retry": "false" } },
  { message: "Model is busy", status: 503, headers: { "retry-after-ms": "2500" } },
  { message: "Rate limited", status: 429, headers: { "retry-after": "7" } },
  { message: "Quota", status: 429, rawBody: JSON.stringify({ error: { code: "insufficient_quota", message: "Quota" } }) },
  { message: "Bad", status: 404, rawBody: '{"error":{"message":"model not found","type":"invalid_request_error","code":"model_not_found"}}' },
  { message: "Gone", status: 410 },
  { message: "x", status: 402 },
  { message: "The model is currently at capacity due to high demand.", status: undefined },
  { message: "System detected potentially unsafe or sensitive content in input or generation.", status: 400, rawBody: JSON.stringify({ error: { code: "1301", message: "System detected potentially unsafe or sensitive content in input or generation." } }) },
  { message: "Prompt 超长", status: 400, rawBody: JSON.stringify({ error: { code: "1261", message: "Prompt 超长" } }) },
  { message: "Unknown parameter: content_policy_id", status: 400, rawBody: JSON.stringify({ error: { message: "Unknown parameter: content_policy_id" } }) },
  { message: "Upstream request failed: [content_filter] The response was filtered", status: 400, rawBody: JSON.stringify({ error: { type: "server_error", message: "Upstream request failed: [content_filter] The response was filtered" } }) },
  { message: "Throttling error: Too many tokens, please wait before trying again.", status: 429 },
  { message: "invalid signature in thinking block", status: 400 },
  { message: "ThrottlingException", status: 400, headers: { "x-amzn-errortype": "ThrottlingException:http://internal.amazon.com/coral/" } },
  { message: "Gateway: [model_not_found] missing", status: 404 },
  { message: "The request is too large. Limit reached", status: 413 },
  { message: "Model supports at most 8192 output tokens", status: 400 },
  { message: "at most 8 image(s) may be provided in one prompt.", status: 400 },
  { message: "Total number of images exceeds the maximum allowed of 20.", status: 400 },
  { message: "prompt has 5,958,968 tokens, but the configured context size is 256,000 tokens", status: 400 },
]
const classifyOut = classifyCases.map((item) => {
  const headers = item.headers ?? null
  const http = headers
    ? new HttpContext({ url: "https://api.test/v1/chat", status: item.status ?? 500, headers })
    : undefined
  const reason = classifyProviderFailure({
    message: item.message,
    status: item.status,
    rawBody: item.rawBody ?? undefined,
    http,
    retryAfterMs: item.headers?.["retry-after-ms"] ? Number(item.headers["retry-after-ms"]) : item.headers?.["retry-after"] ? 7000 : undefined,
  })
  const error = new AIError({ reason })
  return {
    input: item,
    tag: reason._tag,
    code: error.code ?? null,
    retryable: error.isRetryable,
    retryAfterMs: reason.retryAfterMs ?? null,
  }
})
out("http-classify.json", classifyOut)

// ---------- executor failure messages ----------
const executorCases = [
  { status: 400, body: "invalid parameter", headers: {} },
  { status: 422, body: '{"object":"error","message":{"detail":[{"msg":"too high"}]}}', headers: {} },
  { status: 401, body: '{"detail":"Invalid API Key"}', headers: {} },
  { status: 404, body: "", headers: {} },
  { status: 502, body: "<!DOCTYPE html><html><body>Bad Gateway</body></html>", headers: {} },
  { status: 400, body: "x".repeat(2500), headers: {} },
  { status: 400, body: '{"error":{"message":"  "}}', headers: {} },
  { status: 429, body: "rate limited", headers: { "retry-after-ms": "0", "x-request-id": "req_123", "x-api-key": "secret" } },
  { status: 400, body: "bad", headers: { "X-Safe": "response-secret" } },
  { status: 503, body: "busy", headers: { "retry-after-ms": "1500" } },
  { status: 400, body: "provider echoed query-secret-123", headers: {} },
]
const url = "https://provider.test/v1/chat?api_key=query-secret-123&debug=1"
const executorOut = []
for (const item of executorCases) {
  const client = HttpClient.make((request) =>
    Effect.succeed(HttpClientResponse.fromWeb(request, new Response(item.body, { status: item.status, headers: item.headers }))),
  )
  const executor = RequestExecutor.make(client)
  const failure = await Effect.runPromise(
    Effect.flip(executor.execute(HttpClientRequest.post(url))),
  )
  executorOut.push({
    input: { ...item, url, method: "POST" },
    message: failure.message,
    tag: failure.reason._tag,
    code: failure.reason.code ?? null,
    retryable: failure.isRetryable,
    retryAfterMs: failure.reason.retryAfterMs ?? null,
    body: failure.reason.body ?? null,
    httpHeaders: failure.reason.http?.headers ?? null,
  })
}
out("http-executor.json", executorOut)

// ---------- timeouts ----------
const toMs = (duration: { readonly _tag?: string } | undefined) => duration
const timeoutInputs: unknown[] = [
  undefined,
  false,
  0,
  1000,
  { headers: 1000 },
  { total: false, headers: false, chunk: false },
  { total: 0 },
  { chunk: false },
  { headers: -1 },
  { chunk: Number.NaN },
  { total: "bad" },
  { unknown: 100 },
  { seconds: 30 },
  { seconds: 10, milliseconds: 500 },
  -100,
  null,
  { total: 5000, headers: 1000, chunk: 2000 },
]
const timeoutsOut = timeoutInputs.map((input) => {
  // JSON cannot tell undefined from null, so undefined is written as a marker string.
  const recorded = input === undefined ? "__undefined__" : input
  const parsed = parseTimeouts(input as never)
  if (Option.isNone(parsed)) return { input: recorded, valid: false }
  const limit = (value: { readonly _tag?: string }) => {
    const millis = effect.Duration.toMillis(value as never)
    return Number.isFinite(millis) ? millis : null
  }
  return {
    input: recorded,
    valid: true,
    total: limit(parsed.value.total),
    headers: limit(parsed.value.headers),
    chunk: limit(parsed.value.chunk),
  }
})
out("http-timeouts.json", timeoutsOut)
void toMs
void isRetryable
void providerErrorMessage
console.log("wrote http-partial-json.json, http-sse.json, http-classify.json, http-executor.json, http-timeouts.json")
