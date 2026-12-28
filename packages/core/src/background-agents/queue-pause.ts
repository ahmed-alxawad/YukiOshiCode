// The pause of the user, held by the backend too: its queue of waiting jobs, held jobs and queued messages does not
// start while the pause lasts. The client file (pause.ts) is the user's state; the backend keeps its own copy in its
// store. Both must agree, so a connect may only make the backend stricter: it never resumes the backend by itself.
import { AgentsError, type AgentsClient } from "@yukioshi/agents"

/** The backend answers this when it is older than the pause methods. */
const METHOD_NOT_FOUND = -32601
/** The backend refuses the call from an agent's own shell or a job's child. */
const NOT_ALLOWED = -32002

/**
 * Sets the backend's queue to the user's pause. Idempotent on the backend. Throws the backend's error, so the caller
 * can say what happened; use queuePauseText to turn it into the words for the user.
 */
export async function setQueuePause(client: AgentsClient, paused: boolean): Promise<void> {
  await client.call(paused ? "jobs.pause" : "jobs.resume_queue", {})
}

/**
 * Makes a running backend hold its queue while the client file says paused. Only ever stricter: a backend that is not
 * paused gets jobs.pause; nothing is sent when the user is not paused. Errors are not raised here (the connect goes on):
 * an older backend without the methods is named by queuePauseText when the user acts on the pause.
 */
export async function holdQueueOnConnect(client: AgentsClient, paused: boolean): Promise<void> {
  if (!paused) return
  await setQueuePause(client, true).catch(() => undefined)
}

/** The words for the user after the backend refused or lacked the queue pause. Undefined when the backend did it. */
export function queuePauseText(error: unknown, paused: boolean): string | undefined {
  if (!(error instanceof AgentsError)) return "The agent backend could not change its queue: " + String(error)
  if (error.rpcCode === METHOD_NOT_FOUND) {
    return paused
      ? "This agent backend is older and cannot hold its queue: jobs already queued or held may still start. Update YukiOshi Code."
      : undefined
  }
  if (error.rpcCode === NOT_ALLOWED) return "The agent backend refused the pause from here: only your own terminal can change it."
  return "The agent backend could not change its queue (" + error.message + "). Jobs queued in it may still start; run the command again."
}
