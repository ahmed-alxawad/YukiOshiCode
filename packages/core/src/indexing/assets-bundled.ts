/** The extra file of this version's release that code search needs. A built program knows its contents exactly. */
export type CodeSearchAsset = {
  readonly version: string
  readonly name: string
  readonly sha256: string
  readonly size: number
  /** In the order they are packed. Names are plain file names. */
  readonly files: ReadonlyArray<{ readonly name: string; readonly sha256: string; readonly size: number }>
}

// The release build replaces this module (packages/cli/script/build.ts). Run from source, the files are in
// node_modules and nothing is downloaded.
const bundled: CodeSearchAsset | undefined = undefined

export default bundled
