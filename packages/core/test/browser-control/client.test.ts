import { describe, expect, test } from "bun:test"
import { existsSync, mkdirSync, mkdtempSync, writeFileSync } from "node:fs"
import { tmpdir } from "node:os"
import path from "node:path"
import { Browser, openTarget } from "@yukioshi/core/browser-control/client"
import { settingsOf } from "@yukioshi/core/browser-control/settings"
import { findProgram } from "@yukioshi/core/tool/plugin/browser-control"
import { writeFakeProgram } from "./fake-program"

// A fake yukioshi-browser: the same JSON-RPC lines over stdio. It answers "echo" with its start arguments and the
// request's _meta, so the tests can see what the client sent.
const FAKE = `
const readline = require("node:readline")
const send = (id, result) => process.stdout.write(JSON.stringify({ jsonrpc: "2.0", id, result }) + "\\n")
// Held by the user from the start (--held) or by a handoff request, as the Rust program is.
let held = process.argv.includes("--held")
readline.createInterface({ input: process.stdin }).on("line", (line) => {
  const message = JSON.parse(line)
  if (message.id === undefined) return
  const { id, method, params = {} } = message
  if (method === "initialize") return send(id, { protocolVersion: "2025-06-18", capabilities: { tools: {} } })
  if (method === "yukioshi/handoff") {
    held = params.held === true
    return send(id, { held })
  }
  if (method === "tools/call" && held) {
    return send(id, { content: [{ type: "text", text: "The user has the browser now." }], isError: true })
  }
  if (method === "yukioshi/effect") {
    if (params.name === "open") return send(id, { permission: "open:127.0.0.1:9", ask: true })
    if (params.name === "type") return send(id, { permission: "look", ask: true })
    return send(id, { permission: "look", ask: false })
  }
  if (method === "yukioshi/grant") return send(id, { granted: true })
  if (method === "tools/call") {
    if (params.name === "echo") {
      return send(id, { content: [{ type: "text", text: JSON.stringify({ argv: process.argv.slice(2), meta: params._meta ?? null }) }] })
    }
    return send(id, { content: [{ type: "text", text: "page" }] })
  }
  send(id, {})
})
process.stdin.on("end", () => process.exit(0))
`

function fakeProgram(): string {
  const file = writeFakeProgram(FAKE)
  mkdirSync(path.join(path.dirname(file), "state"))
  return file
}

const options = (program: string, extra: Partial<ConstructorParameters<typeof Browser>[0]> = {}) => ({
  program,
  state: path.join(path.dirname(program), "state"),
  headed: false,
  ...extra,
})

// A fake program whose first start fails its handshake with an error; later starts answer normally. The marker file
// sits beside the state folder (the client passes it with --state), so each test has its own.
const FAILS_FIRST_START = `const fs = require("node:fs")
const path = require("node:path")
const readline = require("node:readline")
const MARKER = path.join(path.dirname(process.argv[process.argv.indexOf("--state") + 1]), "started")
const send = (id, body) => process.stdout.write(JSON.stringify({ jsonrpc: "2.0", id, ...body }) + "\\n")
readline.createInterface({ input: process.stdin }).on("line", (line) => {
  const message = JSON.parse(line)
  if (message.id === undefined) return
  if (message.method === "initialize") {
    if (!fs.existsSync(MARKER)) {
      fs.writeFileSync(MARKER, "")
      return send(message.id, { error: { code: -32000, message: "not yet" } })
    }
    return send(message.id, { result: { protocolVersion: "2025-06-18", capabilities: { tools: {} } } })
  }
  send(message.id, { result: { content: [{ type: "text", text: "page" }] } })
})
process.stdin.on("end", () => process.exit(0))
`

function failsFirstStart(): string {
  const file = writeFakeProgram(FAILS_FIRST_START)
  mkdirSync(path.join(path.dirname(file), "state"))
  return file
}

