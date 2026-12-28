import type { Plugin } from "@yukioshi/plugin/tui"
import { createMemo, For, type Accessor } from "solid-js"
import { DEFAULT_THEMES } from "../../theme/v1"

// Every command, key and option named in a tip must exist in this build: test/feature-plugins/home-tips.test.tsx
// checks the slash commands and the CLI commands below against the program.
const themeCount = Object.keys(DEFAULT_THEMES).length

type TipPart = { text: string; highlight: boolean }
type TipShortcut = Accessor<string>
type Shortcuts = Record<
  | "agentCycle"
  | "childFirst"
  | "childNext"
  | "childPrevious"
  | "commandList"
  | "editorOpen"
  | "inputClear"
  | "inputNewline"
  | "inputPaste"
  | "inputUndo"
  | "leader"
  | "messagesCopy"
  | "messagesFirst"
  | "messagesLast"
  | "messagesPageDown"
  | "messagesPageUp"
  | "modelCycleRecent"
  | "modelList"
  | "sessionInterrupt"
  | "sessionList"
  | "sessionNew"
  | "sessionParent"
  | "sessionPinToggle"
  | "sessionQuickSwitch1"
  | "sessionQuickSwitch9"
  | "sessionSidebarToggle"
  | "sessionTimeline"
  | "terminalSuspend"
  | "themeList"
  | "helpShow"
  | "statusView",
  TipShortcut
>
type Tip = string | ((shortcuts: Shortcuts) => string | undefined)

export function parseTip(tip: string): TipPart[] {
  const parts: TipPart[] = []
  let index = 0
  for (const match of tip.matchAll(/\{highlight\}(.*?)\{\/highlight\}/g)) {
    const start = match.index ?? 0
    if (start > index) parts.push({ text: tip.slice(index, start), highlight: false })
    parts.push({ text: match[1]!, highlight: true })
    index = start + match[0].length
  }
  if (index < tip.length) parts.push({ text: tip.slice(index), highlight: false })
  return parts
}

const NO_MODELS_TIP = "Run {highlight}/connect{/highlight} to add an AI provider and start coding"

function shortcutText(value: string) {
  return `{highlight}${value}{/highlight}`
}

function commandText(command: string, shortcut: string) {
  if (!shortcut) return shortcutText(command)
  return `${shortcutText(command)} or ${shortcutText(shortcut)}`
}

function press(shortcut: string, text: string) {
  if (!shortcut) return undefined
  return `Press ${shortcutText(shortcut)} ${text}`
}

export function Tips(props: { context: Plugin.Context; connected?: boolean }) {
  const theme = props.context.theme
  const tipOffset = Math.random()
  const shortcut = (id: string): TipShortcut => () => props.context.keymap.shortcuts(id)[0] ?? ""
  const shortcuts: Shortcuts = {
    agentCycle: shortcut("agent.cycle"),
    childFirst: shortcut("session.child.first"),
    childNext: shortcut("session.child.next"),
    childPrevious: shortcut("session.child.previous"),
    commandList: shortcut("command.palette.show"),
    editorOpen: shortcut("prompt.editor"),
    helpShow: shortcut("help.show"),
    inputClear: shortcut("prompt.clear"),
    inputNewline: shortcut("input.newline"),
    inputPaste: shortcut("prompt.paste"),
    inputUndo: shortcut("input.undo"),
    leader: shortcut("leader"),
    messagesCopy: shortcut("messages.copy"),
    messagesFirst: shortcut("session.first"),
    messagesLast: shortcut("session.last"),
    messagesPageDown: shortcut("session.page.down"),
    messagesPageUp: shortcut("session.page.up"),
    modelCycleRecent: shortcut("model.cycle_recent"),
    modelList: shortcut("model.list"),
    sessionInterrupt: shortcut("session.interrupt"),
    sessionList: shortcut("session.list"),
    sessionNew: shortcut("session.new"),
    sessionParent: shortcut("session.parent"),
    sessionPinToggle: shortcut("session.pin.toggle"),
    sessionQuickSwitch1: shortcut("session.quick_switch.1"),
    sessionQuickSwitch9: shortcut("session.quick_switch.9"),
    sessionSidebarToggle: shortcut("session.sidebar.toggle"),
    sessionTimeline: shortcut("session.timeline"),
    statusView: shortcut("yukioshi.status"),
    terminalSuspend: shortcut("terminal.suspend"),
    themeList: shortcut("theme.switch"),
  }
  const tip = createMemo(() => {
    if (props.connected === false) return NO_MODELS_TIP
    const tips = [...TIPS, process.platform !== "win32" ? TERMINAL_SUSPEND_TIP : INPUT_UNDO_TIP].flatMap((item) => {
      const value = typeof item === "string" ? item : item(shortcuts)
      return value ? [value] : []
    })
    return tips[Math.floor(tipOffset * tips.length)] ?? NO_MODELS_TIP
  })
  const parts = createMemo(() => parseTip(tip()))

  return (
    <box flexDirection="row" maxWidth="100%">
      <text flexShrink={0} style={{ fg: theme.text.feedback.warning.base }}>
        ● Tip{" "}
      </text>
      <text flexShrink={1} wrapMode="word">
        <For each={parts()}>
          {(part) => <span style={{ fg: part.highlight ? theme.text.base : theme.text.muted }}>{part.text}</span>}
        </For>
      </text>
    </box>
  )
}

