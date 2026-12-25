export type PathKind = "literal" | "subtree"

export interface PathRule {
  readonly path: string
  readonly kind: PathKind
}

export interface FilesystemProfile {
  readonly allowWrite: ReadonlyArray<PathRule>
  readonly denyWrite: ReadonlyArray<PathRule>
  readonly denyNames: ReadonlyArray<string>
  /** `allowWrite` as the caller wrote it, kept by `normalize` for a backend that must see the links. */
  readonly givenWrite?: ReadonlyArray<PathRule> | undefined
  /** Writable where possible: a folder that is missing or has a mount inside is left read-only. */
  readonly optionalWrite?: ReadonlyArray<PathRule> | undefined
  /** Folders and files a command may neither read nor write. */
  readonly denyRead?: ReadonlyArray<string> | undefined
  /** Keep the git places that start programs read-only under these roots. */
  readonly git?: { readonly roots: ReadonlyArray<string>; readonly home: string } | undefined
  readonly temporaryDirectory?: string | undefined
}

export interface NetworkProfile {
  readonly mode: "allow" | "deny" | "proxy"
  readonly allowedHosts: ReadonlyArray<string>
}

export interface EnvironmentProfile {
  readonly deny: ReadonlyArray<string>
  readonly set: Readonly<Record<string, string>>
}

export interface Profile {
  readonly filesystem: FilesystemProfile
  readonly network: NetworkProfile
  readonly environment: EnvironmentProfile
}
