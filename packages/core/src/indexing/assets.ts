// Code search's native store and grammar files are not part of the program: they are downloaded from this version's
// release the first time code search is used, checked against the hashes built into the program, and unpacked into
// the data folder.
import { lstat, mkdtemp, readdir, readFile, rename, rm, stat, writeFile } from "node:fs/promises"
import path from "node:path"
import { gunzipSync } from "node:zlib"
import { Effect } from "effect"
import type { HttpClient } from "effect/http"
import { privateDirectory, sha256 } from "../util/private-executable.js"
import { download, isAllowedHost } from "../util/release-download.js"
import { releaseBaseUrl, testReleaseBaseUrl } from "@yukioshi/util/release-source"
import type { CodeSearchAsset } from "./assets-bundled.js"

export const FOLDER = "code-search"
/** A copy of the extra file on this computer, for machines without a network. It is checked like a download. */
export const FILE_ENV = "YUKIOSHI_CODE_SEARCH_FILE"
const DOWNLOAD_TIMEOUT_MS = 10 * 60_000

const megabytes = (bytes: number) => Math.max(1, Math.round(bytes / 1024 / 1024))

// The test server of a test or development run may be plain http on this computer.
const allowedHost = (url: URL) =>
  isAllowedHost(url) ||
  (testReleaseBaseUrl() !== undefined && url.protocol === "http:" && ["127.0.0.1", "localhost"].includes(url.hostname))

async function installed(directory: string, asset: CodeSearchAsset) {
  for (const file of asset.files) {
    const target = path.join(directory, file.name)
    const info = await lstat(target).catch(() => undefined)
    if (!info?.isFile() || info.size !== file.size) return false
    if (sha256(await readFile(target)) !== file.sha256) return false
  }
  return true
}

/** The unpacked files appear all at once or not at all, also when two programs unpack at the same time. */
export async function unpack(root: string, asset: CodeSearchAsset, packed: Uint8Array) {
  if (packed.byteLength !== asset.size || sha256(packed) !== asset.sha256)
    throw new Error(`${asset.name} does not match the checksum built into this program; it was not used`)
  const total = asset.files.reduce((sum, file) => sum + file.size, 0)
  const bytes = gunzipSync(packed, { maxOutputLength: total })
  if (bytes.byteLength !== total) throw new Error(`${asset.name} has an unexpected size`)
  const directory = path.join(root, `${asset.version}-${asset.sha256.slice(0, 16)}`)
  const temporary = await mkdtemp(path.join(root, ".tmp-"))
  try {
    let offset = 0
    for (const file of asset.files) {
      // The names come from the program, not from the file; this only guards against a mistake in the build.
      if (path.basename(file.name) !== file.name || file.name.startsWith(".")) throw new Error(`unsafe name ${file.name}`)
      const content = bytes.subarray(offset, (offset += file.size))
      if (sha256(content) !== file.sha256) throw new Error(`${file.name} in ${asset.name} does not match its checksum`)
      await writeFile(path.join(temporary, file.name), content, { mode: 0o600, flag: "wx" })
    }
    await rename(temporary, directory).catch(async () => {
      // Another program was first, or a damaged copy is in the way.
      if (await installed(directory, asset)) return
      await rm(directory, { recursive: true, force: true })
      await rename(temporary, directory).catch(async (error) => {
        if (!(await installed(directory, asset))) throw error
      })
    })
  } finally {
    await rm(temporary, { recursive: true, force: true })
  }
  return directory
}

// One older version stays, for a program of that version that is still running.
async function prune(root: string, keep: string) {
  const names = (await readdir(root)).filter((name) => !name.startsWith(".") && path.join(root, name) !== keep)
  const dated = await Promise.all(
    names.map(async (name) => ({ name, time: (await stat(path.join(root, name))).mtimeMs })),
  )
  for (const old of dated.sort((a, b) => b.time - a.time).slice(1))
    await rm(path.join(root, old.name), { recursive: true, force: true })
}

const paths = (directory: string, asset: CodeSearchAsset) =>
  Object.fromEntries(asset.files.map((file) => [file.name, path.join(directory, file.name)]))

/** The paths of the extra files by name, downloading them first when they are not there. */
export const ensure = (input: {
  readonly asset: CodeSearchAsset
  readonly data: string
  readonly http: HttpClient.HttpClient
  /** Told before anything is downloaded. */
  readonly notify: (message: string) => Effect.Effect<void>
}) =>
  Effect.gen(function* () {
    const { asset } = input
    const root = path.join(input.data, FOLDER)
    const directory = path.join(root, `${asset.version}-${asset.sha256.slice(0, 16)}`)
    const promise = <A>(run: () => Promise<A>) =>
      Effect.tryPromise({ try: run, catch: (cause) => (cause instanceof Error ? cause : new Error(String(cause))) })
    yield* promise(() => privateDirectory(root, FOLDER))
    if (yield* promise(() => installed(directory, asset))) return paths(directory, asset)

    const local = process.env[FILE_ENV]
    const url = `${releaseBaseUrl()}/releases/download/v${asset.version}/${asset.name}`
    const packed = local
      ? yield* promise(async () => {
          // The size is looked at first, so that a wrong path cannot fill the memory.
          if ((await stat(local)).size !== asset.size)
            throw new Error(`${FILE_ENV} is not ${asset.name} of version ${asset.version}; it was not used`)
          return new Uint8Array(await readFile(local))
        })
      : yield* input
          .notify(
            `Code search needs one extra download of ${megabytes(asset.size)} MB (${asset.name}, once per version). Downloading it now.`,
          )
          .pipe(
            Effect.andThen(
              download(input.http, url, {
                name: asset.name,
                limit: asset.size,
                timeout: DOWNLOAD_TIMEOUT_MS,
                allowed: allowedHost,
              }),
            ),
          )
    yield* promise(() => unpack(root, asset, packed))
    yield* promise(() => prune(root, directory)).pipe(Effect.ignore)
    return paths(directory, asset)
  }).pipe(
    Effect.mapError(
      (cause) =>
        new Error(
          `Code search could not be set up: ${cause.message}. To install it without a network, download ${input.asset.name} from the release of version ${input.asset.version} and set ${FILE_ENV} to its path.`,
        ),
    ),
  )
