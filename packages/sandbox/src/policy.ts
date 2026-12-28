import { existsSync, mkdirSync, readdirSync, readFileSync } from "node:fs"
import path from "node:path"
import type { PathRule, Profile, WindowsMode } from "./profile"

/**
 * The default policy for shell commands: what may be written and what may not be read. It lives here,
 * and not with the callers, so that the tests of this package prove the policy that ships.
 */

// Each entry is a tool's own folder and the download caches inside it. Only caches are listed: a
// folder a program is started from (~/.cargo/bin, ~/.npm/_npx, global installs) stays read-only.
function caches(platform: NodeJS.Platform): ReadonlyArray<readonly [string, ReadonlyArray<string>]> {
  const shared = [
    [".npm", ["_cacache", "_logs"]],
    [".bun", ["install/cache"]],
    [".cargo", ["registry", "git"]],
    ["go", ["pkg/mod"]],
    [".m2", ["repository"]],
    [".gradle", ["caches/modules-2"]],
    [".nuget", ["packages"]],
    [".yarn", ["berry/cache"]],
  ] as const
  if (platform === "darwin")
    return [...shared, ["Library/Caches", ["pip", "Yarn", "go-build"]], ["Library/pnpm", ["store"]]]
  return [
    ...shared,
    [".cache", ["pip", "yarn", "go-build"]],
    [".local/share/pnpm", ["store"]],
  ]
}

/** The cache folders of the tools this user has, created where the tool is there and the cache is not yet. */
export function cacheWrites(home: string, platform: NodeJS.Platform = process.platform): ReadonlyArray<PathRule> {
  const rules = caches(platform).flatMap(([tool, folders]) => {
    if (!existsSync(path.join(home, tool))) return []
    return folders.flatMap((folder) => {
      const target = path.join(home, tool, folder)
      try {
        mkdirSync(target, { recursive: true })
      } catch {
        return []
      }
      return [{ path: target, kind: "subtree" as const }]
    })
  })
  // cargo takes these locks before it reads its registry.
  const locks = [".package-cache", ".global-cache", ".package-cache-mutate"]
    .map((name) => path.join(home, ".cargo", name))
    .filter((file) => existsSync(file))
  return [...rules, ...locks.map((file) => ({ path: file, kind: "literal" as const }))]
}

const BROWSERS = {
  linux: [
    ".mozilla",
    ".config/mozilla",
    ".config/google-chrome",
    ".config/google-chrome-beta",
    ".config/chromium",
    ".config/BraveSoftware",
    ".config/microsoft-edge",
    ".config/vivaldi",
    ".config/opera",
    "snap/firefox",
    "snap/chromium",
    ".var/app/org.mozilla.firefox",
    ".var/app/com.google.Chrome",
    ".var/app/org.chromium.Chromium",
    ".var/app/com.brave.Browser",
    ".var/app/com.microsoft.Edge",
  ],
  darwin: [
    "Library/Application Support/Google/Chrome",
    "Library/Application Support/Firefox",
    "Library/Application Support/Chromium",
    "Library/Application Support/BraveSoftware",
    "Library/Application Support/Microsoft Edge",
    "Library/Application Support/Vivaldi",
    "Library/Application Support/Arc",
    "Library/Safari",
    "Library/Cookies",
  ],
}

// Sign-in data YukiOshi keeps in its data folder: provider and MCP keys, and the database with account tokens.
const CREDENTIALS = /^(auth\.json|mcp-auth\.json|secrets)$|\.db(-wal|-shm)?$/

// Files in the home folder that hold sign-in tokens or passwords. The user can allow one by name.
const SIGN_IN_FILES = [
  ".netrc",
  ".git-credentials",
  ".config/git/credentials",
  ".config/gh/hosts.yml",
  ".docker/config.json",
  ".kube/config",
  ".pypirc",
  ".npmrc",
]

