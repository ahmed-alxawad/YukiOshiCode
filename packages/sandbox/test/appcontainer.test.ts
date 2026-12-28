import { describe, expect, test } from "bun:test"
import { appContainerPlan, findProgram, within, type EntryKind, type PlanInput, startInFolder } from "../src/appcontainer"

// The plan is made from Windows paths and an injected view of the disk, so these run on every system.
const home = "C:\\Users\\me"
const project = `${home}\\project`
const tree: Record<string, EntryKind> = {
  [home]: "folder",
  [project]: "folder",
  [`${project}\\.git\\config`]: "file",
  [`${project}\\.env-keys`]: "folder",
  [`${project}\\node_modules\\.bin`]: "folder",
  [`${home}\\temp`]: "folder",
  [`${home}\\.ssh`]: "folder",
  [`${home}\\.netrc`]: "file",
  [`${home}\\.bun\\bin`]: "folder",
  [`${home}\\linked`]: "link",
  ["C:\\tools"]: "folder",
  ["C:\\Windows\\System32"]: "folder",
  ["C:\\Windows\\System32\\cmd.exe"]: "file",
}
const lookup = new Map(Object.entries(tree).map(([name, kind]) => [name.toLowerCase(), kind]))
const kind = (target: string) => lookup.get(target.toLowerCase())

function input(change: Partial<PlanInput> = {}): PlanInput {
  return {
    program: "C:\\Windows\\System32\\cmd.exe",
    cwd: project,
    state: `${home}\\AppData\\Local\\YukiOshi\\sandbox\\appcontainer`,
    launcher: "C:\\Program Files\\YukiOshi\\helper.exe",
    home,
    network: "allow",
    writable: [project, `${home}\\temp`, `${home}\\missing`],
    readonly: [`${project}\\.git\\config`, `${home}\\.netrc`],
    hidden: [`${home}\\.ssh`, `${project}\\.env-keys`, `${home}\\gone`],
    readable: [],
    search: [],
    kind,
    ...change,
  }
}

const paths = (roots: ReadonlyArray<{ path: string; write: boolean }>, write: boolean) =>
  roots.filter((root) => root.write === write).map((root) => root.path)

describe("the AppContainer plan", () => {
  test("opens what exists, protects inside writable folders, and lists secrets only inside them", () => {
    const plan = appContainerPlan(input())
    expect(paths(plan.roots, true)).toEqual([project, `${home}\\temp`])
    expect(paths(plan.roots, false)).toEqual([`${project}\\.git\\config`, "C:\\Windows\\System32"])
    // The launcher refuses a plan with any other key (crates/sandbox/src/plan.rs).
    expect(Object.keys(plan).sort()).toEqual(["cwd", "hidden", "network", "roots", "state", "version"])
    expect(plan.hidden).toEqual([{ path: `${project}\\.env-keys`, folder: true }])
  })

  test("deny turns the network off, allow leaves internet access, a proxy is refused", () => {
    expect(appContainerPlan(input()).network).toBe("full")
    expect(appContainerPlan(input({ network: "deny" })).network).toBe("off")
    expect(() => appContainerPlan(input({ network: "proxy" }))).toThrow("allow or deny")
  })

  test("readablePaths and PATH folders of the home folder are read-only; others are not added", () => {
    const plan = appContainerPlan(
      input({
        readable: [`${home}\\.netrc`],
        search: [`${home}\\.bun\\bin`, `${home}\\.ssh`, home, `${home}\\linked`, "C:\\tools", `${project}\\node_modules\\.bin`, "rel"],
      }),
    )
    expect(paths(plan.roots, false)).toEqual([
      `${project}\\.git\\config`,
      `${home}\\.netrc`,
      `${home}\\.bun\\bin`,
      "C:\\Windows\\System32",
    ])
  })

  test("refuses the home folder, secrets, links, network folders and a cwd it does not show", () => {
    expect(() => appContainerPlan(input({ writable: [home] }))).toThrow("whole home folder")
    expect(() => appContainerPlan(input({ writable: ["c:\\users"], kind: () => "folder", hidden: [] }))).toThrow("home folder")
    expect(() => appContainerPlan(input({ readable: [`${home}\\.ssh`] }))).toThrow("hidden")
    expect(() => appContainerPlan(input({ writable: [`${home}\\linked`] }))).toThrow("link or junction")
    expect(() => appContainerPlan(input({ writable: ["\\\\server\\share"], kind: () => "folder", hidden: [] }))).toThrow(
      "local drive",
    )
    expect(() => appContainerPlan(input({ cwd: "C:\\elsewhere" }))).toThrow("cannot start in")
    expect(() => appContainerPlan(input({ launcher: `${project}\\helper.exe` }))).toThrow("relies on")
  })

  test("compares paths as Windows does", () => {
    expect(within("C:/A/b", "c:\\a")).toBe(true)
    expect(within("C:\\ab", "C:\\a")).toBe(false)
    expect(within("C:\\a", "C:\\")).toBe(true)
  })

  test("finds a program by full path only, never a batch file or a relative path", () => {
    expect(findProgram("cmd", ["C:\\Windows\\System32"], kind)).toBe("C:\\Windows\\System32\\cmd.exe")
    expect(findProgram("run.bat", ["C:\\tools"], () => "file")).toBe("C:\\tools\\run.bat.exe")
    expect(() => findProgram(".\\cmd.exe", [], kind)).toThrow("cannot find")
    expect(() => findProgram("cmd", [".", "relative"], () => "file")).toThrow("cannot find")
  })
})

test("PowerShell is moved to the folder of the command, with quotes and brackets kept", () => {
  const args = ["-NoProfile", "-Command", "ls"]
  const [, , script] = startInFolder("C:\\x\\pwsh.exe", args, "C:\\Users\\o'brien\\a [1]")
  expect(script).toContain("-Root 'C:\\Users\\o''brien\\a [1]'")
  expect(script!.endsWith("; ls")).toBe(true)
  expect(startInFolder("C:\\x\\cmd.exe", ["/c", "dir"], "C:\\a")).toEqual(["/c", "dir"])
  const own = ["-Command", "param($a) $a"]
  expect(startInFolder("powershell.exe", own, "C:\\a")).toEqual(own)
})
