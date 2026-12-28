import path from "node:path"

/**
 * The plan of `"sandbox": { "windows": "appcontainer" }`: one command in the AppContainer that background agent jobs
 * use (crates/sandbox/src/windows). Its launcher gives the program only the folders named here, so the home folder
 * and what is in it cannot be read unless it is listed. Nothing here touches the disk: what exists is asked through
 * `kind`, so the rules are tested on every system.
 */

export type EntryKind = "folder" | "file" | "link" | undefined

export interface PlanInput {
  readonly program: string
  readonly cwd: string
  /** Where the launcher records what it granted, so that a later run takes back what a crash left. */
  readonly state: string
  readonly launcher: string
  readonly home: string
  readonly network: "allow" | "deny" | "proxy"
  readonly writable: ReadonlyArray<string>
  /** Kept read-only: git config and hooks, and YukiOshi's own folders. Only those inside a writable folder matter. */
  readonly readonly: ReadonlyArray<string>
  /** Private keys and sign-in data. */
  readonly hidden: ReadonlyArray<string>
  /** The user's own `readablePaths`. */
  readonly readable: ReadonlyArray<string>
  /** The entries of PATH. Those in the home folder are made readable, so that tools installed there start. */
  readonly search: ReadonlyArray<string>
  readonly kind: (target: string) => EntryKind
}

interface Root {
  readonly path: string
  readonly folder: boolean
  readonly write: boolean
}

const key = (value: string) => path.win32.resolve(value).toLowerCase()

/** Whether `inner` is `outer` or lies in it, ignoring letter case as Windows does. */
export function within(inner: string, outer: string) {
  const [a, b] = [key(inner), key(outer)]
  return a === b || a.startsWith(b.endsWith("\\") ? b : `${b}\\`)
}

// The launcher takes paths on a drive only, and never a whole drive.
const onDrive = (target: string) => /^[a-z]:[\\/]/i.test(target) && path.win32.resolve(target).length > 3

export function appContainerPlan(input: PlanInput) {
  if (input.network === "proxy") throw new Error('The AppContainer sandbox can only allow or deny the network')
  const hidden = input.hidden.filter((target) => input.kind(target) !== undefined)

  const root = (target: string, write: boolean): Root | undefined => {
    const kind = input.kind(target)
    if (kind === undefined) return undefined
    if (kind === "link") throw new Error(`The AppContainer sandbox cannot use ${target}: it is a link or junction`)
    if (!onDrive(target))
      throw new Error(`The AppContainer sandbox cannot use ${target}: it is not a folder on a local drive`)
    if (within(input.home, target))
      throw new Error(`The AppContainer sandbox does not open ${target}: it holds your whole home folder`)
    const secret = hidden.find((item) => within(target, item))
    if (secret) throw new Error(`The AppContainer sandbox does not open ${target}: it is inside ${secret}, which is hidden`)
    return { path: path.win32.resolve(target), folder: kind === "folder", write }
  }

  const roots: Root[] = []
  const add = (next: Root | undefined) => {
    if (next && !roots.some((item) => key(item.path) === key(next.path))) roots.push(next)
  }
  for (const target of input.writable) add(root(target, true))
  const writable = roots.filter((item) => item.write).map((item) => item.path)
  const inWritable = (target: string) => writable.some((folder) => within(target, folder))
  for (const item of [input.launcher, input.state]) {
    if (inWritable(item)) throw new Error(`The AppContainer sandbox relies on ${item}, which a command could write`)
  }

  // Inside a writable folder a read-only entry is what protects it. Outside, it is not listed and so not open at all.
  for (const target of input.readonly) {
    if (inWritable(target) && !hidden.some((item) => within(target, item))) add(root(target, false))
  }
  for (const target of input.readable) if (!inWritable(target)) add(root(target, false))
  // Only what is below the home folder: the system and program folders are open to AppContainers already, and the
  // rights of other folders may not be ours to change. An entry that cannot be opened safely is left closed.
  for (const target of input.search) {
    if (!onDrive(target) || !within(target, input.home) || inWritable(target)) continue
    if (input.kind(target) !== "folder" || within(input.home, target)) continue
    if (hidden.some((item) => within(target, item) || within(item, target))) continue
    add({ path: path.win32.resolve(target), folder: true, write: false })
  }
  const folder = path.win32.dirname(input.program)
  if (!inWritable(folder)) add(root(folder, false))

  const state = roots.find((item) => within(input.state, item.path))
  if (state) throw new Error(`The AppContainer sandbox relies on ${input.state}, which is inside ${state.path}`)
  if (!inWritable(input.cwd) && !roots.some((item) => within(input.cwd, item.path)))
    throw new Error(`The AppContainer sandbox cannot start in ${input.cwd}: it is outside the folders a command may see`)

  return {
    version: 1,
    network: input.network === "allow" ? "full" : "off",
    cwd: path.win32.resolve(input.cwd),
    state: path.win32.resolve(input.state),
    roots,
    // A hidden entry outside every root is already closed to the program.
    hidden: hidden
      .filter((target) => roots.some((item) => within(target, item.path) && key(target) !== key(item.path)))
      .map((target) => ({ path: path.win32.resolve(target), folder: input.kind(target) === "folder" })),
  }
}

/** The program as a full path. CreateProcess would search the current folder first for a bare name. */
export function findProgram(name: string, search: ReadonlyArray<string>, kind: (target: string) => EntryKind) {
  const names = /\.(exe|com)$/i.test(name) ? [name] : [`${name}.exe`, `${name}.com`]
  const candidates = path.win32.isAbsolute(name)
    ? names
    : /[\\/]/.test(name)
      ? []
      : search.filter((folder) => onDrive(folder)).flatMap((folder) => names.map((item) => path.win32.join(folder, item)))
  const found = candidates.find((item) => kind(item) === "file" || kind(item) === "link")
  if (!found)
    throw new Error(`The AppContainer sandbox cannot find ${name} as a program (.exe); .bat and .cmd files need cmd.exe /c`)
  return found
}

/**
 * PowerShell starts in the drive root when it may not read the folders above its own folder, and an account
 * without administrator rights cannot open C:\\Users to it. A drive rooted at the folder needs nothing above
 * it, so the script first moves there. Other programs, and scripts that must begin with their own statement,
 * are left as they are.
 */
export function startInFolder(program: string, args: ReadonlyArray<string>, cwd: string): string[] {
  const name = path.win32.parse(program).name.toLowerCase()
  const at = args.findIndex((arg) => arg.toLowerCase() === "-command") + 1
  const script = args[at]
  if ((name !== "pwsh" && name !== "powershell") || at === 0 || script === undefined) return [...args]
  if (/^\s*(using\s|param\s*\(|\[CmdletBinding)/i.test(script)) return [...args]
  // PowerShell ends a single-quoted string at typographic quotes too; each is written twice.
  const folder = `'${path.win32.resolve(cwd).replace(/['\u2018\u2019\u201a\u201b]/g, "$&$&")}'`
  const move =
    `if ((Get-Location).ProviderPath -ne ${folder}) ` +
    `{ $null = New-PSDrive -Name Project -PSProvider FileSystem -Root ${folder} -Scope Global; Set-Location Project:\\ }`
  return args.map((arg, index) => (index === at ? `${move}; ${script}` : arg))
}
