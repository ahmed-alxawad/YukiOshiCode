/**
 * Providers intentionally shown by YukiOshi's connection picker and by `auth login`. Every other provider
 * stays reachable by its name or by config. The Kimi aliases cover both the current models.dev ID and its
 * older catalog ID so a catalog refresh does not make the provider disappear.
 */
export const SELECTED = {
  anthropic: "Claude (Anthropic)",
  openai: "Codex (OpenAI)",
  google: "Google Gemini",
  xai: "Grok (xAI)",
  openrouter: "OpenRouter",
  agentrouter: "AgentRouter",
  abacus: "Abacus",
  "kimi-code-plan-global": "Kimi",
  "kimi-for-coding": "Kimi",
  moonshotai: "Moonshot AI",
  zai: "Z.AI (GLM)",
  nvidia: "NVIDIA NIM",
} as const

export type SelectedID = keyof typeof SELECTED

export function isSelected(id: string): id is SelectedID {
  return Object.hasOwn(SELECTED, id)
}

export function selectedName(id: string) {
  return isSelected(id) ? SELECTED[id] : undefined
}
