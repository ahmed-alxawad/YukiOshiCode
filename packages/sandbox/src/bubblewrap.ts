import { spawnSync } from "node:child_process"
import { createHash } from "node:crypto"
import { existsSync, readFileSync, readdirSync, realpathSync, rmSync, statSync } from "node:fs"
import path from "node:path"
import { fileURLToPath } from "node:url"
import { Effect, PlatformError } from "effect"
import type { Backend, Launch, Support } from "./backend"
import { hostEnvironment } from "./host-env"
import { assertNotInside } from "./hidden"
import { ancestors, gitProtection, restoreLinks, type GitProtection } from "./git"
import type { PathRule, Profile } from "./profile"
import type { ProxyRuntime } from "./proxy"

declare const YUKIOSHI_SANDBOX_BWRAP_SHA256: string | undefined
declare const YUKIOSHI_SANDBOX_NETWORK_RELAY_PATH: string | undefined
declare const YUKIOSHI_SANDBOX_SECCOMP_PATH: string | undefined

const system = "/usr/bin/bwrap"

function quote(value: string) {
  return `'${value.replaceAll("'", `'\\''`)}'`
}

function command(launch: Launch) {
  if (!launch.shell) return [launch.command, ...launch.args]
  const shell = typeof launch.shell === "string" ? launch.shell : "/bin/sh"
  return [shell, "-c", [launch.command, ...launch.args.map(quote)].join(" ")]
}

function relay() {
  if (typeof YUKIOSHI_SANDBOX_NETWORK_RELAY_PATH === "undefined") {
    return { path: fileURLToPath(new URL("./opencode-sandbox-network-relay.ts", import.meta.url)), environment: {} }
  }
  const target = YUKIOSHI_SANDBOX_NETWORK_RELAY_PATH.startsWith(".")
    ? fileURLToPath(new URL(YUKIOSHI_SANDBOX_NETWORK_RELAY_PATH, import.meta.url))
    : path.resolve(path.dirname(process.execPath), YUKIOSHI_SANDBOX_NETWORK_RELAY_PATH)
  return { path: target, environment: { BUN_BE_BUN: "1" } }
}

function seccomp() {
  if (typeof YUKIOSHI_SANDBOX_SECCOMP_PATH !== "undefined") {
    return path.resolve(path.dirname(process.execPath), YUKIOSHI_SANDBOX_SECCOMP_PATH)
  }
  const entry = fileURLToPath(import.meta.resolve("@anthropic-ai/sandbox-runtime"))
  const arch = process.arch === "arm64" ? "arm64" : process.arch === "x64" ? "x64" : undefined
  return arch ? path.resolve(path.dirname(entry), "../vendor/seccomp", arch, "apply-seccomp") : undefined
}

function exists(rule: PathRule) {
  if (!existsSync(rule.path)) return false
  const entry = statSync(rule.path)
  if (rule.kind === "literal") return entry.isFile()
  return entry.isDirectory()
}

function writable(profile: Profile) {
  const seen = new Set<string>()
  return profile.filesystem.allowWrite
    .filter(exists)
    .filter((rule) => {
      if (seen.has(rule.path)) return false
      seen.add(rule.path)
      return true
    })
    .sort((a, b) => a.path.length - b.path.length)
}

function beneath(root: string, target: string) {
  const relative = path.relative(root, target)
  return relative === "" || (relative !== ".." && !relative.startsWith(`..${path.sep}`) && !path.isAbsolute(relative))
}

function unescape(value: string) {
  return value.replace(/\\([0-7]{3})/g, (_match, code: string) => String.fromCharCode(Number.parseInt(code, 8)))
}

export function parseMountinfo(content: string) {
  return content
    .split("\n")
    .filter(Boolean)
    .map((line) => {
      const value = line.split(" ")[4]
      if (!value) throw new Error("Could not parse /proc/self/mountinfo")
      return unescape(value)
    })
}

function mountpoints() {
  return parseMountinfo(readFileSync("/proc/self/mountinfo", "utf8"))
}

function validate(allow: ReadonlyArray<PathRule>, executable: string, mounts: ReadonlyArray<string>) {
  if (allow.some((rule) => beneath(rule.path, executable))) {
    throw new Error(`Bubblewrap executable is writable by the sandbox profile: ${executable}`)
  }

  for (const rule of allow) {
    if (rule.kind !== "subtree") continue
    const nested = mounts.find((mount) => mount !== rule.path && beneath(rule.path, mount))
    if (nested) throw new Error(`Writable root contains a nested mount point: ${nested}`)
  }
}

function code(cause: unknown) {
  if (typeof cause !== "object" || cause === null || !("code" in cause)) return undefined
  const value = (cause as { code: unknown }).code
  return typeof value === "string" ? value : undefined
}

// Lists one directory during the deny-name scan. A directory that vanished mid-scan
// (ENOENT/ENOTDIR) is treated as empty, and an unreadable directory (EACCES/EPERM)
// yields undefined so the caller can protect it instead of failing the whole scan.
function list(dir: string) {
  try {
    return readdirSync(dir, { withFileTypes: true })
  } catch (cause) {
    const tag = code(cause)
    if (tag === "ENOENT" || tag === "ENOTDIR") return []
    if (tag === "EACCES" || tag === "EPERM") return undefined
    throw cause
  }
}

function scan(root: string, names: ReadonlySet<string>, found: Set<string>) {
  if (names.has(path.basename(root))) {
    found.add(root)
    return
  }
  if (!statSync(root).isDirectory()) return

  const pending = [root]
  while (pending.length > 0) {
    const dir = pending.pop()
    if (!dir) continue
    const entries = list(dir)
    if (!entries) {
      // Fail closed: a nested directory that cannot be enumerated might hide a deny-name
      // match, so it is re-bound read-only as a whole rather than aborting sandbox setup.
      // The writable root itself must stay readable, or there is nothing to scan.
      if (dir === root) throw new Error(`Writable root is not readable: ${root}`)
      found.add(dir)
      continue
    }
    for (const entry of entries) {
      const target = path.join(dir, entry.name)
      if (names.has(entry.name)) {
        found.add(target)
        continue
      }
      if (entry.isDirectory()) pending.push(target)
    }
  }
}

function protectedPaths(profile: Profile, allow: ReadonlyArray<PathRule>) {
  const found = new Set(profile.filesystem.denyWrite.filter((rule) => existsSync(rule.path)).map((rule) => rule.path))
  if (profile.filesystem.denyNames.length === 0) return [...found]

  const names = new Set(profile.filesystem.denyNames)
  for (const rule of allow) {
    if (rule.kind === "subtree") scan(rule.path, names, found)
  }
  return [...found].sort((a, b) => a.length - b.length)
}

// Unix sockets with a path reach the host no matter which network namespace the command runs in,
// because they are addressed through the filesystem. A command that can connect to the session bus,
// the systemd user manager, the Docker socket, an SSH agent or tmux can have the host run anything
// outside the sandbox, and a host resolver socket is a way out when the network is denied. These are
// hidden. Abstract sockets have no path: they belong to the network namespace, so hiding does not
// reach them, and with the network allowed they stay open.
const runDirectories = ["/run/user", "/run/dbus", "/run/podman", "/run/containerd", "/run/libvirt", "/run/nscd"]
const runSockets = ["/run/docker.sock", "/run/containerd/containerd.sock", "/run/snapd.socket", "/run/snapd-snap.socket"]
const tmpDirectories = /^(\.X11-unix|\.ICE-unix|ssh-.*|tmux-.*|dbus-.*|gpg-.*|\.dbus.*)$/

function isDirectory(target: string) {
  try {
    return statSync(target).isDirectory()
  } catch {
    return false
  }
}

function isSocket(target: string) {
  try {
    return statSync(target).isSocket()
  } catch {
    return false
  }
}

function overlaps(allow: ReadonlyArray<PathRule>, target: string) {
  return allow.some((rule) => beneath(rule.path, target) || beneath(target, rule.path))
}

/** Folders that are bound only if they can be: a mount inside one must not stop every command. */
function extra(rules: ReadonlyArray<PathRule>, mounts: ReadonlyArray<string>) {
  return rules
    .filter(exists)
    .filter((rule) => !mounts.some((mount) => mount !== rule.path && beneath(rule.path, mount)))
}

/** Arguments that empty a hidden folder or file. They come last, so nothing binds it back. */
function hidden(paths: ReadonlyArray<string>) {
  return paths
    .filter((target) => existsSync(target))
    .flatMap((target) =>
      statSync(target).isDirectory()
        ? ["--tmpfs", target, "--remount-ro", target]
        : ["--ro-bind", "/dev/null", target],
    )
}

export function hostSocketMasks(
  allow: ReadonlyArray<PathRule>,
  network: Profile["network"]["mode"],
  environment: Readonly<Record<string, string | undefined>> = {},
  tmp = "/tmp",
) {
  const dirs: Array<string> = []
  const files: Array<string> = []
  const hide = network !== "allow" && isDirectory("/run") && !overlaps(allow, "/run")
  if (hide) dirs.push("/run")
  else {
    for (const dir of runDirectories) if (isDirectory(dir) && !overlaps(allow, dir)) dirs.push(dir)
    for (const file of runSockets) if (isSocket(file) && !overlaps(allow, file)) files.push(file)
  }
  try {
    for (const entry of readdirSync(tmp, { withFileTypes: true })) {
      const target = path.join(tmp, entry.name)
      if (overlaps(allow, target)) continue
      if (entry.isDirectory() && tmpDirectories.test(entry.name)) dirs.push(target)
      else if (entry.isSocket()) files.push(target)
    }
  } catch {}
  const agent = environment.SSH_AUTH_SOCK
  if (agent && path.isAbsolute(agent) && isSocket(agent) && !overlaps(allow, agent)) files.push(agent)
  const covered = (target: string) => dirs.some((dir) => dir !== target && beneath(dir, target))
  return { dirs: dirs.filter((dir) => !covered(dir)), files: [...new Set(files)].filter((file) => !covered(file)) }
}

export function generate(
  profile: Profile,
  launch: Launch,
  executable: string,
  mounts = process.platform === "linux" ? mountpoints() : [],
  proxy?: ProxyRuntime,
  git: GitProtection = protection(profile),
): Launch {
  const required = writable(profile)
  validate(required, executable, mounts)
  const optional = extra(
    [
      ...(profile.filesystem.optionalWrite ?? []),
      ...git.writable.map((target) => ({ path: target, kind: "subtree" as const })),
    ],
    mounts,
  )
  const allow = [...required, ...optional].sort((a, b) => a.path.length - b.path.length)
  assertNotInside(allow, profile.filesystem.denyRead ?? [])
  if (allow.some((rule) => beneath(rule.path, executable)))
    throw new Error(`Bubblewrap executable is writable by the sandbox profile: ${executable}`)
  const worker = profile.network.mode === "proxy" ? relay() : undefined
  const filter = profile.network.mode === "proxy" ? seccomp() : undefined
  if (profile.network.mode === "proxy" && (!proxy?.socket || !worker || !filter)) {
    throw new Error("Linux sandbox proxy dependencies are unavailable")
  }
  if (worker) validate(allow, worker.path, mounts)
  if (filter) validate(allow, filter, mounts)
  if (worker) validate(allow, process.execPath, mounts)
  const args = [
    "--unshare-user",
    "--disable-userns",
    "--unshare-pid",
    ...(profile.network.mode !== "allow" ? ["--unshare-net"] : []),
    ...(profile.network.mode === "proxy" ? ["--cap-add", "cap_sys_admin"] : []),
    "--die-with-parent",
    "--new-session",
    "--ro-bind",
    "/",
    "/",
    "--dev",
    "/dev",
  ]

  for (const rule of allow) args.push("--bind", rule.path, rule.path)
  const locked = protectedPaths(profile, required)
  const readonly = [...locked, ...git.readonly]
  const reopen = (profile.filesystem.reopen ?? []).filter(exists).map((rule) => rule.path)
  const masked = profile.filesystem.denyRead ?? []
  const roots = allow.filter((rule) => rule.kind === "subtree").map((rule) => rule.path)
  // A folder that is a mount point cannot be renamed or removed, and so not replaced.
  const pinned = new Set([...git.pinned, ...ancestors([...git.pinned, ...git.links.map((link) => link.path), ...readonly, ...masked], roots)])
  for (const target of [...pinned].sort((a, b) => a.length - b.length)) {
    if (!existsSync(target) || !roots.some((root) => beneath(root, target))) continue
    // Older bubblewrap versions follow a link here and would mount the folder it leads to writable.
    const resolved = realpathSync.native(target)
    if (!roots.some((root) => beneath(realpathSync.native(root), resolved)))
      throw new Error(`The sandbox cannot protect ${target}: it leads outside the writable folders`)
    args.push("--bind", target, target)
  }
  for (const target of locked) args.push("--ro-bind", target, target)
  // Bound again after the folder around them, and before the git places, which stay read-only inside them.
  for (const target of reopen) args.push("--bind", target, target)
  for (const target of git.readonly) args.push("--ro-bind", target, target)
  const masks = hostSocketMasks(allow, profile.network.mode, launch.environment)
  for (const dir of masks.dirs) args.push("--tmpfs", dir)
  for (const file of masks.files) args.push("--ro-bind", "/dev/null", file)
  args.push(...hidden(profile.filesystem.denyRead ?? []))
  if (proxy?.socket) args.push("--ro-bind", proxy.socket, proxy.socket)
  args.push("--proc", "/proc")
  if (launch.cwd) args.push("--chdir", launch.cwd)
  const target = command(launch)
  args.push(
    "--",
    ...(worker && filter && proxy?.socket
      ? [process.execPath, worker.path, proxy.socket, filter, "--", ...target]
      : target),
  )

  return {
    ...launch,
    environment: worker ? { ...launch.environment, ...worker.environment } : launch.environment,
    command: executable,
    args,
  }
}

function protection(profile: Profile) {
  const git = profile.filesystem.git
  return gitProtection(git?.roots ?? [], git?.home ?? "")
}

function bundled() {
  return path.join(path.dirname(process.execPath), "bwrap")
}

function digest() {
  return typeof YUKIOSHI_SANDBOX_BWRAP_SHA256 === "undefined" ? undefined : YUKIOSHI_SANDBOX_BWRAP_SHA256
}

function resolve(executable: string, expected?: string) {
  try {
    if (!path.isAbsolute(executable)) return
    const target = realpathSync.native(executable)
    const entry = statSync(target)
    if (!entry.isFile() || (entry.mode & 0o6000) !== 0) return
    if (expected && createHash("sha256").update(readFileSync(target)).digest("hex") !== expected) return
    return target
  } catch {
    return
  }
}

function probe(executable: string, network = false) {
  const result = spawnSync(
    executable,
    [
      "--unshare-user",
      "--disable-userns",
      "--unshare-pid",
      ...(network ? ["--unshare-net"] : []),
      "--die-with-parent",
      "--new-session",
      "--ro-bind",
      "/",
      "/",
      "--dev",
      "/dev",
      "--proc",
      "/proc",
      "--",
      executable,
      "--version",
    ],
    { encoding: "utf8", env: hostEnvironment(), timeout: 5_000 },
  )
  if (result.status === 0) return undefined
  const detail = result.error?.message ?? (result.stderr.trim() || `exited with status ${result.status}`)
  const capability = network ? "Linux network sandbox" : "Linux sandbox"
  return `${executable} could not create the ${capability}: ${detail}`
}

interface Selection {
  readonly executable: string | undefined
  readonly support: Support
  network: Support | undefined
  proxy: Support | undefined
}

function select(): Selection {
  const override = process.env.YUKIOSHI_SANDBOX_BWRAP_PATH
  const candidates = override
    ? [{ executable: override }]
    : [{ executable: system }, { executable: bundled(), expected: digest() }]
  const failures: Array<string> = []

  for (const candidate of candidates) {
    const executable = resolve(candidate.executable, candidate.expected)
    if (!executable) continue
    const failure = probe(executable)
    if (!failure) return { executable, support: { available: true } satisfies Support, network: undefined, proxy: undefined }
    failures.push(failure)
  }

  return {
    executable: undefined,
    support: {
      available: false,
      reason: failures.at(-1) ?? "No usable Bubblewrap executable is available",
    } satisfies Support,
    network: undefined,
    proxy: undefined,
  }
}

let selected: Selection | undefined

function selection(): Selection {
  if (selected) return selected
  selected =
    process.platform === "linux"
      ? select()
      : {
          executable: undefined,
          support: { available: false, reason: "Bubblewrap requires Linux" } satisfies Support,
          network: undefined,
          proxy: undefined,
        }
  return selected
}

function support(network?: Profile["network"]): Support {
  const selected = selection()
  if (!selected.support.available || !network || network.mode === "allow" || !selected.executable) return selected.support
  if (network?.mode === "proxy" && selected.proxy) return selected.proxy
  if (network?.mode === "deny" && selected.network) return selected.network
  const failure = probe(selected.executable, true)
  if (failure) {
    const value = { available: false, reason: failure }
    if (network?.mode === "proxy") selected.proxy = value
    else selected.network = value
  }
  else if (network?.mode === "proxy") {
    const worker = relay().path
    const filter = seccomp()
    const missing = !existsSync(worker)
      ? worker
      : filter === undefined
        ? "unsupported architecture"
        : !existsSync(filter)
          ? filter
          : undefined
    selected.proxy = missing
      ? { available: false, reason: `Linux sandbox proxy dependency is unavailable: ${missing ?? "unsupported architecture"}` }
      : { available: true }
  } else selected.network = { available: true }
  return network?.mode === "proxy" ? selected.proxy! : selected.network!
}

function setup(cause: unknown, launch: Launch) {
  return PlatformError.systemError({
    _tag: "PermissionDenied",
    module: "Sandbox",
    method: "prepareCommand",
    pathOrDescriptor: launch.command,
    description: cause instanceof Error ? cause.message : "Could not construct the Linux sandbox",
    cause,
  })
}

export const bubblewrap: Backend = {
  support,
  prepare: (profile, launch, proxy) =>
    Effect.gen(function* () {
      const selected = selection()
      const executable = selected.executable
      if (!executable) return launch
      const prepared = yield* Effect.try({
        try: () => {
          const git = protection(profile)
          return { git, launch: generate(profile, launch, executable, undefined, proxy, git) }
        },
        catch: (cause) => setup(cause, launch),
      })
      // A file cannot be locked before it exists, so one the command planted is removed when it ends.
      yield* Effect.addFinalizer(() =>
        Effect.sync(() => {
          for (const target of prepared.git.absent) rmSync(target, { force: true, recursive: true })
          restoreLinks(prepared.git.links)
        }),
      )
      return prepared.launch
    }),
}
