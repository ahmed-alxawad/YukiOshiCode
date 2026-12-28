import { createSignal } from "solid-js"

// Raw mode gives mouse drags back to the terminal, so text can be selected and
// copied as in a plain terminal. It lives in memory only: it is never saved and
// starts off on every launch. The TUI stops capturing the mouse while it is on.
const [rawMode, setRawMode] = createSignal(false)

export { rawMode }

export function toggleRawMode() {
  setRawMode((value) => !value)
  return rawMode()
}

// The renderer captures the mouse only when the user setting allows it and raw mode is off.
export function mouseCapture(configured: boolean, raw: boolean) {
  return configured && !raw
}
