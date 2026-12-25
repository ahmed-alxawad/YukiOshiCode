import { TextAttributes } from "@opentui/core"
import type { AssistantMessage } from "@yukioshi/sdk/v2"
import { For, Show, createMemo } from "solid-js"
import { useTheme } from "../context/theme"
import { useDialog } from "../ui/dialog"
import { useSync } from "../context/sync"
import { useRoute } from "../context/route"
import { Locale } from "../util/locale"
import { contextBreakdown } from "./context-breakdown"

export function DialogContext() {
  const sync = useSync()
  const route = useRoute()
  const { theme } = useTheme()
  const dialog = useDialog()

  const view = createMemo(() => {
    if (route.data.type !== "session") return
    const session = sync.session.get(route.data.sessionID)
    if (!session) return
    const messages = sync.data.message[session.id] ?? []
    const last = messages.findLast((item): item is AssistantMessage => item.role === "assistant" && item.tokens.output > 0)
    const model = last ? sync.data.provider.find((item) => item.id === last.providerID)?.models[last.modelID] : undefined
    const contextMessages = messages.map((info) => ({ info, parts: sync.data.part[info.id] ?? [] }))
    return contextBreakdown(contextMessages, model?.limit.context)
  })

  const row = (label: string, tokens: number, used: number) => (
    <box flexDirection="row" gap={2}>
      <text fg={theme.textMuted} width={20} flexShrink={0}>
        {label}
      </text>
      <text fg={theme.text}>
        {Locale.number(tokens)} tokens ({used ? Math.round((tokens / used) * 100) : 0}%)
      </text>
    </box>
  )

  return (
    <box paddingLeft={2} paddingRight={2} gap={1} paddingBottom={1}>
      <box flexDirection="row" justifyContent="space-between">
        <text fg={theme.text} attributes={TextAttributes.BOLD}>
          Context
        </text>
        <text fg={theme.textMuted} onMouseUp={() => dialog.clear()}>
          esc
        </text>
      </box>

      <Show when={view()} fallback={<text fg={theme.textMuted}>Open a session to see what fills its context.</text>}>
        {(ctx) => (
          <box gap={1}>
            <text fg={theme.text}>
              {Locale.number(ctx().used)} tokens used
              {ctx().limit ? ` of ${Locale.number(ctx().limit!)}` : ""}
            </text>
            <box>
              {row("System and tools", ctx().system, ctx().used)}
              {row("Conversation", ctx().conversation, ctx().used)}
              {row("Files read", ctx().files, ctx().used)}
              {row("Tool output", ctx().tools, ctx().used)}
            </box>
            <box>
              <For each={ctx().advice}>{(line) => <text fg={theme.text} wrapMode="word">{line}</text>}</For>
            </box>
            <text fg={theme.textMuted} wrapMode="word">
              The total is the real count from the last answer. The split is estimated from the text.
            </text>
          </box>
        )}
      </Show>
    </box>
  )
}