const TIPS: Tip[] = [
  "Type {highlight}@{/highlight} followed by a filename to fuzzy search and attach files",
  "Start a message with {highlight}!{/highlight} to run shell commands (e.g., {highlight}!ls -la{/highlight})",
  (shortcuts) => press(shortcuts.agentCycle(), "to cycle between the agents"),
  "Use {highlight}/undo{/highlight} to revert the last message and file changes",
  "Use {highlight}/redo{/highlight} to restore previously undone messages and file changes",
  "Drag and drop images or PDFs into the terminal as context",
  (shortcuts) => press(shortcuts.inputPaste(), "to paste images from your clipboard into the prompt"),
  (shortcuts) => `Use ${commandText("/editor", shortcuts.editorOpen())} to compose messages in your external editor`,
  (shortcuts) => `Use ${commandText("/models", shortcuts.modelList())} to switch between available AI models`,
  (shortcuts) => `Use ${commandText("/themes", shortcuts.themeList())} to switch between ${themeCount} built-in themes`,
  (shortcuts) => `Use ${commandText("/new", shortcuts.sessionNew())} to start a fresh conversation session`,
  (shortcuts) => `Use ${commandText("/sessions", shortcuts.sessionList())} to list, pin, and continue sessions`,
  (shortcuts) => press(shortcuts.sessionPinToggle(), "in the session list to pin one at the top"),
  (shortcuts) =>
    shortcuts.sessionQuickSwitch1() && shortcuts.sessionQuickSwitch9()
      ? `Use ${shortcutText(shortcuts.sessionQuickSwitch1())} through ${shortcutText(shortcuts.sessionQuickSwitch9())} to switch pinned sessions`
      : undefined,
  "Use {highlight}/rename{/highlight} to rename the current session",
  "Run {highlight}/connect{/highlight} to sign in to a model provider",
  (shortcuts) => `The leader key is ${shortcutText(shortcuts.leader())}; combine with other keys for quick actions`,
  (shortcuts) => press(shortcuts.modelCycleRecent(), "to quickly switch between recently used models"),
  (shortcuts) => press(shortcuts.sessionSidebarToggle(), "in a session to show or hide the sidebar panel"),
  (shortcuts) =>
    shortcuts.messagesPageUp() && shortcuts.messagesPageDown()
      ? `Use ${shortcutText(shortcuts.messagesPageUp())}/${shortcutText(shortcuts.messagesPageDown())} to navigate through conversation history`
      : undefined,
  (shortcuts) => press(shortcuts.messagesFirst(), "to jump to the beginning of the conversation"),
  (shortcuts) => press(shortcuts.messagesLast(), "to jump to the most recent message"),
  (shortcuts) => press(shortcuts.inputNewline(), "to add newlines in your prompt"),
  (shortcuts) => press(shortcuts.inputClear(), "when typing to clear the input field"),
  (shortcuts) => press(shortcuts.sessionInterrupt(), "to stop the AI mid-response"),
  "Switch to {highlight}Plan{/highlight} agent for suggestions without making changes",
  "Use {highlight}@agent-name{/highlight} in prompts to invoke specialized subagents",
  (shortcuts) => {
    const items = [shortcuts.sessionParent(), shortcuts.childFirst(), shortcuts.childPrevious(), shortcuts.childNext()]
      .filter(Boolean)
    if (!items.length) return undefined
    return `Use ${items.map(shortcutText).join(" / ")} for parent/child sessions`
  },
  "Run {highlight}/status{/highlight} to see system status info",
  "Run {highlight}/mcps{/highlight} to see the status of your MCP servers",
  "Run {highlight}/skills{/highlight} to see the skills the agent can load",
  "Run {highlight}/usage{/highlight} to see token use and cost",
  (shortcuts) => `Use ${commandText("/timeline", shortcuts.sessionTimeline())} to jump to specific messages`,
  (shortcuts) => press(shortcuts.messagesCopy(), "to copy the assistant's last message to clipboard"),
  (shortcuts) =>
    shortcuts.commandList()
      ? `Use ${shortcutText(shortcuts.commandList())} to see all available actions and commands`
      : undefined,
  (shortcuts) => `Use ${commandText("/help", shortcuts.helpShow())} to show the help dialog`,
  "Run {highlight}yukioshi run{/highlight} for non-interactive scripting",
  "Use {highlight}yukioshi --continue{/highlight} to resume the last session",
  "Use {highlight}--print-logs{/highlight} flag to see detailed logs in stderr",
  "Run {highlight}yukioshi serve{/highlight} for headless API access",
  "Run {highlight}yukioshi upgrade{/highlight} to update to the latest version",
  "Run {highlight}yukioshi auth list{/highlight} to see all configured providers",
  'Use {highlight}"theme": "system"{/highlight} to match your terminal\'s colors',
]

const INPUT_UNDO_TIP: Tip = (shortcuts) => press(shortcuts.inputUndo(), "to undo changes in your prompt")
const TERMINAL_SUSPEND_TIP: Tip = (shortcuts) =>
  press(shortcuts.terminalSuspend(), "to suspend the terminal and return to your shell")
