import { oneLine } from "../support/terminal"
import { ClaudePlugin } from "@yukioshi/core/claude-plugin"

// What a Claude Code plugin will install, as lines for the terminal. Used both for the review before an install
// and for the summary after it, so the two always agree.
export function pluginSummary(plugin: ClaudePlugin.InstalledPlugin): string[] {
  const lines: string[] = []
  if (plugin.commands.length) lines.push(`  Commands: ${plugin.commands.join(", ")}`)
  if (plugin.skippedCommands.length)
    lines.push(`  Commands not installed (they run a shell snippet): ${plugin.skippedCommands.join(", ")}`)
  if (plugin.agents.length) lines.push(`  Agents: ${plugin.agents.join(", ")}`)
  if (plugin.skills.length) lines.push(`  Skills: ${plugin.skills.join(", ")}`)
  for (const [agent, fields] of Object.entries(plugin.droppedFields))
    if (fields.length) lines.push(`  Agent ${agent}: dropped fields (${fields.join(", ")})`)
  if (plugin.skippedHooks.length) {
    lines.push(`  Hooks (not installed: runs programs):`)
    for (const hook of plugin.skippedHooks) lines.push(`    ${hook.event ?? "hook"}: ${hook.command}`)
  }
  if (plugin.skippedMcp.length) {
    lines.push(`  MCP servers (not installed: runs programs):`)
    for (const server of plugin.skippedMcp) lines.push(`    ${server.name ?? "server"}: ${server.command}`)
  }
  return lines.map(oneLine)
}
