import { createSignal } from "solid-js"

// The prompt border colour of one session. Only the user's /color command sets it.
// It is kept in memory only: nothing is saved, so it is off again after a restart.
// The names are the theme's hues, so the colour follows the user's theme.
export const SESSION_COLORS = ["accent", "interactive", "neutral"] as const
export type SessionColor = (typeof SESSION_COLORS)[number]

// "off" removes the colour and returns the border to the default look.
export function parseSessionColor(input: string): SessionColor | "off" | undefined {
  const name = input.trim().toLowerCase()
  if (name === "off" || name === "reset") return "off"
  return (SESSION_COLORS as readonly string[]).includes(name) ? (name as SessionColor) : undefined
}

const [colors, setColors] = createSignal<Record<string, SessionColor>>({})

export function setSessionColor(sessionID: string, color: SessionColor | "off") {
  setColors((current) => {
    const next = { ...current }
    if (color === "off") delete next[sessionID]
    else next[sessionID] = color
    return next
  })
}

export function sessionColor(sessionID: string | undefined): SessionColor | undefined {
  if (!sessionID) return undefined
  return colors()[sessionID]
}
