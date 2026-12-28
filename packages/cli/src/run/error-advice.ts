import { Redact } from "@yukioshi/core/redact"

// The next step for a user after a model call failed in `yukioshi run`. The session reports the failure with its
// error type; this adds one plain sentence of advice for the types a user can act on, and leaves the rest as they are.

type RunFailure = { readonly type: string; readonly message: string; readonly status?: number }

const SWITCH = "or set fallback.models to switch to another model automatically"

const ADVICE: Record<string, string> = {
  "provider.auth":
    "The provider did not accept your credentials. Run `yukioshi providers login` to add or replace the key, or fix the API key in your environment or yukioshi.json.",
  "provider.rate-limit": `The provider is rate limiting you. Wait a moment and run again, pick another model with --model provider/model, ${SWITCH}.`,
  "provider.quota": `Your quota with the provider is used up. Check its limits or billing, pick another model with --model provider/model, ${SWITCH}.`,
  "provider.content-filter":
    "The prompt or the response was blocked by the provider's content safety filter. Change the prompt, or pick another model with --model provider/model.",
  "provider.transport":
    "YukiOshi could not reach the provider. Check your internet connection, VPN or proxy, and the provider's baseURL in yukioshi.json.",
  "provider.invalid-output": `The provider's answer could not be used. Check the provider's status, run again, pick another model with --model provider/model, ${SWITCH}.`,
}

const NOT_FOUND =
  "The provider reported that the model was not found. Check the model name, run `yukioshi models` to list available models, or check your configuration in yukioshi.json."

/** Advice that the HTTP status decides, for failures whose type says too little. */
function fromStatus(failure: RunFailure) {
  if (failure.status === 404 || failure.message.includes("is not found for API version")) return NOT_FOUND
  // Google answers a wrong key with 400 instead of 401.
  if (failure.status === 400 && /API_KEY_INVALID|API key not valid/.test(failure.message)) return ADVICE["provider.auth"]
  if (/empty response/i.test(failure.message)) return ADVICE["provider.invalid-output"]
  if (failure.status !== undefined && failure.status >= 500)
    return `The provider answered HTTP ${failure.status}. Run again later, pick another model with --model provider/model, ${SWITCH}.`
}

/** The failure text with the next step added, when the failure type has one. Unknown types pass through unchanged. */
export function explainRunFailure(failure: RunFailure): string {
  const advice = fromStatus(failure) ?? ADVICE[failure.type]
  // A provider may echo the key back, in its text or in a URL.
  const message = Redact.scrubKnown(Redact.mask(failure.message))
  // A timeout already names the setting that controls it; the fallback is the other way out.
  const timeout =
    (failure.type === "provider.timeout" || failure.type === "provider.transport") &&
    /headerTimeout|chunkTimeout/.test(failure.message)
      ? `To switch models automatically instead, set fallback.models.`
      : undefined
  const next = timeout ?? advice
  return next ? `${message}\n${next}` : message
}
