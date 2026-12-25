// Text of the user service files that start the agent backend at sign-in. Pure: nothing is written or run here.
//
// A service starts `yukioshi agents service run`, not the backend file. The backend file name carries its
// checksum and changes with every update, so the service keeps the stable `yukioshi` program, and that
// program installs the current backend and starts it.
//
// A stop signals only the wrapper (systemd KillMode=process, launchd AbandonProcessGroup). The wrapper passes
// the signal on, and the backend ends its agent sessions itself and keeps the jobs, so they can resume.

import path from "path"
import { launchdEnvironment, xmlEscape } from "../schedule/launchd"

export const SYSTEMD_UNIT_NAME = "yukioshi-agents.service"
export const LAUNCHD_SERVICE_LABEL = "com.yukioshi.agents"
export const WINDOWS_TASK_NAME = "YukiOshi\\agents"
export const SERVICE_ARGUMENTS = ["agents", "service", "run"] as const

export interface UnixServiceInput {
  readonly binary: string
  readonly home: string
  readonly pathEnv: string
  /** Only the settings that carriedEnv() passes on. Keys and tokens never go here. */
  readonly env: Record<string, string>
}

export interface WindowsServiceInput {
  readonly binary: string
  readonly env: Record<string, string>
  /** The signed-in user, as `DOMAIN\name`. Without it the task would run at sign-in of any user. */
  readonly user: string
}

const CONTROL_CHARACTER = /[\u0000-\u001f\u007f]/

function assertAbsolute(value: string, name: string): void {
  if (CONTROL_CHARACTER.test(value)) {
    throw new Error(`Invalid ${name}: contains a line break or control character`)
  }
  if (!path.isAbsolute(value) && !path.win32.isAbsolute(value)) {
    throw new Error(`Invalid ${name}: expected an absolute path, got ${JSON.stringify(value)}`)
  }
}

/**
 * One ExecStart word in double quotes. systemd reads `\` and `"` as quoting, `%` starts a specifier and `$`
 * starts a variable, so the backslash, quote and both signs are escaped.
 */
