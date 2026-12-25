/**
 * Queues items for one reader. Items stay in order and none is lost while the reader is busy.
 * Closing with an error makes the reader throw once the queue is empty.
 */
export class Mailbox<T> {
  private readonly items: T[] = []
  private wake: (() => void) | null = null
  private end: { error: unknown } | null = null

  push(item: T): void {
    if (this.end) return
    this.items.push(item)
    this.notify()
  }

  close(error: unknown = null): void {
    if (this.end) return
    this.end = { error }
    this.notify()
  }

  /** Resolves with the next item, or with undefined once the mailbox is closed cleanly. */
  async next(): Promise<T | undefined> {
    while (this.items.length === 0 && !this.end) {
      await new Promise<void>((resolve) => {
        this.wake = resolve
      })
    }
    const item = this.items.shift()
    if (item !== undefined) return item
    if (this.end?.error) throw this.end.error
    return undefined
  }

  private notify(): void {
    const wake = this.wake
    this.wake = null
    wake?.()
  }
}
