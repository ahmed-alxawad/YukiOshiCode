import { Plugin } from "@yukioshi/plugin/tui"
import { createMemo, For, Show } from "solid-js"

/**
 * While a key sequence is half typed (a leader key, for example), lists the keys that can finish it.
 * Off until the user runs "Show which-key" from the command palette; the choice is kept.
 */
export function WhichKeyPanel(props: { context: Plugin.Context }) {
  const theme = props.context.theme
  const [view, updateView] = props.context.storage.store("which-key", { initial: { enabled: false } })
  const entries = createMemo(() => props.context.keymap.active())
  const pending = createMemo(() => props.context.keymap.pending())

  props.context.keymap.layer(() => ({
    commands: [
      {
        id: "which-key.toggle",
        title: view.enabled ? "Hide which-key" : "Show which-key",
        group: "System",
        palette: true,
        run() {
          void updateView((draft) => {
            draft.enabled = !draft.enabled
          }).catch((error) => console.error("Failed to save the which-key setting", error))
          props.context.ui.dialog.clear()
        },
      },
    ],
    bindings: ["which-key.toggle"],
  }))

  return (
    <Show when={view.enabled && pending().length > 0 && entries().length > 0}>
      <box
        position="absolute"
        bottom={1}
        left={0}
        right={0}
        paddingLeft={2}
        paddingRight={2}
        backgroundColor={theme.background.raised.high}
      >
        <For each={entries()}>
          {(entry) => (
            <text fg={theme.text.base} wrapMode="none">
              <span style={{ fg: theme.text.muted }}>{entry.key} </span>
              {entry.title ?? entry.description ?? entry.group ?? ""}
              {entry.continues ? " ..." : ""}
            </text>
          )}
        </For>
      </box>
    </Show>
  )
}

export default Plugin.define({
  id: "yukioshi.system.which-key",
  setup(context) {
    context.ui.slot({
      append: "app",
      render: () => <WhichKeyPanel context={context} />,
    })
  },
})
