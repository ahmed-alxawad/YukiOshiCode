export * as ConfigShellOptions from "./shell-options.js"

import { Schema } from "effect"
import { PositiveInt, optional } from "../schema.js"

// The shell program itself stays in `shell`; these options say where commands run and how they end.
// Backend and its docker or ssh block are read from global config only: a project cannot send commands elsewhere.
export class Info extends Schema.Class<Info>("Config.ShellOptions")({
  backend: Schema.Literals(["local", "docker", "ssh"]).pipe(optional).annotate({
    description:
      "Where shell commands run: on this machine (local), in a Docker container (docker), or on an SSH host (ssh). Global config only. Defaults to local.",
  }),
  docker: Schema.Struct({
    image: Schema.String,
    network: Schema.String.pipe(optional),
    mount: Schema.Literal("project").pipe(optional),
  })
    .pipe(optional)
    .annotate({ description: "Docker backend settings; image is required. Global config only." }),
  ssh: Schema.Struct({
    host: Schema.String,
    user: Schema.String.pipe(optional),
    port: PositiveInt.pipe(optional),
    identity_file: Schema.String.pipe(optional),
  })
    .pipe(optional)
    .annotate({ description: "SSH backend settings; host is required. Global config only." }),
  kill_on_exit: Schema.Boolean.pipe(optional).annotate({
    description:
      "Stop shell commands that are still running when YukiOshi exits. Off by default, so background servers keep running.",
  }),
}) {}
