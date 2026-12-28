import { createHash } from "node:crypto"
import { chunkFile } from "./chunk"
import { withRetries } from "./embed/retry"
import {
  clampBatchSize,
  clampRetries,
  defaultMinScore,
  estimateTokens,
  limitsFor,
  truncateForEmbedding,
  type ProviderLimits,
} from "./limits"
import { createFileFilter, listFiles, readIndexable, type FileFilter } from "./scan"
import { watchWorkspace, type WorkspaceWatch } from "./watch"
import type { Chunk, Embedder, ProviderName, SearchHit, StoredChunk, VectorStore } from "./types"

export type CodeSearchState = "disabled" | "standby" | "indexing" | "indexed" | "error"

export interface CodeSearchStatus {
  state: CodeSearchState
  message: string
  processedFiles: number
  totalFiles: number
}

export type CodeSearchListener = (status: CodeSearchStatus) => void

export interface CodeSearchOptions {
  provider?: ProviderName
  extensions?: string[]
  batchSize?: number
  retries?: number
  minScore?: number
  maxResults?: number
  watch?: boolean
  /** Files indexed at the same time; each file is still handled by one worker only. */
  fileConcurrency?: number
  /** Delay before the first retry; doubles on each retry. Injectable so tests need not wait. */
  retryDelayMs?: number
}

interface ResolvedOptions {
  provider: ProviderName | undefined
  extensions: string[] | undefined
  batchSize: number
  retries: number
  minScore: number
  maxResults: number
  watch: boolean
  fileConcurrency: number
  retryDelayMs: number
}

/** How many times a failed start is tried again in one start() call. */
const START_ATTEMPTS = 3
const DEFAULT_FILE_CONCURRENCY = 10
/** A status line names a few skipped entries; the rest are counted. */
const SKIPPED_NAMED = 3

export class CodeSearch {
  private readonly options: ResolvedOptions
  private readonly listeners = new Set<CodeSearchListener>()
  private current: CodeSearchStatus = { state: "standby", message: "Not started", processedFiles: 0, totalFiles: 0 }
  private filter: FileFilter | undefined
  private watcher: WorkspaceWatch | undefined
  private started: Promise<void> | undefined
  private disposed = false
  private starting = false
  /** Files and folders left out because they cannot be read; shown in the status. */
  private readonly skipped = new Set<string>()
  // Every change runs after the previous one, so a file is never embedded twice at once.
  private queue: Promise<void> = Promise.resolve()

  constructor(
    private readonly root: string,
    private readonly embedder: Embedder,
    private readonly store: VectorStore,
    options: CodeSearchOptions = {},
  ) {
    this.options = resolveOptions(options, embedder.model)
  }

  /**
   * Indexes the workspace. A failed start is tried again by the next call, because the
   * failure may be temporary (network, provider outage); a call while indexing joins that run.
   */
  start(): Promise<void> {
    if (this.started === undefined || (this.current.state === "error" && !this.starting)) {
      this.starting = true
      // Set before the queued scan runs, so a search made right away sees that indexing is under way.
      this.setStatus({ state: "indexing", message: "Scanning files", processedFiles: 0, totalFiles: 0 })
      this.started = this.runExclusive(() => this.indexWithRecovery()).finally(() => {
        this.starting = false
      })
    }
    return this.started
  }

  async search(query: string, limit: number): Promise<SearchHit[]> {
    const [vector] = await this.embedder.embed([query], "query")
    if (vector === undefined) throw new Error("Embedder returned no vector for the query")
    return this.store.search(vector, {
      limit: Math.min(limit, this.options.maxResults),
      minScore: this.options.minScore,
    })
  }

  status(): CodeSearchStatus {
    return { ...this.current }
  }

  onStatus(listener: CodeSearchListener): () => void {
    this.listeners.add(listener)
    return () => {
      this.listeners.delete(listener)
    }
  }

