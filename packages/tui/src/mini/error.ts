import { isRecord } from "../util/record"

// Mini cannot import Core, so the CLI hands Core's redaction in through RunDeferredInput.redact.
// Until then, this built-in mask covers the common key shapes.
let redact: (text: string) => string = (text) => text.replace(/\b(?:sk|pk|rk|key|tok)[-_][A-Za-z0-9._-]{8,}/g, "[redacted]")

export function setErrorRedactor(next: (text: string) => string) {
  redact = next
}

export function errorMessage(error: unknown): string {
  return redact(plain(error))
}

function plain(error: unknown): string {
  if (error instanceof Error) {
    if (error.message) return error.message
    if (error.name) return error.name
  }

  if (isRecord(error) && typeof error.message === "string" && error.message) return error.message

  if (isRecord(error) && isRecord(error.data) && typeof error.data.message === "string" && error.data.message)
    return error.data.message

  const text = String(error)
  if (text && text !== "[object Object]") return text

  try {
    const json = JSON.stringify(error)
    if (json && json !== "{}") return json
  } catch {
    // Unserializable values fall through to the generic text.
  }
  return "unknown error"
}