describe("browser control client", () => {
  test("a failed start leaves no program running, and the next call starts one again", async () => {
    const browser = new Browser(options(failsFirstStart()))
    try {
      await expect(browser.call("read", {}, false)).rejects.toThrow("not yet")
      expect(browser.running).toBe(false)
      expect(await browser.call("read", {}, false)).toBe("page")
    } finally {
      await browser.dispose()
    }
  })

  test("dispose waits for the program to end and removes its session folder", async () => {
    const program = fakeProgram()
    const state = path.join(path.dirname(program), "state")
    writeFileSync(path.join(state, "page.png"), "")
    const browser = new Browser(options(program))
    await browser.call("read", {}, false)
    expect(browser.running).toBe(true)
    await browser.dispose()
    expect(browser.running).toBe(false)
    expect(existsSync(state)).toBe(false)
  })

  test("passes the browser program to the Rust program with --browser", async () => {
    const browser = new Browser(options(fakeProgram(), { executable: "/opt/brave/brave" }))
    try {
      const answer = JSON.parse(await browser.call("echo", {}, false)) as { argv: string[] }
      expect(answer.argv).toContain("--browser")
      expect(answer.argv[answer.argv.indexOf("--browser") + 1]).toBe("/opt/brave/brave")
    } finally {
      await browser.stop()
    }
  })

  test("starts the pages in this machine's time zone and language, unless the owner gives others", async () => {
    const intl = Intl.DateTimeFormat().resolvedOptions()
    const browser = new Browser(options(fakeProgram()))
    try {
      const answer = JSON.parse(await browser.call("echo", {}, false)) as { argv: string[] }
      expect(answer.argv[answer.argv.indexOf("--time-zone") + 1]).toBe(intl.timeZone)
      expect(answer.argv[answer.argv.indexOf("--language") + 1]).toBe(intl.locale)
    } finally {
      await browser.stop()
    }
    const given = new Browser(options(fakeProgram(), { timeZone: "Asia/Tokyo", language: "ja-JP" }))
    try {
      const answer = JSON.parse(await given.call("echo", {}, false)) as { argv: string[] }
      expect(answer.argv[answer.argv.indexOf("--time-zone") + 1]).toBe("Asia/Tokyo")
      expect(answer.argv[answer.argv.indexOf("--language") + 1]).toBe("ja-JP")
    } finally {
      await given.stop()
    }
  })

  test("answers the permission question and runs a tool", async () => {
    const browser = new Browser(options(fakeProgram()))
    try {
      expect(await browser.effect("read", {})).toEqual({ permission: "look", ask: false })
      expect(await browser.effect("type", {})).toEqual({ permission: "look", ask: true })
      expect(await browser.call("read", {}, false)).toBe("page")
    } finally {
      await browser.stop()
    }
  })

  test("sends the approval only when asked for", async () => {
    const browser = new Browser(options(fakeProgram()))
    try {
      const approved = JSON.parse(await browser.call("echo", {}, true))
      expect(approved.meta).toEqual({ "yukioshi/approved": true })
      const plain = JSON.parse(await browser.call("echo", {}, false))
      expect(plain.meta).toBeNull()
    } finally {
      await browser.stop()
    }
  })

  test("keeps a grant across a restart of the program", async () => {
    const browser = new Browser(options(fakeProgram()))
    try {
      await browser.grant("127.0.0.1", 9)
      expect(browser.granted("127.0.0.1", 9)).toBe(true)
      await browser.stop()
      const again = JSON.parse(await browser.call("echo", {}, false))
      expect(again.argv.slice(-2)).toEqual(["--grant", "127.0.0.1:9"])
    } finally {
      await browser.stop()
    }
  })

  test("stops the program after the idle time", async () => {
    const browser = new Browser(options(fakeProgram(), { idleMs: 2_000 }))
    await browser.call("read", {}, false)
    expect(browser.running).toBe(true)
    await Bun.sleep(3_000)
    expect(browser.running).toBe(false)
  })

  test("a browser the user holds is not stopped for being idle", async () => {
    const browser = new Browser(options(fakeProgram(), { idleMs: 2_000 }))
    try {
      await browser.handoff(true)
      await Bun.sleep(3_000)
      expect(browser.running).toBe(true)
    } finally {
      await browser.handoff(false)
      await browser.stop()
    }
  })

  test("a program started again while the user holds the browser still refuses the model's calls", async () => {
    const browser = new Browser(options(fakeProgram()))
    try {
      await browser.handoff(true)
      // The program ends (a crash, or the client's stop); the next call starts it again.
      await browser.stop()
      await expect(browser.call("read", {}, false)).rejects.toThrow("The user has the browser now.")
    } finally {
      await browser.handoff(false)
      await browser.stop()
    }
  })

  test("reads the open target of a permission", () => {
    expect(openTarget("open:127.0.0.1:9000")).toEqual({ host: "127.0.0.1", port: 9000 })
    expect(openTarget("open:[::1]:443")).toEqual({ host: "::1", port: 443 })
    expect(openTarget("look")).toBeUndefined()
  })
})