  async dispose(): Promise<void> {
    if (this.disposed) return
    this.disposed = true
    // The queue first: a running scan may still be about to start the watcher.
    await this.queue
    await this.watcher?.close()
    await this.queue
    this.listeners.clear()
    await this.store.close()
  }

  private runExclusive(task: () => Promise<void>): Promise<void> {
    const run = this.queue.then(task)
    // The caller receives the failure through `run`; the queue must keep going for later work.
    this.queue = run.catch(() => undefined)
    return run
  }

  /** Each failed attempt is recorded in the status, so the error state shows during the wait. */
  private async indexWithRecovery(): Promise<void> {
    let delay = this.options.retryDelayMs
    for (let attempt = 1; ; attempt++) {
      try {
        await this.recordErrors(() => this.indexAll(true))
        return
      } catch (error) {
        if (attempt >= START_ATTEMPTS || this.disposed) throw error
        await sleep(delay)
        delay *= 2
      }
    }
  }

  private async recordErrors(task: () => Promise<void>): Promise<void> {
    try {
      await task()
    } catch (error) {
      this.setStatus({ ...this.current, state: "error", message: errorMessage(error) })
      throw error
    }
  }

  private async indexAll(watchAfter: boolean): Promise<void> {
    this.setStatus({ state: "indexing", message: "Scanning files", processedFiles: 0, totalFiles: 0 })
    this.skipped.clear()
    this.filter = await createFileFilter(this.root, this.options.extensions, this.skip)
    const paths = await listFiles(this.root, this.filter, this.skip)
    const stored = await this.store.fileHashes()
    await this.removeDeleted(stored, paths)

    this.setStatus({ state: "indexing", message: "Indexing files", processedFiles: 0, totalFiles: paths.length })
    await this.indexPaths(paths, stored)
    // Disposing should not have to wait for a large project to finish embedding.
    if (this.disposed) return
    this.setStatus({ state: "indexed", message: this.skippedNote(), processedFiles: paths.length, totalFiles: paths.length })

    if (watchAfter && !this.disposed && this.options.watch && this.watcher === undefined) {
      this.watcher = await this.startWatching()
    }
  }

  /**
   * Runs a fixed number of workers over the list. On the first failure no new file is started,
   * files already in progress finish, and the first error is thrown.
   */
  private async indexPaths(paths: string[], stored: Map<string, string>): Promise<void> {
    let next = 0
    let failure: { error: unknown } | undefined
    const worker = async (): Promise<void> => {
      while (failure === undefined && !this.disposed && next < paths.length) {
        const path = paths[next++]!
        try {
          await this.indexFile(path, stored.get(path))
        } catch (error) {
          failure ??= { error }
          return
        }
        this.setStatus({ ...this.current, processedFiles: this.current.processedFiles + 1 })
      }
    }
    const workers = Math.min(this.options.fileConcurrency, paths.length)
    await Promise.all(Array.from({ length: workers }, worker))
    if (failure !== undefined) throw failure.error
  }

  private async removeDeleted(stored: Map<string, string>, present: string[]): Promise<void> {
    const listed = new Set(present)
    for (const path of stored.keys()) {
      if (!listed.has(path)) await this.store.removeFile(path)
    }
  }

  private async applyChanges(paths: string[]): Promise<void> {
    const stored = await this.store.fileHashes()
    for (const path of paths) {
      // The ignore rules may have changed since the watcher accepted this path, in the same batch of events.
      if (this.filter?.allowsFile(path)) await this.indexFile(path, stored.get(path))
      else if (stored.has(path)) await this.store.removeFile(path)
    }
    if (this.current.state === "indexed") this.setStatus({ ...this.current, message: this.skippedNote() })
  }

  private readonly skip = (relPath: string): void => {
    this.skipped.add(relPath)
  }

  private skippedNote(): string {
    if (this.skipped.size === 0) return ""
    const names = [...this.skipped].sort()
    const more = names.length > SKIPPED_NAMED ? ` and ${names.length - SKIPPED_NAMED} more` : ""
    return `Skipped, no permission to read: ${names.slice(0, SKIPPED_NAMED).join(", ")}${more}`
  }

