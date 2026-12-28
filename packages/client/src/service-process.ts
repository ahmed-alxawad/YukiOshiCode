import { stat } from "node:fs/promises"
import { processMark, startTime } from "./process-start.js"
import type { Info } from "./service.js"
import { probeResult } from "./service-probe.js"

// The start time has whole seconds on some systems, and file systems round their times too.
const CLOCK_TOLERANCE = 3_000

/**
 * Whether the registered pid still is the service that wrote `file`. A service that was killed leaves its
 * registration behind, and the system may give its pid to another program, which must not be stopped.
 *
 * A process that started before the file was written is the service, also when it hangs and cannot answer. So is one
 * whose start time the system does not tell: a hanging service must stay stoppable. One that seems to have started
 * later still is the service when it answers as such, because the clock may have been set since.
 */
export async function isRegisteredService(info: Info, file: string) {
  if (info.started !== undefined) {
    const mark = await processMark(info.pid)
    if (mark !== undefined) return mark === info.started
  }
  const [started, written] = await Promise.all([
    startTime(info.pid).catch(() => undefined),
    stat(file).then(
      (entry) => entry.mtimeMs,
      () => undefined,
    ),
  ])
  if (started === undefined || written === undefined || started <= written + CLOCK_TOLERANCE) return true
  return (await probeResult(info)).service !== undefined
}
