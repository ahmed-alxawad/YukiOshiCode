// The background services of one test. All sources share the channel "local" and so one fixed port; two tests, or a
// test and the developer's own service, would meet there. Every settings folder a test uses therefore gets its own
// free port through the normal setting (`port` in the service settings file).
import fs from "node:fs"
import path from "node:path"

const channelFile = "service-local.json"

function freePort() {
  const listener = Bun.listen({ hostname: "127.0.0.1", port: 0, socket: { data() {} } })
  const port = listener.port
  listener.stop(true)
  return port
}

function free(port: number) {
  try {
    Bun.listen({ hostname: "127.0.0.1", port, socket: { data() {} } }).stop(true)
    return true
  } catch {
    return false
  }
}

function read(file: string) {
  if (!fs.existsSync(file)) return {}
  return JSON.parse(fs.readFileSync(file, "utf8")) as { port?: number; pid?: number }
}

export function serviceHomes() {
  const homes = new Map<string, { env: Record<string, string>; port: number }>()
  return {
    /** Call with the environment of a command before it starts. */
    prepare(env: Record<string, string>) {
      const config = path.join(env.XDG_CONFIG_HOME!, "yukioshi", channelFile)
      const key = `${env.XDG_CONFIG_HOME}\n${env.XDG_STATE_HOME}`
      if (homes.has(key)) return
      const current = read(config)
      const port = current.port ?? freePort()
      fs.mkdirSync(path.dirname(config), { recursive: true })
      fs.writeFileSync(config, JSON.stringify({ ...current, port }), { mode: 0o600 })
      homes.set(key, { env: { ...env }, port })
    },
    list: () => [...homes.values()],
    /** What is still running after the services were stopped. Ends it, and says what it was. */
    async leftovers() {
      const found: string[] = []
      for (const home of homes.values()) {
        const end = Date.now() + 10_000
        while (!free(home.port) && Date.now() < end) await Bun.sleep(100)
        if (free(home.port)) continue
        const pid = read(path.join(home.env.XDG_STATE_HOME!, "yukioshi", channelFile)).pid
        if (pid !== undefined) process.kill(pid, "SIGKILL")
        found.push(`a server of this test home still listens on port ${home.port} (registered pid ${pid ?? "none"})`)
      }
      return found
    },
  }
}