function systemdWord(value: string): string {
  const escaped = value.replace(/[\\"]/g, "\\$&").replace(/%/g, "%%").replace(/\$/g, "$$$$")
  return `"${escaped}"`
}

/** An Environment= assignment. `%` is a specifier here too, but `$` is not expanded. */
function systemdEnvironmentLine(name: string, value: string): string {
  const assignment = `${name}=${value}`.replace(/[\\"]/g, "\\$&").replace(/%/g, "%%")
  return `Environment="${assignment}"`
}

/**
 * The systemd user unit, written to ~/.config/systemd/user. Restart stops after five failed starts in five
 * minutes, so a backend that cannot start does not loop forever. KillMode=process leaves the stop to the
 * backend, which ends its agents and keeps the jobs.
 */
export function systemdUnit(input: UnixServiceInput): string {
  assertAbsolute(input.binary, "yukioshi program path")
  const environment = launchdEnvironment(input.home, input.pathEnv, input.env)
  const execStart = [input.binary, ...SERVICE_ARGUMENTS].map(systemdWord).join(" ")
  return [
    "[Unit]",
    "Description=YukiOshi Code agent backend",
    "StartLimitIntervalSec=300",
    "StartLimitBurst=5",
    "",
    "[Service]",
    "Type=simple",
    `ExecStart=${execStart}`,
    ...Object.entries(environment).map(([name, value]) => systemdEnvironmentLine(name, value)),
    "Restart=on-failure",
    "RestartSec=10",
    "KillMode=process",
    "",
    "[Install]",
    "WantedBy=default.target",
    "",
  ].join("\n")
}

/**
 * The macOS LaunchAgent, written to ~/Library/LaunchAgents. The service restarts only after a failure, at
 * most every 30 seconds, and AbandonProcessGroup leaves the stop to the backend, as KillMode=process does.
 */
export function launchdServicePlist(input: UnixServiceInput): string {
  assertAbsolute(input.binary, "yukioshi program path")
  const environment = launchdEnvironment(input.home, input.pathEnv, input.env)
  const lines = [
    '<?xml version="1.0" encoding="UTF-8"?>',
    '<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">',
    '<plist version="1.0">',
    "<dict>",
    "  <key>Label</key>",
    `  <string>${xmlEscape(LAUNCHD_SERVICE_LABEL)}</string>`,
    "  <key>ProgramArguments</key>",
    "  <array>",
    `    <string>${xmlEscape(input.binary)}</string>`,
    ...SERVICE_ARGUMENTS.map((argument) => `    <string>${xmlEscape(argument)}</string>`),
    "  </array>",
    "  <key>EnvironmentVariables</key>",
    "  <dict>",
  ]
  for (const [name, value] of Object.entries(environment)) {
    lines.push(`    <key>${xmlEscape(name)}</key>`, `    <string>${xmlEscape(value)}</string>`)
  }
  lines.push(
    "  </dict>",
    "  <key>RunAtLoad</key>",
    "  <true/>",
    "  <key>KeepAlive</key>",
    "  <dict>",
    "    <key>SuccessfulExit</key>",
    "    <false/>",
    "  </dict>",
    "  <key>ThrottleInterval</key>",
    "  <integer>30</integer>",
    "  <key>AbandonProcessGroup</key>",
    "  <true/>",
    "</dict>",
    "</plist>",
    "",
  )
  return lines.join("\n")
}

/**
 * The batch file that Task Scheduler runs. Task Scheduler starts tasks with a bare environment, so the carried
 * settings are set here first. A quote, percent sign or line break would break the script, so it is refused.
 */
export function windowsLauncherScript(input: Pick<WindowsServiceInput, "binary" | "env">): string {
  assertAbsolute(input.binary, "yukioshi program path")
  const sets = Object.entries(input.env).map(([name, value]) => {
    if (!/^[A-Za-z_][A-Za-z0-9_]*$/.test(name)) throw new Error(`Invalid environment variable name for the service: "${name}"`)
    if (/[\r\n"%]/.test(value)) {
      throw new Error(`Cannot carry ${name} to the Windows service: its value contains a quote, percent sign or line break.`)
    }
    return `set "${name}=${value}"`
  })
  if (/[\r\n"%]/.test(input.binary)) {
    throw new Error("Cannot use the yukioshi program path in the Windows service: it contains a quote or percent sign.")
  }
  return [
    "@echo off",
    ...sets,
    `"${input.binary}" ${SERVICE_ARGUMENTS.join(" ")}`,
    "exit /b %ERRORLEVEL%",
    "",
  ].join("\r\n")
}

/**
 * The Task Scheduler definition for `schtasks /Create /XML`. It runs the launcher at sign-in of this user, with
 * no time limit (schtasks would otherwise stop it after 72 hours), one instance, and a restart after a failure.
 * The file must be UTF-16 with a byte order mark, which the installer writes.
 */
export function windowsTaskXml(launcher: string, user: string): string {
  assertAbsolute(launcher, "launcher path")
  const who = xmlEscape(user)
  return [
    '<?xml version="1.0" encoding="UTF-16"?>',
    '<Task version="1.2" xmlns="http://schemas.microsoft.com/windows/2004/02/mit/task">',
    "  <RegistrationInfo>",
    "    <Description>Starts the YukiOshi Code agent backend at sign-in.</Description>",
    "  </RegistrationInfo>",
    "  <Triggers>",
    "    <LogonTrigger>",
    "      <Enabled>true</Enabled>",
    `      <UserId>${who}</UserId>`,
    "    </LogonTrigger>",
    "  </Triggers>",
    "  <Principals>",
    '    <Principal id="Author">',
    `      <UserId>${who}</UserId>`,
    "      <LogonType>InteractiveToken</LogonType>",
    "      <RunLevel>LeastPrivilege</RunLevel>",
    "    </Principal>",
    "  </Principals>",
    "  <Settings>",
    "    <MultipleInstancesPolicy>IgnoreNew</MultipleInstancesPolicy>",
    "    <DisallowStartIfOnBatteries>false</DisallowStartIfOnBatteries>",
    "    <StopIfGoingOnBatteries>false</StopIfGoingOnBatteries>",
    "    <StartWhenAvailable>true</StartWhenAvailable>",
    "    <Enabled>true</Enabled>",
    "    <Hidden>true</Hidden>",
    "    <ExecutionTimeLimit>PT0S</ExecutionTimeLimit>",
    "    <RestartOnFailure>",
    "      <Interval>PT1M</Interval>",
    "      <Count>3</Count>",
    "    </RestartOnFailure>",
    "  </Settings>",
    '  <Actions Context="Author">',
    "    <Exec>",
    `      <Command>${xmlEscape(launcher)}</Command>`,
    "    </Exec>",
    "  </Actions>",
    "</Task>",
    "",
  ].join("\r\n")
}
