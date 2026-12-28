import { childEnvironment } from "@yukioshi/util/child-env"

/**
 * Keys of the model providers YukiOshi uses itself. The agents must not get them: they run on
 * the user's own sign-in, or on the key the user set for that agent. Copied from the provider list
 * in packages/opencode/src/cli/cmd/doctor.ts, which cannot be imported here.
 */
const PROVIDER_KEYS = new Set(
  [
    "ANTHROPIC_API_KEY",
    "AZURE_API_KEY",
    "AZURE_OPENAI_API_KEY",
    "CEREBRAS_API_KEY",
    "CLOUDFLARE_API_KEY",
    "COHERE_API_KEY",
    "DEEPINFRA_API_KEY",
    "DEEPSEEK_API_KEY",
    "FIREWORKS_API_KEY",
    "GEMINI_API_KEY",
    "GOOGLE_API_KEY",
    "GOOGLE_GENERATIVE_AI_API_KEY",
    "GROQ_API_KEY",
    "MISTRAL_API_KEY",
    "OPENAI_API_KEY",
    "OPENROUTER_API_KEY",
    "PERPLEXITY_API_KEY",
    "TOGETHER_API_KEY",
    "XAI_API_KEY",
    "YUKIOSHI_API_KEY",
  ],
)

/**
 * Environment for the backend and, through it, for the agents. The base is the shared child environment
 * (packages/util/src/child-env.ts), which drops YukiOshi's own passwords and sign-ins. Provider keys are dropped here
 * as well. Windows names are case-free.
 */
export function backendEnvironment(env: NodeJS.ProcessEnv = process.env): Record<string, string> {
  const result: Record<string, string> = {}
  for (const [key, value] of Object.entries(childEnvironment({ parent: env }))) {
    if (PROVIDER_KEYS.has(key.toUpperCase())) continue
    result[key] = value
  }
  return result
}
