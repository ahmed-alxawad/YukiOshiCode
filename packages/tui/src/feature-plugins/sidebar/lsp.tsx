import { Plugin } from "@yukioshi/plugin/tui"
import { createMemo, For, Show } from "solid-js"

// The language servers the session's project runs, as the fork's sidebar shows them: connected ones with their
// server id, and unavailable ones with the reason they did not start (a failed download, a missing program).
export function SidebarLsp(props: { context: Plugin.Context; sessionID: string }) {
  const [view, updateView] = props.context.storage.store("view", { initial: { open: true } })
  const theme = props.context.theme
  const session = createMemo(() => props.context.data.session.get(props.sessionID))
  const list = createMemo(() => props.context.data.location.lsp.server.list(session()?.location) ?? [])

  return (
    <Show when={list().length > 0}>
      <box>
        <box
          flexDirection="row"
          gap={1}
          onMouseDown={() => {
            if (list().length <= 2) return
            void updateView((draft) => {
              draft.open = !draft.open
            }).catch((error) => console.error("Failed to persist LSP sidebar state", error))
          }}
        >
          <Show when={list().length > 2}>
            <text fg={theme.text.base}>{view.open ? "▼" : "▶"}</text>
          </Show>
          <text fg={theme.text.base}>
            <b>LSP</b>
          </text>
        </box>
        <Show when={list().length <= 2 || view.open}>
          <For each={list()}>
            {(item) => (
              <box flexDirection="column" minWidth={0}>
                <box flexDirection="row" gap={1} minWidth={0}>
                  <text
                    flexShrink={0}
                    style={{
                      fg:
                        item.status === "connected"
                          ? theme.text.feedback.success.base
                          : theme.text.feedback.error.base,
                    }}
                  >
                    •
                  </text>
                  <text fg={theme.text.base} wrapMode="none" truncate flexGrow={1} flexShrink={1} minWidth={0}>
                    <b>{item.id}</b>
                  </text>
                  <text
                    fg={item.status === "connected" ? theme.text.muted : theme.text.feedback.error.base}
                    wrapMode="none"
                    flexShrink={0}
                  >
                    {item.status === "connected" ? "Connected" : "Unavailable"}
                  </text>
                </box>
                <Show when={item.status === "unavailable" && item.message}>
                  <text fg={theme.text.muted} wrapMode="none" truncate minWidth={0} paddingLeft={2}>
                    {item.message}
                  </text>
                </Show>
              </box>
            )}
          </For>
        </Show>
      </box>
    </Show>
  )
}

export default Plugin.define({
  id: "opencode.sidebar.lsp",
  setup(context) {
    context.ui.slot({
      append: "sidebar.content",
      render: (props) => <SidebarLsp context={context} sessionID={props.sessionID} />,
    })
  },
})
