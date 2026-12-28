// The agent image of the optional Docker/Podman VM, for `yukioshi debug vm-image pull <image>`. It shows the
// image, where it comes from and its size, and pulls it only when the user answers yes at a terminal. Nothing
// is contacted and nothing is run before that answer. Only the CLI command reaches this module: no project
// file, job, agent or model can start a pull.
import { spawn } from "node:child_process"
import { childEnvironment } from "@yukioshi/util/child-env"

export type VmEngine = "podman" | "docker"

/** Image names: lowercase or uppercase letters, digits and . _ / : @ - only, and no leading dash (no option injection). */
const IMAGE_NAME = /^[a-z0-9][a-z0-9._/:@-]{0,254}$/i

export interface ImageSource {
  readonly registry: string
  /** False when the name has no registry part, so the engine's default search order decides where it comes from. */
  readonly named: boolean
}

/** Where the image comes from, read from its name only. Nothing is contacted. */
export function imageSource(image: string): ImageSource {
  const first = image.split("/")[0] ?? ""
  if (image.includes("/") && (first.includes(".") || first.includes(":") || first === "localhost")) {
    return { registry: first, named: true }
  }
  return { registry: "docker.io", named: false }
}

export function checkImageName(image: string): void {
  if (!IMAGE_NAME.test(image)) throw new Error(`"${image}" is not an image name (letters, digits and . _ / : @ - only)`)
}

/** The lines shown before the question. The size is always unknown: it would need a registry contact before the yes. */
export function imagePlanLines(engine: VmEngine, image: string): string[] {
  const source = imageSource(image)
  const origin = source.named
    ? `registry ${source.registry}`
    : "no registry named: the engine's default search order decides (Docker Hub with Docker)"
  return [
    `image:   ${image}`,
    `source:  ${origin}`,
    "size:    unknown (YukiOshi does not contact the registry before you answer)",
    `command: ${engine} pull ${image}`,
    "The image must contain the agent programs (claude, codex, agy, opencode) that the jobs use.",
  ]
}

export interface PullOptions {
  readonly engine: VmEngine
  readonly image: string
  /** `--yes` as typed by the user: skips the question only; a terminal is still required. */
  readonly yes: boolean
  /** True only when both standard input and standard output are a terminal. */
  readonly terminal: boolean
  readonly ask: (question: string) => Promise<string>
  /** Runs the program with its arguments and returns the exit code. No shell is involved. */
  readonly run: (program: string, args: readonly string[]) => Promise<number>
  readonly write: (line: string) => void
}

export type PullResult =
  | { readonly status: "pulled" }
  | { readonly status: "declined" }
  | { readonly status: "no-terminal" }
  | { readonly status: "failed"; readonly code: number }

export function isYes(answer: string): boolean {
  return /^(y|yes)$/i.test(answer.trim())
}

/** Shows the plan, then pulls only after a yes at a terminal. Default is no; anything but yes declines. */
export async function pullImage(options: PullOptions): Promise<PullResult> {
  checkImageName(options.image)
  for (const line of imagePlanLines(options.engine, options.image)) options.write(line)

  // Without a terminal nobody can answer, so nothing is run (a script or a job cannot approve a pull).
  if (!options.terminal) {
    options.write("No terminal: nothing was pulled. Run this command in a terminal to answer.")
    return { status: "no-terminal" }
  }

  if (!options.yes) {
    const answer = await options.ask("Pull this image now? [y/N] ")
    if (!isYes(answer)) {
      options.write("Not pulled.")
      return { status: "declined" }
    }
  }

  const code = await options.run(options.engine, ["pull", options.image])
  if (code !== 0) return { status: "failed", code }
  return { status: "pulled" }
}

/** The real program runner: no shell, inherited terminal, exit code back. A missing program is exit 127. */
export function runProgram(program: string, args: readonly string[]): Promise<number> {
  return new Promise((resolve) => {
    const child = spawn(program, [...args], { stdio: "inherit", shell: false, env: childEnvironment() })
    child.on("error", () => resolve(127))
    child.on("close", (code) => resolve(code ?? 1))
  })
}