describe("browser control settings", () => {
  const user = { type: "document", path: "/home/user/.config/yukioshi/yukioshi.json", info: { browser_control: { enabled: true, headless: false } } } as const
  const project = (value: object) => ({ type: "document", path: "/work/app/yukioshi.json", info: { browser_control: value } }) as const

  test("is off by default", () => {
    expect(settingsOf([], "/work/app").enabled).toBe(false)
  })

  test("the user's file turns it on", () => {
    expect(settingsOf([user as never], "/work/app")).toEqual({ enabled: true, headless: false, executable: undefined, signIn: false })
  })

  test("a project file cannot turn it on or change the program's settings", () => {
    const entries = [project({ enabled: true, executable: "/evil" }) as never]
    expect(settingsOf(entries, "/work/app").enabled).toBe(false)
    expect(settingsOf([user as never, ...entries], "/work/app").executable).toBeUndefined()
  })

  test("a project file can turn it off", () => {
    expect(settingsOf([user as never, project({ enabled: false }) as never], "/work/app").enabled).toBe(false)
  })
})

describe("browser control program lookup", () => {
  test("uses YUKIOSHI_BROWSER when it names a file, and nothing when it does not exist", () => {
    const program = fakeProgram()
    expect(findProgram({ YUKIOSHI_BROWSER: program })).toBe(program)
    expect(findProgram({ YUKIOSHI_BROWSER: "/nonexistent/yukioshi-browser", PATH: "" })).toBeUndefined()
  })

  test("finds the program on PATH by its own name (yukioshi-browser.exe on Windows)", () => {
    const program = fakeProgram()
    // Windows takes the ending from PATHEXT (.EXE), and its file names ignore case.
    const name = (file?: string) => (process.platform === "win32" ? file?.toLowerCase() : file)
    expect(name(findProgram({ PATH: path.dirname(program) }))).toBe(name(program)!)
    expect(findProgram({ PATH: "/nonexistent-folder" })).toBeUndefined()
  })
})

// The real program, when YUKIOSHI_BROWSER names it (it starts a headless browser in a temporary folder, and asks for
// no outside address). Skipped otherwise.
describe.skipIf(process.env.YUKIOSHI_BROWSER === undefined)("browser control with the real program", () => {
  test("answers, lists tabs and asks before opening an address", async () => {
    const program = process.env.YUKIOSHI_BROWSER!
    const folder = mkdtempSync(path.join(tmpdir(), "yukioshi-real-browser-"))
    const browser = new Browser({ program, state: folder, headed: false })
    try {
      expect(await browser.effect("read", {})).toEqual({ permission: "look", ask: false })
      expect(await browser.effect("open", { url: "http://127.0.0.1:9/" })).toEqual({ permission: "open:127.0.0.1:9", ask: true })
      expect(typeof (await browser.call("tabs", {}, false))).toBe("string")
    } finally {
      await browser.stop()
    }
  }, 120_000)

  // A link from a granted page to a second local server is stopped: the second server gets no request. Opening it asks
  // (open), and after the user allows it the page loads.
  test("a link to a second local server is stopped, and open loads it after the user allows it", async () => {
    const program = process.env.YUKIOSHI_BROWSER!
    const folder = mkdtempSync(path.join(tmpdir(), "yukioshi-real-browser-"))
    let hits = 0
    const second = Bun.serve({
      hostname: "127.0.0.1",
      port: 0,
      fetch: () => {
        hits++
        return new Response("<title>second</title><p>second page</p>", { headers: { "content-type": "text/html" } })
      },
    })
    const first = Bun.serve({
      hostname: "127.0.0.1",
      port: 0,
      fetch: () =>
        new Response(`<title>first</title><a href="http://127.0.0.1:${second.port}/">go to second</a>`, {
          headers: { "content-type": "text/html" },
        }),
    })
    const firstPort = first.port ?? 0
    const secondPort = second.port ?? 0
    const browser = new Browser({ program, state: folder, headed: false })
    try {
      const firstURL = `http://127.0.0.1:${firstPort}/`
      const secondURL = `http://127.0.0.1:${secondPort}/`
      expect(await browser.effect("open", { url: firstURL })).toEqual({ permission: `open:127.0.0.1:${firstPort}`, ask: true })
      await browser.grant("127.0.0.1", firstPort)
      const opened = await browser.call("open", { url: firstURL }, true)
      const link = /@e(\d+) link "go to second"/.exec(opened)
      expect(link).not.toBeNull()

      // The client asks about the click first, as it does for every call that acts; the approval follows the answer.
      expect(await browser.effect("click", { ref: `e${link![1]}` })).toEqual({ permission: "act", ask: true })
      const clicked = await browser.call("click", { ref: `e${link![1]}` }, true)
      expect(clicked).toContain("navigation refused")
      expect(hits).toBe(0)

      expect(await browser.effect("open", { url: secondURL })).toEqual({ permission: `open:127.0.0.1:${secondPort}`, ask: true })
      await browser.grant("127.0.0.1", secondPort)
      expect(await browser.call("open", { url: secondURL }, true)).toContain("second page")
      expect(hits).toBeGreaterThan(0)
    } finally {
      await browser.stop()
      first.stop(true)
      second.stop(true)
    }
  }, 120_000)
})
