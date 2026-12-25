// User service files that start the agent backend at sign-in: systemd (Linux), a LaunchAgent (macOS) and a
// Task Scheduler task (Windows). They only build the file text; nothing is installed or started here.
//
// The backend runs with --keep-running, so it stays up with no client attached. KillMode=process on systemd and
// AbandonProcessGroup on launchd stop only the backend itself on a stop or restart, so the agent processes it
// started keep running and the new backend can pick them up.

import path from "path"
import { launchdEnvironment, xmlEscape } from "../schedule/launchd"

export const SYSTEMD_UNIT_NAME = "yukioshi-agents.service"
export const LAUNCHD_SERVICE_LABEL = "com.yukioshi.agents"
export const WINDOWS_TASK_NAME = "YukiOshi Agents"

export interface ServiceInput {
  readonly binary: string
  readonly dataDir: string
  readonly home: string
  readonly pathEnv: string
  readonly env?: Record<string, string>
}

const CONTROL_CHARACTER = /[\u0000-\u001f\u007f]/

function assertFilePath(value: string, name: string): void {
  if (CONTROL_CHARACTER.test(value)) {
    throw new Error(`Invalid ${name}: contains a line break or control character`)
  }
  if (!path.isAbsolute(value) && !path.win32.isAbsolute(value)) {
    throw new Error(`Invalid ${name}: expected an absolute path, got ${JSON.stringify(value)}`)
  }
}

function assertSingleLine(value: string, name: string): void {
  if (CONTROL_CHARACTER.test(value)) {
    throw new Error(`Invalid ${name}: contains a line break or control character`)
  }
}

function assertInput(input: ServiceInput): void {
  assertFilePath(input.binary, "backend program path")
  assertFilePath(input.dataDir, "data folder")
}

function backendArguments(dataDir: string): string[] {
  return ["--data-dir", dataDir, "--keep-running"]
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
 * The systemd user unit, to be written to ~/.config/systemd/user. Restart keeps the backend up after a crash;
 * KillMode=process leaves the agent processes alive when systemd stops the backend.
 */
export function systemdUnit(input: ServiceInput): string {
  assertInput(input)
  const environment = launchdEnvironment(input.home, input.pathEnv, input.env ?? {})
  const execStart = [input.binary, ...backendArguments(input.dataDir)].map(systemdWord).join(" ")
  return [
    "[Unit]",
    "Description=YukiOshi Code agent backend",
    "",
    "[Service]",
    "Type=simple",
    `ExecStart=${execStart}`,
    ...Object.entries(environment).map(([name, value]) => systemdEnvironmentLine(name, value)),
    "Restart=on-failure",
    "RestartSec=5",
    "KillMode=process",
    "",
    "[Install]",
    "WantedBy=default.target",
    "",
  ].join("\n")
}

/**
 * The macOS LaunchAgent, to be written to ~/Library/LaunchAgents. KeepAlive restarts the backend only after a
 * failure; AbandonProcessGroup keeps the agent processes when launchd unloads the backend.
 */
export function launchdServicePlist(input: ServiceInput): string {
  assertInput(input)
  const environment = launchdEnvironment(input.home, input.pathEnv, input.env ?? {})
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
    ...backendArguments(input.dataDir).map((argument) => `    <string>${xmlEscape(argument)}</string>`),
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
    "  <key>AbandonProcessGroup</key>",
    "  <true/>",
    "</dict>",
    "</plist>",
    "",
  )
  return lines.join("\n")
}

/** A Windows command-line word: quoted, and refused when it holds a quote, which a path never does. */
function windowsWord(value: string, name: string): string {
  assertSingleLine(value, name)
  if (value.includes('"') || value.includes("%")) {
    throw new Error(`Cannot pass ${name} to Windows Task Scheduler: it contains a quote or percent sign`)
  }
  return `"${value}"`
}

/**
 * The command line of the Task Scheduler task. Task Scheduler starts tasks with a bare environment, so carried
 * settings are set through cmd.exe first, the way the schedule commands carry them.
 */
function windowsCommand(input: Pick<ServiceInput, "binary" | "dataDir" | "env">): { command: string; arguments: string } {
  const dataDirArgument = `--data-dir ${windowsWord(input.dataDir, "data folder")} --keep-running`
  const entries = Object.entries(input.env ?? {})
  if (entries.length === 0) return { command: input.binary, arguments: dataDirArgument }

  const sets = entries.map(([name, value]) => {
    if (!/^[A-Za-z_][A-Za-z0-9_]*$/.test(name)) throw new Error(`Invalid environment variable name for schtasks: "${name}"`)
    if (/[\r\n"%]/.test(value)) throw new Error(`Cannot carry ${name} to Windows Task Scheduler: its value contains a quote, percent sign or line break.`)
    return `set "${name}=${value}"`
  })
  const run = `${windowsWord(input.binary, "backend program path")} ${dataDirArgument}`
  return { command: "cmd.exe", arguments: `/d /s /c "${sets.join(" && ")} && ${run}"` }
}

/**
 * The Task Scheduler definition, for `schtasks /Create /XML`. It runs at sign-in with no time limit (schtasks
 * would otherwise stop it after 72 hours), starts one backend at a time and restarts it after a failure.
 * The file must be written as UTF-16 with a byte order mark: not checked on Windows here.
 */
export function windowsTaskXml(input: Pick<ServiceInput, "binary" | "dataDir" | "env">): string {
  assertFilePath(input.binary, "backend program path")
  assertFilePath(input.dataDir, "data folder")
  const { command, arguments: args } = windowsCommand(input)
  return [
    '<?xml version="1.0" encoding="UTF-16"?>',
    '<Task version="1.2" xmlns="http://schemas.microsoft.com/windows/2004/02/mit/task">',
    "  <RegistrationInfo>",
    "    <Description>Starts the YukiOshi Code agent backend at sign-in.</Description>",
    "  </RegistrationInfo>",
    "  <Triggers>",
    "    <LogonTrigger>",
    "      <Enabled>true</Enabled>",
    "    </LogonTrigger>",
    "  </Triggers>",
    "  <Principals>",
    '    <Principal id="Author">',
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
    `      <Command>${xmlEscape(command)}</Command>`,
    `      <Arguments>${xmlEscape(args)}</Arguments>`,
    "    </Exec>",
    "  </Actions>",
    "</Task>",
    "",
  ].join("\r\n")
}
