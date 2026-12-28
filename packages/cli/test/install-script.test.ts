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

  // A fake uname makes the installer believe it runs on Windows under Git Bash (MINGW64) on the given machine.
  const fakeWindowsBin = async (root: string, machine: string) => {
    const bin = path.join(root, "bin")
    await fs.mkdir(bin, { recursive: true })
    await Bun.write(
      path.join(bin, "uname"),
      `#!/bin/sh\nif [ "$1" = "-m" ]; then echo ${machine}; else echo MINGW64_NT-10.0-19045; fi\n`,
    )
    // The installer wants unzip on Windows; the download itself is what these tests look at.
    await Bun.write(path.join(bin, "unzip"), "#!/bin/sh\nexit 1\n")
    await fs.chmod(path.join(bin, "uname"), 0o755)
    await fs.chmod(path.join(bin, "unzip"), 0o755)
    return bin
  }

  const runInstaller = async (root: string, bin: string, args: string[], extra: Record<string, string> = {}) => {
    const tmp = path.join(root, "tmp")
    await fs.mkdir(tmp, { recursive: true })
    const proc = Bun.spawn([BASH, INSTALL, ...args], {
      env: {
        ...(process.platform === "win32" ? hostEnvironment() : {}),
        PATH: [bin, ...(process.platform === "win32" ? [GIT_TOOLS] : []), process.env.PATH ?? ""].join(path.delimiter),
        HOME: path.join(root, "home"),
        SHELL: "/bin/sh",
        TMPDIR: posix(tmp),
        TERM: "dumb",
        ...extra,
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
    return { exit, stdout, stderr }
  }

  test("accepts windows-arm64 and downloads its release archive", async () => {
    const root = await fs.mkdtemp(path.join(os.tmpdir(), "install-script-"))
    try {
      const bin = await fakeWindowsBin(root, "aarch64")
      await Bun.write(path.join(bin, "curl"), FAKE_CURL)
      await fs.chmod(path.join(bin, "curl"), 0o755)
      const log = path.join(root, "curl.log")
      const result = await runInstaller(root, bin, ["--version", "0.3.6"], { FAKE_CURL_LOG: posix(log) })
      expect(result.stdout + result.stderr).not.toContain("Unsupported OS/Arch")
      if (!(await Bun.file(log).exists()))
        throw new Error(`the installer never reached its download (exit ${result.exit})\n${result.stdout}\n${result.stderr}`)
      const [download] = (await fs.readFile(log, "utf8")).trim().split(" ")
      expect(path.basename(download)).toBe("yukioshi-windows-arm64.zip")
    } finally {
      await fs.rm(root, { recursive: true, force: true })
    }
  }, INSTALL_TIMEOUT_MS)

  // A fake curl that serves the archive given in FAKE_ARCHIVE; SHA256SUMS fails, which the variable set below allows.
  const FAKE_DOWNLOAD = `#!/bin/sh
out=""
prev=""
for arg in "$@"; do
  if [ "$prev" = "-o" ]; then out="$arg"; fi
  prev="$arg"
done
case "$out" in
  /dev/null) printf '200' ;;
  */SHA256SUMS) exit 22 ;;
  *) cp "$FAKE_ARCHIVE" "$out" ;;
esac
`

  for (const licences of [["LICENSE", "THIRD-PARTY-NOTICES.md"], []]) {
    test.skipIf(process.platform === "win32")(
      `installs an archive with ${licences.length} licence files, keeping them out of the bin folder`,
      async () => {
        const root = await fs.mkdtemp(path.join(os.tmpdir(), "install-script-"))
        try {
          const bin = path.join(root, "bin")
          const stage = path.join(root, "stage")
          await fs.mkdir(bin)
          await fs.mkdir(stage)
          await Bun.write(path.join(bin, "uname"), '#!/bin/sh\nif [ "$1" = "-m" ]; then echo x86_64; else echo Linux; fi\n')
          await Bun.write(path.join(bin, "curl"), FAKE_DOWNLOAD)
          await Bun.write(path.join(stage, "yukioshi"), "#!/bin/sh\necho 9.9.9\n")
          await Promise.all(licences.map((name) => Bun.write(path.join(stage, name), name)))
          for (const file of [path.join(bin, "uname"), path.join(bin, "curl"), path.join(stage, "yukioshi")])
            await fs.chmod(file, 0o755)
          const archive = path.join(root, "release.tar.gz")
          expect(Bun.spawnSync(["tar", "-czf", archive, "-C", stage, "."]).exitCode).toBe(0)

          const result = await runInstaller(root, bin, ["--version", "9.9.9", "--no-modify-path"], {
            FAKE_ARCHIVE: archive,
            YUKIOSHI_INSTALL_ALLOW_UNVERIFIED: "1",
          })
          if (result.exit !== 0)
            throw new Error(`installer failed (exit ${result.exit})\n${result.stdout}\n${result.stderr}`)

          const home = path.join(root, "home", ".yukioshi")
          expect(await fs.readdir(path.join(home, "bin"))).toEqual(["yukioshi"])
          expect((await fs.readdir(home)).sort()).toEqual([...licences, "bin"].sort())
        } finally {
          await fs.rm(root, { recursive: true, force: true })
        }
      },
      INSTALL_TIMEOUT_MS,
    )
  }

  test("installs a Windows binary as yukioshi.exe and keeps the old one as yukioshi.exe.old", async () => {
    const root = await fs.mkdtemp(path.join(os.tmpdir(), "install-script-"))
    try {
      const bin = await fakeWindowsBin(root, "x86_64")
      const installDir = path.join(root, "home", ".yukioshi", "bin")
      await fs.mkdir(installDir, { recursive: true })
      await Bun.write(path.join(installDir, "yukioshi.exe"), "previous\n")
      // A fake release binary: answers --version the way the health check expects.
      const source = path.join(root, "yukioshi-new.exe")
      await Bun.write(source, "#!/bin/sh\necho 9.9.9\n")
      await fs.chmod(source, 0o755)

      const result = await runInstaller(root, bin, ["--binary", source, "--no-modify-path"])
      if (result.exit !== 0) throw new Error(`installer failed (exit ${result.exit})\n${result.stdout}\n${result.stderr}`)

      expect(await Bun.file(path.join(installDir, "yukioshi.exe")).text()).toContain("9.9.9")
      expect(await Bun.file(path.join(installDir, "yukioshi.exe.old")).text()).toBe("previous\n")
      expect(await Bun.file(path.join(installDir, "yukioshi")).exists()).toBe(false)
      expect(await Bun.file(path.join(installDir, "yukioshi.old")).exists()).toBe(false)
    } finally {
      await fs.rm(root, { recursive: true, force: true })
    }
  }, INSTALL_TIMEOUT_MS)
})
