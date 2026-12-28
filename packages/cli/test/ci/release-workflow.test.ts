import { describe, expect, test } from "bun:test"
import path from "path"
import { assetName } from "../../src/services/release"

// The release workflow runs dependency install scripts, so only the job that publishes may hold a write token.
const repository = path.resolve(import.meta.dir, "../../../..")

type Step = { uses?: string; run?: string; with?: Record<string, unknown> }
type Start = { archive: string; baseline?: string; use_alpine?: boolean }
type Job = {
  needs?: string | string[]
  uses?: string
  permissions?: Record<string, string>
  steps?: Step[]
  strategy?: { matrix: { include: Start[] } }
}
type Workflow = { permissions?: Record<string, string>; jobs: Record<string, Job> }

const read = async (file: string) => Bun.YAML.parse(await Bun.file(path.join(repository, file)).text()) as Workflow
const jobs = (await read(".github/workflows/release.yml")).jobs

// A job may hand its work to another workflow file of this repository: the rules hold for that file's jobs as well.
const callers = Object.values(jobs).filter((job) => job.uses !== undefined)
const called = await Promise.all(callers.map((job) => read(job.uses!)))
const allJobs = [...Object.values(jobs), ...called.flatMap((workflow) => Object.values(workflow.jobs))]

const installsDependencies = (job: Job) => (job.steps ?? []).some((step) => /\bbun install\b/.test(step.run ?? ""))

// Every archive a release publishes, named as the updater asks for them.
const archives = (["linux", "darwin", "win32"] as const).flatMap((platform) =>
  ["x64", "arm64"].flatMap((arch) =>
    [false, true].flatMap((musl) => [false, true].map((baseline) => assetName({ platform, arch, musl, baseline })!)),
  ),
)

describe("release workflow", () => {
  test("every published archive is started once, the musl ones in Alpine", async () => {
    const check = (await read(".github/workflows/release-check.yml")).jobs
    for (const parts of [[jobs.verify, jobs["verify-mac"]], [check["backend-start"]]]) {
      const starts = parts.flatMap((job) => job.strategy!.matrix.include)
      const started = starts.flatMap((start) => [start.archive, ...(start.baseline ? [start.baseline] : [])])
      expect(started.sort()).toEqual([...new Set(archives)].sort())
      for (const start of starts) expect(start.use_alpine ?? false).toBe(start.archive.includes("-musl"))
    }
  })

  test("the job that installs dependencies has read-only permissions and no token", () => {
    const installers = allJobs.filter(installsDependencies)
    expect(installers.length).toBeGreaterThan(0)
    for (const job of installers) {
      expect(job.permissions).toEqual({ contents: "read" })
      expect(JSON.stringify(job)).not.toContain("github.token")
    }
  })

  test("every checkout leaves no git credentials on disk", () => {
    for (const job of allJobs) {
      for (const step of (job.steps ?? []).filter((s) => s.uses?.startsWith("actions/checkout"))) {
        expect(step.with?.["persist-credentials"]).toBe(false)
      }
    }
  })

  test("a called workflow can only read", () => {
    expect(callers.length).toBeGreaterThan(0)
    for (const job of callers) expect(job.permissions).toEqual({ contents: "read" })
    for (const workflow of called) {
      expect(workflow.permissions).toEqual({ contents: "read" })
      expect(JSON.stringify(workflow)).not.toMatch(/github\.token|secrets\./)
    }
  })

  test("the release job, not the build, publishes with write access", () => {
    expect(jobs.release?.permissions?.contents).toBe("write")
    expect(installsDependencies(jobs.release)).toBe(false)
    expect(jobs.verify.needs).toBe("release")
    // No free Mac must not hold up a release, but the Mac archives are still started.
    expect(jobs.publish.needs).toBe("verify")
    expect(jobs["verify-mac"].needs).toBe("release")
    expect(jobs["verify-mac"].steps).toEqual(jobs.verify.steps)
  })
})
