// The HOME of one sign-in is a volume of its own, made for that sign-in and removed after it. Only the files listed
// in KEPT are copied from it to the agent's sign-in volume afterwards; nothing else the program wrote (hooks,
// settings, shell files, plugins, instruction files) is kept. The same list and the same copy rules as the job side
// (crates/vm/src/home.rs). The copy script is the same text as there; keep the two in step.
//
// Pure: arguments only. No shell is started; the engine runs the arguments as a list.
import type { VmEngine } from "./vm-image"
import type { SigninAgent } from "./vm-signin"

/**
 * The files kept between jobs, by exact path in the HOME. Only files that the vendor documents as the place of the
 * sign-in. Config files are not kept: they can hold MCP servers, hooks or settings. OpenCode and Antigravity have no
 * source for the exact file, so nothing is kept for them.
 */
export const KEPT: Readonly<Record<SigninAgent, readonly string[]>> = {
  claude: [".claude/.credentials.json"],
  codex: [".codex/auth.json"],
  antigravity: [],
  opencode: [],
}

/** Plain words a person can read: what is kept, and what that means for later jobs. */
export function keptLines(agent: SigninAgent): string[] {
  const paths = KEPT[agent]
  if (paths.length === 0) {
    return [
      `Kept between jobs for ${agent}: nothing. No vendor source names the sign-in file, so every job of ${agent}`,
      "starts without a sign-in from this volume. Sign in inside the job's own program if it asks.",
    ]
  }
  return [
    `Kept between jobs for ${agent}: only ${paths.join(", ")}. Hooks, settings, plugins and other files of the`,
    "sign-in's HOME are not kept, so a job cannot leave them behind for a later job.",
  ]
}

/** The throwaway HOME of one sign-in: a volume named by this process, so a sweep can remove it after a crash. */
export function homeVolumeName(suffix: string): string {
  return `yukioshi-home-${process.pid}-signin-${suffix}`
}

/** Local driver, no options, and the label that a sweep looks for. */
export function createHomeArgs(name: string): string[] {
  return [
    "volume",
    "create",
    "--driver",
    "local",
    "--label",
    "yukioshi.managed=job-home",
    "--label",
    `yukioshi.backend=${process.pid}`,
    name,
  ]
}

/** Plain removal by the exact name: the engine refuses to remove a volume that a container still uses. */
export function removeHomeArgs(name: string): string[] {
  return ["volume", "rm", name]
}

// The copy script, run by `sh -c` in a helper. Arguments: the source folder, the target folder, then the relative
// paths. A source is copied only when every folder on its way is a real folder (no link) and the file is one regular
// file with one link and at most 1 MiB. The copy goes under a temporary name and is renamed into place.
const COPY_SCRIPT = [
  "set -eu",
  "from=$1; to=$2; shift 2",
  "usable() {",
  "  (",
  "    IFS=/",
  "    set -- $1",
  "    n=$#; i=0; cur=$from",
  '    for c in "$@"; do',
  "      i=$((i + 1)); cur=$cur/$c",
  '      if [ "$i" -lt "$n" ]; then',
  '        [ -d "$cur" ] && [ ! -L "$cur" ] || exit 1',
  "      else",
  '        [ -f "$cur" ] && [ ! -L "$cur" ] || exit 1',
  '        [ "$(stat -c %h "$cur")" = 1 ] || exit 1',
  '        [ "$(stat -c %s "$cur")" -le 1048576 ] || exit 1',
  "      fi",
  "    done",
  "  )",
  "}",
  'for rel in "$@"; do',
  '  if usable "$rel"; then',
  '    parent=${rel%/*}',
  '    if [ -L "$to/$parent" ]; then echo "a link is in the target" >&2; exit 1; fi',
  '    mkdir -p "$to/$parent"',
  '    rm -f -- "${to:?}/${rel:?}.part"',
  '    cp -- "$from/$rel" "$to/$rel.part"',
  '    chmod 600 "$to/$rel.part"',
  '    mv -f -- "$to/$rel.part" "$to/$rel"',
  "  fi",
  "done",
].join("\n")

/** The user the helper runs as: Podman keeps the user's own ids, Docker uses them directly. */
function ownerFlags(engine: VmEngine, uid: number, gid: number): string[] {
  return engine === "podman"
    ? [`--userns=keep-id:uid=${uid},gid=${gid}`, `--user=${uid}:${gid}`]
    : [`--user=${uid}:${gid}`]
}

/**
 * Copies the kept files of one agent from one volume to the other. No network, no capability, a read-only root, no
 * mount but the two volumes, and `--pull=never`: nothing is pulled and nothing else of this computer is reachable.
 */
export function copyArgs(o: {
  readonly engine: VmEngine
  readonly uid: number
  readonly gid: number
  readonly agent: SigninAgent
  readonly image: string
  readonly from: string
  readonly to: string
}): string[] {
  return [
    "run",
    "--rm",
    "--pull=never",
    "--network=none",
    "--read-only",
    "--cap-drop=ALL",
    "--security-opt=no-new-privileges",
    "--pids-limit=64",
    "--memory=256m",
    "--memory-swap=256m",
    "--cpus=1",
    "--entrypoint=sh",
    ...ownerFlags(o.engine, o.uid, o.gid),
    `--mount=type=volume,source=${o.from},target=/from,readonly,volume-nocopy`,
    `--mount=type=volume,source=${o.to},target=/to,volume-nocopy`,
    "--",
    o.image,
    "-c",
    COPY_SCRIPT,
    "sh",
    "/from",
    "/to",
    ...KEPT[o.agent],
  ]
}
