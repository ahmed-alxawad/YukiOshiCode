import { describe, expect, test } from "bun:test"
import fs from "fs/promises"
import os from "os"
import path from "path"

const INSTALL = Bun.fileURLToPath(new URL("../../../install", import.meta.url))
// On Windows the installer first asks PowerShell for the CPU features (Add-Type compiles C# on each start), which
// alone can take longer than the default 30 seconds on a busy runner. Elsewhere the script finishes in well under a second.
const INSTALL_TIMEOUT_MS = process.platform === "win32" ? 120_000 : 30_000

// A fake curl answers the version lookup with a 200 status, records the download path it is given
// and then fails, so the installer stops right after it has created its download directory.
const FAKE_CURL = `#!/bin/sh
out=""
prev=""
for arg in "$@"; do
  if [ "$prev" = "-o" ]; then out="$arg"; fi
  prev="$arg"
done
if [ "$out" = "/dev/null" ]; then printf '200'; exit 0; fi
# GNU stat, then the BSD one of macOS.
dir="$(dirname "$out")"
printf '%s %s\\n' "$out" "$(stat -c %a "$dir" 2>/dev/null || stat -f %Lp "$dir")" >> "$FAKE_CURL_LOG"
exit 22
`

// On Windows the installer runs in the bash of Git; a plain "bash" can be the launcher of WSL. The one in usr\bin, not
// bin\bash.exe: the latter puts Git's own folders, and so the real curl, in front of the PATH given to it.
const GIT_TOOLS = path.join(process.env.ProgramFiles ?? "C:\\Program Files", "Git", "usr", "bin")
const BASH = process.platform === "win32" ? path.join(GIT_TOOLS, "bash.exe") : "bash"
// Windows names are case-free: the host's `Path` beside a `PATH` of the test would leave open which one counts.
const hostEnvironment = () =>
  Object.fromEntries(Object.entries(process.env).filter(([name]) => name.toUpperCase() !== "PATH"))
// The shell of Git reads Windows paths written with forward slashes.
const posix = (value: string) => value.replaceAll("\\", "/")

describe("install script", () => {
  test("downloads into a new private directory, not a predictable one", async () => {
    const root = await fs.mkdtemp(path.join(os.tmpdir(), "install-script-"))
    try {
      const bin = path.join(root, "bin")
      const tmp = path.join(root, "tmp")
      const log = path.join(root, "curl.log")
      await fs.mkdir(bin)
      await fs.mkdir(tmp)
      await Bun.write(path.join(bin, "curl"), FAKE_CURL)
      await fs.chmod(path.join(bin, "curl"), 0o755)
      // A function beats every PATH search, whatever a shell puts in front of PATH: the real curl is never reached.
      // The installer wants unzip on Windows, which a runner may lack; it stops before it unpacks anything.
      const functions = path.join(root, "functions.sh")
      await Bun.write(functions, `curl() { '${posix(path.join(bin, "curl"))}' "$@"; }\nunzip() { return 1; }\n`)

      const proc = Bun.spawn([BASH, INSTALL, "--version", "0.3.6"], {
        // Windows programs the installer starts (PowerShell, for the CPU check) need the host's variables such as
        // SystemRoot and TEMP; the test's own folders replace only what the test controls.
        env: {
          ...(process.platform === "win32" ? hostEnvironment() : {}),
          PATH: [bin, ...(process.platform === "win32" ? [GIT_TOOLS] : []), process.env.PATH ?? ""].join(path.delimiter),
          HOME: path.join(root, "home"),
          TMPDIR: posix(tmp),
          FAKE_CURL_LOG: posix(log),
          TERM: "dumb",
          BASH_ENV: posix(functions),
        },
        stdin: "ignore",
        stdout: "pipe",
        stderr: "pipe",
      })
      const [exit, stdout, stderr] = await Promise.all([
        proc.exited,
        new Response(proc.stdout).text(),
        new Response(proc.stderr).text(),
      ])
      // Without the record the installer stopped before its download: what it said tells why.
      if (!(await Bun.file(log).exists()))
        throw new Error(`the installer never reached its download (exit ${exit})\n${stdout}\n${stderr}`)

      // The installer removes its directory on exit, so the mode is read while curl runs.
      const [download, mode] = (await fs.readFile(log, "utf8")).trim().split(" ")
      const dir = path.dirname(download)
      // The shell of Git names the same folder its own way, and it has no permission bits to report.
      if (process.platform === "win32") expect(path.posix.basename(path.posix.dirname(dir))).toBe("tmp")
      else expect(path.dirname(dir)).toBe(tmp)
      expect(path.basename(dir)).not.toMatch(/^yukioshi_install_\d+$/)
      if (process.platform !== "win32") expect(mode).toBe("700")
    } finally {
      await fs.rm(root, { recursive: true, force: true })
    }
  }, INSTALL_TIMEOUT_MS)
})
