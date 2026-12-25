import { describe, expect, test } from "bun:test"
import { launchdServicePlist, systemdUnit, windowsTaskXml, type ServiceInput } from "../../src/agents/service"

const input: ServiceInput = {
  binary: "/home/alice/.local/bin/yukioshi-agentd",
  dataDir: "/home/alice/.local/share/yukioshi",
  home: "/home/alice",
  pathEnv: "/usr/local/bin:/usr/bin:/bin",
  env: { XDG_CONFIG_HOME: "/home/alice/.config" },
}

describe("systemd user unit", () => {
  test("starts the backend with its data folder and keeps it running", () => {
    const unit = systemdUnit(input)
    expect(unit).toContain(
      'ExecStart="/home/alice/.local/bin/yukioshi-agentd" "--data-dir" "/home/alice/.local/share/yukioshi" "--keep-running"',
    )
    expect(unit).toContain("Type=simple")
    expect(unit).toContain("Restart=on-failure")
  })

  test("stops only the backend process, so agent processes survive a restart", () => {
    expect(systemdUnit(input)).toContain("KillMode=process")
  })

  test("is wanted by the user session", () => {
    expect(systemdUnit(input)).toContain("[Install]\nWantedBy=default.target")
  })

  test("sets PATH and the carried settings as Environment lines", () => {
    const unit = systemdUnit(input)
    expect(unit).toContain('Environment="PATH=/usr/local/bin:/usr/bin:/bin"')
    expect(unit).toContain('Environment="HOME=/home/alice"')
    expect(unit).toContain('Environment="XDG_CONFIG_HOME=/home/alice/.config"')
  })

  test("escapes systemd specifiers, variables and quotes in paths", () => {
    const unit = systemdUnit({ ...input, dataDir: '/srv/100%/"yuki" $HOME' })
    expect(unit).toContain('"/srv/100%%/\\"yuki\\" $$HOME"')
  })

  test("keeps a path with spaces as one argument", () => {
    const unit = systemdUnit({ ...input, binary: "/opt/Yuki Oshi/yukioshi-agentd" })
    expect(unit).toContain('ExecStart="/opt/Yuki Oshi/yukioshi-agentd"')
  })

  test("refuses a line break in a path, which would add a unit directive", () => {
    expect(() => systemdUnit({ ...input, dataDir: "/home/alice/x\nExecStartPre=/bin/evil" })).toThrow(
      "Invalid data folder: contains a line break",
    )
  })

  test("refuses a relative backend path", () => {
    expect(() => systemdUnit({ ...input, binary: "yukioshi-agentd" })).toThrow("expected an absolute path")
  })

  test("refuses a carried setting that would replace PATH", () => {
    expect(() => systemdUnit({ ...input, env: { PATH: "/tmp" } })).toThrow("Cannot override PATH")
  })
})

describe("macOS LaunchAgent", () => {
  test("has the fixed label and starts the backend at load", () => {
    const plist = launchdServicePlist(input)
    expect(plist).toContain("<key>Label</key>\n  <string>com.yukioshi.agents</string>")
    expect(plist).toContain("<key>RunAtLoad</key>\n  <true/>")
  })

  test("passes the program and its arguments as separate strings", () => {
    const plist = launchdServicePlist(input)
    expect(plist).toContain(
      [
        "    <string>/home/alice/.local/bin/yukioshi-agentd</string>",
        "    <string>--data-dir</string>",
        "    <string>/home/alice/.local/share/yukioshi</string>",
        "    <string>--keep-running</string>",
      ].join("\n"),
    )
  })

  test("restarts only after a failure and keeps agent processes when unloaded", () => {
    const plist = launchdServicePlist(input)
    expect(plist).toContain("<key>SuccessfulExit</key>\n    <false/>")
    expect(plist).toContain("<key>AbandonProcessGroup</key>\n  <true/>")
  })

  test("escapes XML characters in the paths", () => {
    const plist = launchdServicePlist({ ...input, dataDir: "/Users/alice/Yuki & <Oshi>" })
    expect(plist).toContain("/Users/alice/Yuki &amp; &lt;Oshi&gt;")
  })
})

describe("Windows Task Scheduler task", () => {
  test("runs at sign-in with no time limit and one instance", () => {
    const xml = windowsTaskXml({ binary: "C:\\Program Files\\YukiOshi\\yukioshi-agentd.exe", dataDir: "C:\\Users\\alice\\yuki" })
    expect(xml).toContain("<LogonTrigger>")
    expect(xml).toContain("<ExecutionTimeLimit>PT0S</ExecutionTimeLimit>")
    expect(xml).toContain("<MultipleInstancesPolicy>IgnoreNew</MultipleInstancesPolicy>")
    expect(xml).toContain("<RestartOnFailure>")
  })

  test("runs the backend directly when there are no carried settings", () => {
    const xml = windowsTaskXml({ binary: "C:\\yuki\\yukioshi-agentd.exe", dataDir: "C:\\Users\\alice\\yuki" })
    expect(xml).toContain("<Command>C:\\yuki\\yukioshi-agentd.exe</Command>")
    expect(xml).toContain("<Arguments>--data-dir &quot;C:\\Users\\alice\\yuki&quot; --keep-running</Arguments>")
  })

  test("sets carried settings through cmd.exe first", () => {
    const xml = windowsTaskXml({
      binary: "C:\\yuki\\yukioshi-agentd.exe",
      dataDir: "C:\\Users\\alice\\yuki",
      env: { YUKIOSHI_CONFIG: "C:\\cfg" },
    })
    expect(xml).toContain("<Command>cmd.exe</Command>")
    expect(xml).toContain('set &quot;YUKIOSHI_CONFIG=C:\\cfg&quot;')
    expect(xml).toContain('&amp;&amp; &quot;C:\\yuki\\yukioshi-agentd.exe&quot; --data-dir')
  })

  test("refuses a carried value with a quote, which would break the command line", () => {
    expect(() =>
      windowsTaskXml({ binary: "C:\\yuki\\yukioshi-agentd.exe", dataDir: "C:\\yuki", env: { YUKIOSHI_CONFIG: 'a"b' } }),
    ).toThrow("contains a quote, percent sign or line break")
  })

  test("refuses an invalid carried variable name", () => {
    expect(() =>
      windowsTaskXml({ binary: "C:\\yuki\\yukioshi-agentd.exe", dataDir: "C:\\yuki", env: { "A B": "1" } }),
    ).toThrow("Invalid environment variable name")
  })
})