// .npmrc often holds only harmless settings. A value taken from a variable is not a secret in the file.
const NPM_SECRET = /^[^#;\n]*(_authToken|_auth|_password)\s*=\s*(?!\s|"?\$\{)\S/m

function holdsSecret(file: string, npmSettings: string | undefined) {
  if (path.basename(file) !== ".npmrc" && file !== npmSettings) return true
  try {
    return NPM_SECRET.test(readFileSync(file, "utf8"))
  } catch {
    // What cannot be read here cannot be judged, so it stays hidden.
    return true
  }
}

type Variables = Readonly<Record<string, string | undefined>>

/** The same files and key folders where a variable of the user puts them, for example `KUBECONFIG`. */
function movedSignIns(env: Variables) {
  const below = (name: string, ...parts: string[]) => (env[name] ? [path.join(env[name], ...parts)] : [])
  return {
    files: [
      ...below("XDG_CONFIG_HOME", "git", "credentials"),
      ...below("XDG_CONFIG_HOME", "gh", "hosts.yml"),
      ...below("GH_CONFIG_DIR", "hosts.yml"),
      ...below("DOCKER_CONFIG", "config.json"),
      ...(env.KUBECONFIG ?? "").split(path.delimiter),
      ...below("NPM_CONFIG_USERCONFIG"),
      ...below("AWS_SHARED_CREDENTIALS_FILE"),
    ].filter(path.isAbsolute),
    folders: below("GNUPGHOME").filter(path.isAbsolute),
  }
}

/** Private keys and sign-in data that commands may not read. Only those that exist are listed. */
export function hiddenReads(
  home: string,
  data: string | undefined,
  platform: NodeJS.Platform = process.platform,
  readable: ReadonlyArray<string> = [],
  env: Variables = {},
  server: ReadonlyArray<string> = [],
) {
  const moved = movedSignIns(env)
  const fixed = [".ssh", ".aws", ".gnupg", ...(platform === "darwin" ? BROWSERS.darwin : BROWSERS.linux)].map((name) =>
    path.join(home, name),
  )
  // Where the agent backend keeps its program, socket and job table. It is created, so that a command
  // can neither read it nor put its own folder there.
  const agents = data ? path.join(data, "agents") : undefined
  if (agents) mkdirSync(agents, { recursive: true })
  const own = (() => {
    if (!data) return []
    try {
      return readdirSync(data)
        .filter((name) => CREDENTIALS.test(name))
        .map((name) => path.join(data, name))
    } catch {
      return []
    }
  })()
  const signIns = [...SIGN_IN_FILES.map((name) => path.join(home, name)), ...moved.files].filter(
    (file) => !readable.includes(file) && existsSync(file) && holdsSecret(file, env.NPM_CONFIG_USERCONFIG),
  )
  // The local server listens on loopback and its password is in these folders, so a command that reads
  // it reaches the server. Whole folders are hidden: a file created or renamed in them while a command
  // runs cannot be hidden by name.
  const serverFolders = server.map((folder) => {
    mkdirSync(folder, { recursive: true, mode: 0o700 })
    return folder
  })
  return [
    ...[...fixed, ...moved.folders, ...own, ...(agents ? [agents] : [])].filter((target) => existsSync(target)),
    ...serverFolders,
    ...signIns,
  ]
}

export interface PolicyInput {
  /** The project folders. Writable, apart from the git places that start programs. */
  readonly project: ReadonlyArray<string>
  /** Other folders that hold git checkouts and need the same git protection. */
  readonly checkouts?: ReadonlyArray<string>
  /** Further writable folders: the application's own and the user's `writablePaths`. */
  readonly writable: ReadonlyArray<string>
  readonly protected: ReadonlyArray<string>
  /** Writable folders that stay so inside a protected one. */
  readonly reopen?: ReadonlyArray<string> | undefined
  /** Sign-in files the user allows commands to read. */
  readonly readable?: ReadonlyArray<string> | undefined
  readonly temporary: string
  readonly home: string
  /** The folder that holds the application's credential files. */
  readonly data?: string | undefined
  /** The folders of the local server (registration and settings with its password). Hidden as whole folders. */
  readonly server?: ReadonlyArray<string> | undefined
  /** YukiOshi's cache folder. Tools in sandboxed commands get their caches inside it, see `toolCaches`. */
  readonly cache?: string | undefined
  /** The environment the caches are chosen from: a variable the user has set keeps its value. */
  readonly env?: Readonly<Record<string, string | undefined>> | undefined
  readonly network: "allow" | "deny"
  readonly platform?: NodeJS.Platform
  /** How the Windows sandbox runs commands. Unset means low integrity. */
  readonly windows?: WindowsMode | undefined
}

// Tools that read their cache folder from a variable. Their folders for sandboxed commands are their own,
// inside YukiOshi's cache folder: a shared folder of the user would let a sandboxed command plant files
// that a later command outside the sandbox runs (gradle wrapper, node headers, built wheels).
const TOOL_CACHES = {
  UV_CACHE_DIR: "uv",
  CCACHE_DIR: "ccache",
  npm_config_devdir: "node-gyp",
  GRADLE_USER_HOME: "gradle",
} as const

/** The variables that point the tools at their own cache folders, except those the user has set. */
export function toolCaches(cache: string, env: Readonly<Record<string, string | undefined>>): Record<string, string> {
  return Object.fromEntries(
    Object.entries(TOOL_CACHES)
      .filter(([name]) => env[name] === undefined)
      .map(([name, folder]) => [name, path.join(cache, "sandbox", folder)]),
  )
}

// bun and pnpm hard-link installed files to their cache, and a linked file is as writable as the
// project. So installs inside the Windows sandbox get caches of their own.
function ownPackageCaches(temporary: string) {
  const folder = (name: string) => path.join(temporary, "packages", name)
  return {
    BUN_INSTALL_CACHE_DIR: folder("bun"),
    npm_config_cache: folder("npm"),
    npm_config_store_dir: folder("pnpm"),
    pnpm_config_store_dir: folder("pnpm"),
  }
}

export function shellProfile(input: PolicyInput): Profile {
  const platform = input.platform ?? process.platform
  const subtree = (value: string) => ({ path: value, kind: "subtree" as const })
  mkdirSync(input.temporary, { recursive: true })
  const sandboxCache = input.cache ? path.join(input.cache, "sandbox") : undefined
  if (sandboxCache) mkdirSync(sandboxCache, { recursive: true })
  const temporary = { TMPDIR: input.temporary, TMP: input.temporary, TEMP: input.temporary }
  const windows = platform === "win32"
  const container = windows && input.windows === "appcontainer"
  return {
    ...(container ? { windows: "appcontainer" as const, readable: input.readable ?? [] } : {}),
    filesystem: {
      allowWrite: [...input.project, ...input.writable, input.temporary, ...(sandboxCache ? [sandboxCache] : [])].map(subtree),
      // Windows cannot hide or protect anything inside what is writable, and labelling a shared
      // cache would open it, so it has neither.
      optionalWrite: windows ? [] : cacheWrites(input.home, platform),
      denyWrite: input.protected.map(subtree),
      // At low integrity Windows cannot hide anything. An AppContainer can.
      denyRead: windows && !container
        ? []
        : hiddenReads(input.home, input.data, platform, input.readable, input.env ?? process.env, input.server ?? []),
      denyNames: [],
      reopen: [...(input.reopen ?? []), ...(sandboxCache ? [sandboxCache] : [])].map(subtree),
      git: { roots: [...input.project, ...(input.checkouts ?? [])], home: input.home },
      temporaryDirectory: input.temporary,
    },
    network: { mode: input.network, allowedHosts: [] },
    // The system temporary folder is read-only inside, so tools are pointed at the writable one.
    environment: {
      deny: [],
      set: {
        ...temporary,
        ...(windows ? ownPackageCaches(input.temporary) : {}),
        ...(input.cache ? toolCaches(input.cache, input.env ?? process.env) : {}),
      },
    },
  }
}

function installCommand() {
  const release = (() => {
    try {
      return readFileSync("/etc/os-release", "utf8")
    } catch {
      return ""
    }
  })()
  if (/^ID(_LIKE)?=.*(fedora|rhel|centos)/m.test(release)) return "sudo dnf install bubblewrap"
  if (/^ID(_LIKE)?=.*arch/m.test(release)) return "sudo pacman -S bubblewrap"
  if (/^ID(_LIKE)?=.*suse/m.test(release)) return "sudo zypper install bubblewrap"
  return "sudo apt install bubblewrap"
}

// Where bubblewrap is installed and still cannot start, the reason is a setting that protects the whole
// system. It is explained, and no command to turn it off is offered.
const RESTRICTED =
  " bubblewrap is installed but cannot start here, often because the system restricts unprivileged user namespaces, which it needs (on Ubuntu 24.04 and later an AppArmor setting). That restriction protects the whole system, so changing it is not suggested."

/** The command that makes the sandbox work on this machine, where there is one. */
export function fix(platform: NodeJS.Platform = process.platform) {
  if (platform === "linux")
    return existsSync(process.env.YUKIOSHI_SANDBOX_BWRAP_PATH ?? "/usr/bin/bwrap") ? undefined : installCommand()
  return undefined
}

/** Shown once, the first time commands run in the Windows sandbox. */
export const WINDOWS_NOTICE =
  "Shell commands now run in the Windows sandbox. While YukiOshi is open, programs in the project folder run " +
  "restricted, also when you start them yourself. The sandbox limits writing only: commands can read your files, and private keys and sign-in data " +
  "are not hidden, the network is not blocked, and git hooks and config are not protected. Files that bun or pnpm " +
  "linked into the project before can be changed in their shared cache too. " +
  'To switch it off, set "sandbox": { "enabled": false }.'

/** `WINDOWS_NOTICE` for `"windows": "appcontainer"`. */
export const APPCONTAINER_NOTICE =
  "Shell commands now run in a Windows AppContainer (new, not yet proven on many machines). They see the project, " +
  "YukiOshi's temporary folders, your writablePaths and readablePaths, the folders of your PATH and what Windows opens " +
  "to every app. While a command runs, entries are added to the access lists of those folders. Git Bash may not start " +
  'in it: set "shell" to "pwsh". To go back, remove "sandbox": { "windows": "appcontainer" }.'

/** The one notice a user sees when commands run without the sandbox they would have by default. */
export function unavailableNotice(reason: string, platform: NodeJS.Platform = process.platform) {
  const command = fix(platform)
  const advice = command ? ` To turn it on: ${command}.` : platform === "linux" ? RESTRICTED : ""
  return (
    `The sandbox cannot run here, so shell commands run under the permission rules only (${reason}).` +
    advice +
    ` To silence this notice, set "sandbox": { "enabled": false }.`
  )
}

const BLOCKED = [
  /read-only file system/i,
  /device or resource busy/i,
  /operation not permitted/i,
  /permission denied \(publickey/i,
  /could not open a connection to your authentication agent/i,
  /gpg failed to sign|no secret key/i,
  /cannot connect to the docker daemon|docker\.sock/i,
]

const SIGN_IN_FAILED = [
  /could not read (username|password)/i,
  /\bE401\b|\bENEEDAUTH\b/,
  /authentication (required|failed)|you must be logged in/i,
  /gh auth login/i,
  /(\.netrc|git-credentials|hosts\.yml|docker\/config\.json|\.kube\/config|\.pypirc|\.npmrc)[^\n]*permission denied/i,
]

const SIGN_IN_HINT =
  "The sandbox hides sign-in files (~/.netrc, ~/.git-credentials, gh's hosts.yml, Docker's and kube config, ~/.pypirc, and ~/.npmrc if it holds a token), which may be why the command failed. A command that needs one has to run outside the sandbox."

const BLOCKED_ON_WINDOWS = [/access is denied/i, /access to the path .* is denied/i, /\bEPERM\b/, /Win32 error 5\b/]

const WINDOWS_HINT =
  "The command ran inside the sandbox, which may be why it failed: only the project and the temporary folder in %TEMP% are writable, and programs run with fewer rights than usual. Git Bash does not start in it while another Git Bash runs."

const HINT =
  "The command ran inside the sandbox, which may be why it failed: only the project, $TMPDIR and package download caches are writable, private keys and sign-in data (~/.ssh, ~/.aws, ~/.gnupg) are hidden, and git config and hooks are read-only."

const CONFIG_HINT =
  "git could not write its config file: the sandbox keeps it read-only, because settings in it can start programs. Commands such as git remote add, git push -u, git checkout --track and git branch -d write it. Parts of the command may already have happened (a push or a new branch), so check before repeating."

/** What to tell the model after a sandboxed command, if the sandbox seems to have been in its way. */
export function sandboxHint(output: string, code: number | null, platform: NodeJS.Platform = process.platform) {
  // Some of these git commands report success although the config was not written.
  if (/could not (write|lock) config file|unable to write upstream branch configuration/i.test(output))
    return CONFIG_HINT
  if (code === null || code === 0) return undefined
  if (SIGN_IN_FAILED.some((pattern) => pattern.test(output))) return SIGN_IN_HINT
  if (!looksBlocked(output, platform)) return undefined
  return platform === "win32" ? WINDOWS_HINT : HINT
}

/** Whether the output of a failed command looks as if the sandbox stopped it. */
export function looksBlocked(output: string, platform: NodeJS.Platform = process.platform) {
  if (platform === "win32" && BLOCKED_ON_WINDOWS.some((pattern) => pattern.test(output))) return true
  // Seatbelt reports a refused write as a plain "Permission denied" or "Operation not permitted".
  return BLOCKED.some((pattern) => pattern.test(output)) || (platform === "darwin" && /permission denied/i.test(output))
}
