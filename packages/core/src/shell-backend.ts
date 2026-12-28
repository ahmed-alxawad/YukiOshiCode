import { programFile } from "@yukioshi/util/path-program"
import { randomBytes } from "node:crypto"
import path from "node:path"

export type Config = {
  readonly backend?: "local" | "docker" | "ssh"
  readonly docker?: { readonly image: string; readonly network?: string; readonly mount?: "project" }
  readonly ssh?: {
    readonly host: string
    readonly user?: string
    readonly port?: number
    readonly identity_file?: string
  }
}

export type Input = {
  readonly command: string
  readonly cwd: string
  readonly env: NodeJS.ProcessEnv
  readonly root: string
}

export type Plan = {
  readonly file: string
  readonly args: ReadonlyArray<string>
  readonly env: Record<string, string>
  /** Docker container name, so it can be killed together with the local client. */
  readonly container?: string
}

/** Single-quotes text for a POSIX shell. The only special character inside single quotes is the quote itself. */
export function quote(text: string) {
  return `'${text.replaceAll("'", `'\\''`)}'`
}

const HOST = /^[A-Za-z0-9][A-Za-z0-9._:-]*$/
const USER = /^[A-Za-z0-9_][A-Za-z0-9._-]*$/
const IMAGE = /^[A-Za-z0-9][A-Za-z0-9._:/@-]*$/
const NETWORK = /^[A-Za-z0-9][A-Za-z0-9._-]*$/
const ENV_NAME = /^[A-Za-z_][A-Za-z0-9_]*$/
const PROXY_VAR = /^(?:ALL|FTP|GOPHER|HTTP|HTTPS|NO|SOCKS|WS|WSS)_PROXY$/i
const PROXY_USERINFO = /^((?:[A-Za-z][A-Za-z0-9+.-]*:)?\/\/)([^/?#]*)@/
const POSIX_BASE_ENV = new Set(["PATH", "HOME", "USER", "LANG", "TERM", "TMPDIR", "SHELL"])
const WINDOWS_BASE_ENV = new Set(["SYSTEMROOT", "PATHEXT", "COMSPEC", "USERPROFILE", "APPDATA"])
const HOST_ONLY = new Set([
  "PATH",
  "HOME",
  "USER",
  "TMPDIR",
  "SHELL",
  "SYSTEMROOT",
  "PATHEXT",
  "COMSPEC",
  "USERPROFILE",
  "APPDATA",
])

// Backend clients need host plumbing that must never be forwarded into their workloads.
const CLIENT_ONLY: Record<"docker" | "ssh", ReadonlyArray<string>> = {
  docker: ["DOCKER_HOST", "DOCKER_CONTEXT"],
  ssh: ["SSH_AUTH_SOCK"],
}

function isInherited(name: string) {
  if (PROXY_VAR.test(name)) return true
  if (name.startsWith("LC_")) return true
  if (process.platform === "win32") {
    const normalized = name.toUpperCase()
    return POSIX_BASE_ENV.has(normalized) || WINDOWS_BASE_ENV.has(normalized)
  }
  return POSIX_BASE_ENV.has(name)
}

function safeEnvironment(parent: NodeJS.ProcessEnv) {
  const env: Record<string, string> = {}
  for (const [name, value] of Object.entries(parent)) {
    if (typeof value === "string" && isInherited(name)) env[name] = value
  }
  // A backend workload can use a proxy without learning credentials embedded in its URL.
  for (const [name, value] of Object.entries(env)) {
    if (PROXY_VAR.test(name)) env[name] = value.replace(PROXY_USERINFO, "$1")
  }
  return env
}

function addClientEnvironment(env: Record<string, string>, parent: NodeJS.ProcessEnv, backend: "docker" | "ssh") {
  for (const name of CLIENT_ONLY[backend]) {
    const value = parent[name]
    if (typeof value === "string" && value) env[name] = value
  }
}

export function active(config: Config | undefined) {
  return config?.backend === "docker" || config?.backend === "ssh" ? config.backend : undefined
}

/** Refuse combinations that cannot work or would silently weaken the requested isolation. */
export function check(config: Config | undefined, sandboxEnabled: boolean) {
  if (config?.backend === "ssh" && sandboxEnabled)
    throw new Error(
      'sandbox.enabled cannot be combined with shell.backend "ssh": the OS sandbox only confines local processes. Turn one of them off.',
    )
}

export function plan(config: Config, input: Input): Plan {
  if (input.command.includes("\0")) throw new Error("the command cannot contain NUL bytes")
  const env = safeEnvironment(input.env)

  if (config.backend === "docker") {
    const docker = config.docker
    if (!docker?.image || !IMAGE.test(docker.image)) throw new Error("shell.docker.image is missing or invalid")
    const network = docker.network ?? "none"
    if (!NETWORK.test(network)) throw new Error("shell.docker.network is invalid")
    if (/[\0,\r\n]/.test(input.root))
      throw new Error("the project path cannot be mounted into docker (it contains a comma or line break)")

    const relative = path.relative(input.root, input.cwd)
    const inside = relative === "" || (!relative.startsWith("..") && !path.isAbsolute(relative))
    const workdir = inside && relative ? path.posix.join("/work", ...relative.split(path.sep)) : "/work"
    if (!inside)
      console.warn(
        `[shell] ${input.cwd} is outside the project root ${input.root}, which is the only folder mounted into docker; running in /work instead`,
      )

    const container = `yukioshi-${randomBytes(6).toString("hex")}`
    const forwarded = Object.keys(env).filter((name) => !HOST_ONLY.has(name) && ENV_NAME.test(name))
    // Docker selects its daemon from these variables. Add them after choosing what may enter the container.
    addClientEnvironment(env, input.env, "docker")
    return {
      file: "docker",
      args: [
        "run",
        "--rm",
        "-i",
        "--name",
        container,
        "--network",
        network,
        "--mount",
        `type=bind,source=${input.root},target=/work`,
        "-w",
        workdir,
        ...forwarded.flatMap((name) => ["-e", name]),
        docker.image,
        "sh",
        "-c",
        input.command,
      ],
      env,
      container,
    }
  }

  if (config.backend !== "ssh") throw new Error('shell.backend must be "docker" or "ssh" to create a backend plan')
  const ssh = config.ssh
  if (!ssh?.host || !HOST.test(ssh.host)) throw new Error("shell.ssh.host is missing or invalid")
  if (ssh.user !== undefined && !USER.test(ssh.user)) throw new Error("shell.ssh.user is invalid")
  if (ssh.port !== undefined && !(Number.isInteger(ssh.port) && ssh.port > 0 && ssh.port < 65536))
    throw new Error("shell.ssh.port is invalid")
  if (ssh.identity_file !== undefined && /[\0\r\n]/.test(ssh.identity_file))
    throw new Error("shell.ssh.identity_file cannot contain NUL or line break characters")
  if (/[\0\r\n]/.test(input.cwd)) throw new Error("the working directory cannot contain NUL or line break characters")

  addClientEnvironment(env, input.env, "ssh")
  const remote =
    `cd ${quote(input.cwd)} 2>/dev/null || echo ${quote(`yukioshi: ${input.cwd} does not exist on the remote host; running in the remote home folder`)} >&2; ` +
    `sh -c ${quote(input.command)}`
  return {
    file: "ssh",
    args: [
      "-T",
      "-o",
      "BatchMode=yes",
      "-o",
      "ConnectTimeout=10",
      "-o",
      "StrictHostKeyChecking=yes",
      "-o",
      "ClearAllForwardings=yes",
      ...(ssh.port === undefined ? [] : ["-p", String(ssh.port)]),
      ...(ssh.identity_file ? ["-i", ssh.identity_file, "-o", "IdentitiesOnly=yes"] : []),
      ssh.user ? `${ssh.user}@${ssh.host}` : ssh.host,
      // OpenSSH joins command arguments after the destination; keep the remote script as one argument.
      remote,
    ],
    env,
  }
}

/** Best effort: stop a Docker container whose local client was killed. */
export function killContainer(name: string, env: Record<string, string>) {
  let child: ReturnType<typeof import("node:child_process").spawn>
  try {
    // A runtime import keeps the pure planner usable without creating a process.
    const { spawn } = require("node:child_process") as typeof import("node:child_process")
    child = spawn(programFile("docker"), ["kill", name], { env, stdio: "ignore", detached: true })
  } catch (error) {
    console.warn(`[shell] could not spawn docker kill for container ${name}: ${error}`)
    return
  }
  child.on("error", (error) => console.warn(`[shell] could not kill container ${name}: ${error.message}`))
  child.on("exit", (code, signal) => {
    if (code !== 0)
      console.warn(`[shell] docker kill for container ${name} failed (${code !== null ? `exit ${code}` : `signal ${signal}`})`)
  })
  child.unref()
}

/**
 * The remote backend from the config documents. Only the user's own global config may choose docker or ssh: a
 * project file, or config given in the environment, cannot send commands to another host. Later documents win.
 */
export function fromDocuments(
  documents: readonly { readonly path?: string; readonly info: { readonly shell_options?: Config } }[],
  globalDirectory: string,
): Config | undefined {
  const own = documents.filter((item) => item.path !== undefined && path.dirname(item.path) === globalDirectory)
  const merged: Config = Object.assign({}, ...own.map((item) => item.info.shell_options ?? {}))
  return Object.keys(merged).length > 0 ? merged : undefined
}
