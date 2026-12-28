import { relative, basename, extname, sep } from "node:path"
import type { AsyncSubscription, SubscribeCallback } from "@parcel/watcher"
// parcel ships no types for its wrapper; the result is typed where it is used.
// @ts-ignore
import { createWrapper } from "@parcel/watcher/wrapper.js"

// Subscription can hang on some platforms; failing loudly beats an index that never updates.
const SUBSCRIBE_TIMEOUT_MS = 10_000
// Editors write several events per save; batching them avoids re-embedding a half-written file.
const DEBOUNCE_MS = 300
const IGNORED_DIRECTORIES = [".git", "node_modules"]
const IGNORE_FILE_NAMES = new Set([".gitignore", ".opencodeignore", ".yukioshiignore", ".kilocodeignore"])

type Watcher = Pick<typeof import("@parcel/watcher"), "subscribe">

let binding: (() => unknown) | undefined

/**
 * A built program cannot use parcel's own lookup of its native file, so the host passes a loader for it.
 * Left unset, as in tests, the package loads it itself.
 */
export function useWatcherBinding(load: () => unknown): void {
  binding = load
}

// Loaded on first watch, so that a missing native file fails the watch with its reason, not the whole package.
async function loadWatcher(): Promise<Watcher> {
  if (binding !== undefined) return createWrapper(binding()) as Watcher
  return import("@parcel/watcher")
}

export interface WorkspaceWatchOptions {
  root: string
  /** The scan filter: true for paths that belong in the index. */
  accepts(relPath: string): boolean
  onChange(relPaths: string[]): void
  /** Ignore rules or a whole directory changed, so single paths are not enough. */
  onRescan(): void
  /** False for directories the scan never enters. */
  acceptsDirectory(relPath: string): boolean
  onError(error: Error): void
}

export interface WorkspaceWatch {
  close(): Promise<void>
}

export async function watchWorkspace(options: WorkspaceWatchOptions): Promise<WorkspaceWatch> {
  const batcher = createBatcher(options)
  const subscription = await subscribeWithTimeout(options.root, (error, events) => {
    if (error) return options.onError(error)
    batcher.add(events.map((event) => ({ path: toRelative(options.root, event.path), type: event.type })))
  })
  return {
    async close() {
      batcher.cancel()
      await subscription.unsubscribe()
    },
  }
}

interface Change {
  path: string
  type: "create" | "update" | "delete"
}

interface Batcher {
  add(events: Change[]): void
  cancel(): void
}

function createBatcher(options: WorkspaceWatchOptions): Batcher {
  const changed = new Set<string>()
  let rescan = false
  let timer: ReturnType<typeof setTimeout> | undefined

  const flush = () => {
    timer = undefined
    const paths = [...changed]
    const needsRescan = rescan
    changed.clear()
    rescan = false
    // Rules first: a new ignore file changes which of the batched paths count.
    if (needsRescan) options.onRescan()
    if (paths.length > 0) options.onChange(paths)
  }

  // A moved or deleted directory is reported as one path, without the files inside it.
  const isDirectoryChange = ({ path, type }: Change) =>
    type !== "update" && extname(path) === "" && options.acceptsDirectory(path)

  return {
    add(events) {
      for (const event of events) {
        if (IGNORE_FILE_NAMES.has(basename(event.path))) rescan = true
        else if (options.accepts(event.path)) changed.add(event.path)
        else if (isDirectoryChange(event)) rescan = true
      }
      if (rescan || changed.size > 0) {
        clearTimeout(timer)
        timer = setTimeout(flush, DEBOUNCE_MS)
      }
    },
    cancel() {
      clearTimeout(timer)
      timer = undefined
    },
  }
}

async function subscribeWithTimeout(
  root: string,
  callback: SubscribeCallback,
): Promise<AsyncSubscription> {
  const { subscribe } = await loadWatcher()
  let timer: ReturnType<typeof setTimeout> | undefined
  const timeout = new Promise<never>((_, reject) => {
    timer = setTimeout(
      () => reject(new Error(`File watcher did not start within ${SUBSCRIBE_TIMEOUT_MS / 1000} seconds`)),
      SUBSCRIBE_TIMEOUT_MS,
    )
  })
  const pending = subscribe(root, callback, { ignore: IGNORED_DIRECTORIES })
  try {
    return await Promise.race([pending, timeout])
  } catch (error) {
    // A late subscription would keep watching with no owner, so release it once it arrives.
    pending.then((late) => late.unsubscribe(), () => undefined)
    throw error
  } finally {
    clearTimeout(timer)
  }
}

function toRelative(root: string, absolutePath: string): string {
  return relative(root, absolutePath).split(sep).join("/")
}
