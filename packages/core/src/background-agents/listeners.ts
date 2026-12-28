import { Effect, Scope } from "effect"

// How many clients listen to job events right now, for the whole process. The server's event stream holds one while
// a subscriber asks for the job event. The location's service follows jobs only while this is above zero.
let count = 0
const watchers = new Set<(count: number) => void>()

function change(delta: number) {
  count += delta
  for (const watcher of [...watchers]) watcher(count)
}

export function listeners() {
  return count
}

/** Calls the watcher with the count after each change. Returns the function that stops the calls. */
export function onChange(watcher: (count: number) => void): () => void {
  watchers.add(watcher)
  return () => {
    watchers.delete(watcher)
  }
}

/** Holds one listener until the scope closes: the stream that delivers the job events runs inside it. */
export const listen: Effect.Effect<void, never, Scope.Scope> = Effect.acquireRelease(
  Effect.sync(() => change(1)),
  () => Effect.sync(() => change(-1)),
).pipe(Effect.asVoid)