  private async indexFile(path: string, storedHash: string | undefined): Promise<void> {
    this.skipped.delete(path)
    const text = await readIndexable(this.root, path, this.skip)
    if (text === undefined) {
      if (storedHash !== undefined) await this.store.removeFile(path)
      return
    }
    const hash = sha256(text)
    if (hash === storedHash) return
    const chunks = await chunkFile(path, text)
    await this.store.replaceFile(path, hash, await this.embedChunks(chunks))
  }

  private async embedChunks(chunks: Chunk[]): Promise<StoredChunk[]> {
    const limits = limitsFor(this.options.provider)
    const stored: StoredChunk[] = []
    for (const batch of planBatches(chunks, this.options.batchSize, limits)) {
      const texts = batch.map((chunk) => truncateForEmbedding(chunk.text, limits.maxTokensPerItem))
      const vectors = await withRetries(
        () => this.embedder.embed(texts, "document"),
        this.options.retries,
        this.options.retryDelayMs,
      )
      if (vectors.length !== batch.length) {
        throw new Error(`Embedder returned ${vectors.length} vectors for ${batch.length} texts`)
      }
      batch.forEach((chunk, index) => stored.push({ ...chunk, vector: vectors[index]! }))
    }
    return stored
  }

  private startWatching(): Promise<WorkspaceWatch> {
    return watchWorkspace({
      root: this.root,
      accepts: (relPath) => this.filter?.allowsFile(relPath) ?? false,
      onChange: (paths) => this.background(() => this.applyChanges(paths)),
      acceptsDirectory: (relPath) => this.filter?.allowsDirectory(relPath) ?? false,
      onRescan: () => this.background(() => this.indexAll(false)),
      onError: (error) => this.background(() => Promise.reject(error)),
    })
  }

  // Watch callbacks cannot return a promise to a caller, so failures are recorded in the status here.
  private background(task: () => Promise<void>): void {
    this.runExclusive(() => this.recordErrors(task)).catch(() => undefined)
  }

  private setStatus(next: CodeSearchStatus): void {
    this.current = next
    for (const listener of this.listeners) listener({ ...next })
  }
}

/**
 * Groups chunks into requests that respect the item count and the provider's token budget.
 * Each text is estimated after truncation, so the budget is checked against what is actually sent.
 */
export function planBatches(chunks: Chunk[], batchSize: number, limits: ProviderLimits): Chunk[][] {
  const batches: Chunk[][] = []
  let current: Chunk[] = []
  let currentTokens = 0
  for (const chunk of chunks) {
    const tokens = Math.min(estimateTokens(chunk.text), limits.maxTokensPerItem)
    const full = current.length >= batchSize || currentTokens + tokens > limits.maxTokensPerBatch
    if (full && current.length > 0) {
      batches.push(current)
      current = []
      currentTokens = 0
    }
    current.push(chunk)
    currentTokens += tokens
  }
  if (current.length > 0) batches.push(current)
  return batches
}

function resolveOptions(options: CodeSearchOptions, model: string): ResolvedOptions {
  return {
    provider: options.provider,
    extensions: options.extensions,
    batchSize: clampBatchSize(options.batchSize ?? 60),
    retries: clampRetries(options.retries ?? 3),
    minScore: options.minScore ?? defaultMinScore(model),
    maxResults: options.maxResults ?? 50,
    watch: options.watch ?? true,
    fileConcurrency: Math.max(1, options.fileConcurrency ?? DEFAULT_FILE_CONCURRENCY),
    retryDelayMs: options.retryDelayMs ?? 500,
  }
}

function sha256(text: string): string {
  return createHash("sha256").update(text).digest("hex")
}

function sleep(ms: number): Promise<void> {
  return new Promise((resolve) => setTimeout(resolve, ms))
}

function errorMessage(error: unknown): string {
  return error instanceof Error ? error.message : String(error)
}
