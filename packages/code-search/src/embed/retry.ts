/** Runs `fn`, retrying after failures with exponential backoff; the last error is rethrown. */
export async function withRetries<T>(fn: () => Promise<T>, retries: number, delayMs = 500): Promise<T> {
  let delay = delayMs
  for (let attempt = 0; ; attempt++) {
    try {
      return await fn()
    } catch (error) {
      if (attempt >= retries) throw error
      await sleep(delay)
      delay *= 2
    }
  }
}

function sleep(ms: number): Promise<void> {
  return new Promise((resolve) => setTimeout(resolve, ms))
}
