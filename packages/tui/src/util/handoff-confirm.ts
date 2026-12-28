// While the agent's browser handoff waits, one key must not end it: the user is busy in the browser, and a stray
// Esc or Enter in the terminal would give the browser back. The same choice has to be pressed twice.
const WINDOW_MS = 5000

export function createHandoffConfirm(metadata: () => Readonly<Record<string, unknown>> | undefined, now = Date.now) {
  let armed: { choice: string; at: number } | undefined
  /** The words to show when the key must be pressed again, or undefined when the choice goes through. */
  return (choice: "done" | "dismiss"): string | undefined => {
    if (metadata()?.["kind"] !== "browser-handoff") return undefined
    if (armed?.choice === choice && now() - armed.at <= WINDOW_MS) return undefined
    armed = { choice, at: now() }
    return choice === "done"
      ? "Press again to say you are done with the browser."
      : "Press again to give the browser back without reading anything."
  }
}
