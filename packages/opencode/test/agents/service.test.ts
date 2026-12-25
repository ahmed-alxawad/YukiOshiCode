import { describe, expect, test } from "bun:test"
import { launchdServicePlist, systemdUnit, windowsLauncherScript, windowsTaskXml, type UnixServiceInput } from "../../src/agents/service"

const input: UnixServiceInput = {
  binary: "/home/alice/.local/bin/yukioshi",
  home: "/home/alice",
  pathEnv: "/usr/local/bin:/usr/bin:/bin",
  env: { XDG_CONFIG_HOME: "/home/alice/.config" },
}

describe("systemd user unit", () => {
  test("starts the stable program with the service arguments", () => {
    expect(systemdUnit(input)).toContain('ExecStart="/home/alice/.local/bin/yukioshi" "agents" "service" "run"')
  })

  test("does not name the versioned backend file", () => {
    expect(systemdUnit(input)).not.toContain("yukioshi-agentd")
  })

  test("stops only the main process and bounds restarts", () => {
    const unit = systemdUnit(input)
    expect(unit).toContain("KillMode=process")
    expect(unit).toContain("Restart=on-failure")
    expect(unit).toContain("StartLimitBurst=5")
    expect(unit).toContain("StartLimitIntervalSec=300")
    expect(unit).toContain("RestartSec=10")
  })

  test("is wanted by the user session", () => {
    expect(systemdUnit(input)).toContain("[Install]\nWantedBy=default.target")
  })

  test("sets PATH, HOME and the carried settings as Environment lines", () => {
    const unit = systemdUnit(input)
    expect(unit).toContain('Environment="PATH=/usr/local/bin:/usr/bin:/bin"')
    expect(unit).toContain('Environment="HOME=/home/alice"')
    expect(unit).toContain('Environment="XDG_CONFIG_HOME=/home/alice/.config"')
  })

  test("escapes systemd specifiers, variables and quotes in paths", () => {
    const unit = systemdUnit({ ...input, binary: '/srv/100%/"yuki" $HOME' })
    expect(unit).toContain('ExecStart="/srv/100%%/\\"yuki\\" $$HOME" "agents"')
  })

  test("keeps a path with spaces as one argument", () => {
    expect(systemdUnit({ ...input, binary: "/opt/Yuki Oshi/yukioshi" })).toContain('ExecStart="/opt/Yuki Oshi/yukioshi"')
  })

  test("refuses a line break in a path, which would add a unit directive", () => {
    expect(() => systemdUnit({ ...input, binary: "/home/alice/x\nExecStartPre=/bin/evil" })).toThrow(
      "Invalid yukioshi program path: contains a line break",
    )
  })

  test("refuses a relative program path", () => {
    expect(() => systemdUnit({ ...input, binary: "yukioshi" })).toThrow("expected an absolute path")
  })

  test("refuses a carried setting that would replace PATH", () => {
    expect(() => systemdUnit({ ...input, env: { PATH: "/tmp" } })).toThrow("Cannot override PATH")
  })
})

describe("macOS LaunchAgent", () => {
  test("has the fixed label and starts the service at load", () => {
    const plist = launchdServicePlist(input)
    expect(plist).toContain("<key>Label</key>\n  <string>com.yukioshi.agents</string>")
    expect(plist).toContain("<key>RunAtLoad</key>\n  <true/>")
  })

  test("passes the stable program and the service arguments as separate strings", () => {
    expect(launchdServicePlist(input)).toContain(
      [
        "    <string>/home/alice/.local/bin/yukioshi</string>",
        "    <string>agents</string>",
        "    <string>service</string>",
        "    <string>run</string>",
      ].join("\n"),
    )
  })

  test("restarts only after a failure, at most every 30 seconds, and leaves the stop to the backend", () => {
    const plist = launchdServicePlist(input)
    expect(plist).toContain("<key>SuccessfulExit</key>\n    <false/>")
    expect(plist).toContain("<key>ThrottleInterval</key>\n  <integer>30</integer>")
    expect(plist).toContain("<key>AbandonProcessGroup</key>\n  <true/>")
  })

  test("escapes XML characters in the paths", () => {
    const plist = launchdServicePlist({ ...input, binary: "/Users/alice/Yuki & <Oshi>/yukioshi" })
    expect(plist).toContain("/Users/alice/Yuki &amp; &lt;Oshi&gt;/yukioshi")
  })
})

describe("Windows launcher and task", () => {
  const launcher = "C:\\Users\\alice\\AppData\\Local\\yuki\\agents-service\\run.cmd"

  test("the launcher sets the carried settings, then runs the service command", () => {
    const script = windowsLauncherScript({ binary: "C:\\Program Files\\YukiOshi\\yukioshi.exe", env: { YUKIOSHI_CONFIG: "C:\\cfg" } })
    expect(script).toContain('set "YUKIOSHI_CONFIG=C:\\cfg"')
    expect(script).toContain('"C:\\Program Files\\YukiOshi\\yukioshi.exe" agents service run')
    expect(script).toContain("exit /b %ERRORLEVEL%")
  })

  test("refuses a carried value with a quote, which would break the script", () => {
    expect(() => windowsLauncherScript({ binary: "C:\\yuki\\yukioshi.exe", env: { YUKIOSHI_CONFIG: 'a"b' } })).toThrow(
      "contains a quote, percent sign or line break",
    )
  })

  test("refuses an invalid carried variable name", () => {
    expect(() => windowsLauncherScript({ binary: "C:\\yuki\\yukioshi.exe", env: { "A B": "1" } })).toThrow(
      "Invalid environment variable name",
    )
  })

  test("the task runs the launcher for this user only, with no time limit and one instance", () => {
    const xml = windowsTaskXml(launcher, "CONTOSO\\alice")
    expect(xml).toContain("<UserId>CONTOSO\\alice</UserId>")
    expect(xml.match(/<UserId>/g)).toHaveLength(2)
    expect(xml).toContain("<ExecutionTimeLimit>PT0S</ExecutionTimeLimit>")
    expect(xml).toContain("<MultipleInstancesPolicy>IgnoreNew</MultipleInstancesPolicy>")
    expect(xml).toContain("<RestartOnFailure>")
  })

  test("the task command is the launcher path, escaped for XML", () => {
    expect(windowsTaskXml("C:\\a&b\\run.cmd", "U\\u")).toContain("<Command>C:\\a&amp;b\\run.cmd</Command>")
  })
})
