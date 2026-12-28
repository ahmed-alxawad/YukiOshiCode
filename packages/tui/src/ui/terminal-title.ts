import { createSignal } from "solid-js"
import { isFallbackTitle } from "@yukioshi/util/session-title-fallback"

// The status title is off on every launch and never saved, like raw mode: a title that changes by itself would be
// a change nobody asked for. The user turns it on with /title.
const [statusTitle, setStatusTitle] = createSignal(false)

export { statusTitle }

export function toggleStatusTitle() {
  setStatusTitle((value) => !value)
  return statusTitle()
}

// Shows whether the open session is working and which session it is, for the terminal's tab or window list.
export function statusTerminalTitle(input: { title?: string; running: boolean }) {
  const state = input.running ? "working" : "ready"
  const name = input.title && !isFallbackTitle(input.title) ? input.title.trim() : ""
  if (!name) return `YukiOshi · ${state}`
  const short = name.length > 40 ? name.slice(0, 37) + "…" : name
  return `YukiOshi · ${state} · ${short}`
}
