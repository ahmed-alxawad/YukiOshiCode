import { Plugin } from "@yukioshi/plugin/tui"
import { createMemo, createResource, createSignal, For, Show } from "solid-js"
import { Locale } from "../../util/locale"

export type ModifiedFile = { file: string; additions: number; deletions: number }

/** The session's first and last prompt. Their turns together cover every change the session made. */
export function sessionPromptRange(messages: ReadonlyArray<{ id: string; type: string }>) {
  const prompts = messages.filter((item) => item.type === "user")
  const first = prompts[0]
  const last = prompts[prompts.length - 1]
  if (!first || !last) return undefined
  return { from: first.id, to: last.id }
}

function changeCountWidth(item: ModifiedFile) {
  return [item.additions ? `+${item.additions}` : "", item.deletions ? `-${item.deletions}` : ""]
    .filter(Boolean)
    .join(" ").length
}

export function SidebarFiles(props: { context: Plugin.Context; sessionID: string }) {
  const theme = props.context.theme
  const [open, setOpen] = createSignal(true)
  const messages = createMemo(() => props.context.data.session.message.list(props.sessionID))
  // A new message, or a finished assistant reply, means the changes may have moved on.
  const stamp = createMemo(() => {
    const list = messages()
    const last = list.at(-1)
    return [list.length, last?.id, last?.type === "assistant" ? last.time.completed : undefined].join(":")
  })
  const [list] = createResource(
    () => {
      const range = sessionPromptRange(messages())
      return range ? { ...range, stamp: stamp() } : undefined
    },
    (input) =>
      props.context.client.session
        .diff({ sessionID: props.sessionID, from: input.from, to: input.to, context: 0 })
        .then((diffs) => diffs.map((item) => ({ file: item.file, additions: item.additions, deletions: item.deletions })))
        .catch((): ModifiedFile[] => []),
  )
  const files = createMemo(() => list() ?? [])

  return (
    <Show when={files().length > 0}>
      <box>
        <box flexDirection="row" gap={1} onMouseDown={() => files().length > 2 && setOpen((value) => !value)}>
          <Show when={files().length > 2}>
            <text fg={theme.text.base}>{open() ? "▼" : "▶"}</text>
          </Show>
          <text fg={theme.text.base}>
            <b>Modified Files</b>
          </text>
        </box>
        <Show when={files().length <= 2 || open()}>
          <For each={files()}>
            {(item) => (
              <box flexDirection="row" gap={1} justifyContent="space-between">
                <text fg={theme.text.muted} wrapMode="none">
                  {Locale.truncateLeft(item.file, Math.max(2, 36 - changeCountWidth(item)))}
                </text>
                <box flexDirection="row" gap={1} flexShrink={0}>
                  <Show when={item.additions}>
                    <text fg={theme.diff.text.added}>+{item.additions}</text>
                  </Show>
                  <Show when={item.deletions}>
                    <text fg={theme.diff.text.removed}>-{item.deletions}</text>
                  </Show>
                </box>
              </box>
            )}
          </For>
        </Show>
      </box>
    </Show>
  )
}

export default Plugin.define({
  id: "yukioshi.sidebar.files",
  setup(context) {
    context.ui.slot({
      append: "sidebar.content",
      render: (props) => <SidebarFiles context={context} sessionID={props.sessionID} />,
    })
  },
})
