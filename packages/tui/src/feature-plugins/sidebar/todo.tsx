import { Plugin } from "@yukioshi/plugin/tui"
import { createMemo, For, Show } from "solid-js"
import { TodoItem } from "../../component/todo-item"
import { sessionTodos } from "../../util/todo"
import { useToast } from "../../ui/toast"

// Flips the saved open state of the checklist. Shared by the click on the heading and the /todo command.
export function toggleTodoView(view: { open: boolean }) {
  view.open = !view.open
}

export function SidebarTodo(props: { context: Plugin.Context; sessionID: string }) {
  const [view, updateView] = props.context.storage.store("view", { initial: { open: true } })
  const theme = props.context.theme
  const list = createMemo(() =>
    sessionTodos(
      props.context.data.session.message.list(props.sessionID),
      props.context.data.session.get(props.sessionID)?.revert?.messageID,
    ),
  )
  const remaining = createMemo(
    () => list().filter((item) => item.status === "pending" || item.status === "in_progress").length,
  )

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
            }).catch((error) => console.error("Failed to persist todo sidebar state", error))
          }}
        >
          <Show when={list().length > 2}>
            <text fg={theme.text.base}>{view.open ? "▼" : "▶"}</text>
          </Show>
          <text fg={theme.text.base}>
            <b>Todo</b>
            <Show when={list().length > 2 && !view.open}>
              <span style={{ fg: theme.text.muted }}> ({remaining()} remaining)</span>
            </Show>
          </text>
        </box>
        <Show when={list().length <= 2 || view.open}>
          <For each={list()}>{(item) => <TodoItem theme={theme} todo={item} />}</For>
        </Show>
      </box>
    </Show>
  )
}

export default Plugin.define({
  id: "opencode.sidebar.todo",
  setup(context) {
    context.ui.slot({
      append: "sidebar.content",
      render: (props) => <SidebarTodo context={context} sessionID={props.sessionID} />,
    })
    context.ui.slot({
      append: "app",
      render() {
        const toast = useToast()
        const [, updateView] = context.storage.store("view", { initial: { open: true } })
        context.keymap.layer(() => ({
          mode: "global",
          commands: [
            {
              // Palette and slash commands need a stable ID (keymap.tsx groupCommands).
              id: "opencode.sidebar.todo.toggle",
              title: "Show or hide the task checklist",
              description: "Collapse or expand the task checklist in the sidebar",
              group: "Session",
              palette: true,
              slash: { name: "todo" },
              run() {
                void updateView(toggleTodoView)
                  .then(() => toast.show({ variant: "info", message: "Task checklist shown or hidden. Run /todo again to switch it back." }))
                  .catch((error) => console.error("Failed to persist todo sidebar state", error))
              },
            },
          ],
        }))
        return null
      },
    })
  },
})
