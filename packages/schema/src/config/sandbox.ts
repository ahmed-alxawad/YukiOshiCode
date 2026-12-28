export * as ConfigSandbox from "./sandbox.js"

import { Schema } from "effect"

export const Info = Schema.Struct({
  enabled: Schema.optional(Schema.Boolean).annotate({
    description:
      "Run shell commands inside an OS sandbox (bubblewrap on Linux, sandbox-exec on macOS). Unset: on wherever it can run. false: off. true: refuse commands the sandbox cannot run.",
  }),
  network: Schema.optional(Schema.Literals(["allow", "deny"])).annotate({
    description: "Network policy for sandboxed commands. Default: allow.",
  }),
  windows: Schema.optional(Schema.Literals(["low-integrity", "appcontainer"])).annotate({
    description:
      'Windows only, new. "low-integrity" (default) limits writing only. "appcontainer" also hides sign-in data and private keys and can block the network; a command it cannot run is refused.',
  }),
  writablePaths: Schema.optional(Schema.Array(Schema.String)).annotate({
    description: "Extra folders, beyond the project and YukiOshi's own folders, that sandboxed commands may write to.",
  }),
  readablePaths: Schema.optional(Schema.Array(Schema.String)).annotate({
    description:
      "Sign-in files that sandboxed commands may read, such as ~/.netrc. With \"windows\": \"appcontainer\" also folders of tools to read. Counts in the global config only.",
  }),
}).annotate({ identifier: "ConfigSandbox.Info" })
export interface Info extends Schema.Schema.Type<typeof Info> {}
