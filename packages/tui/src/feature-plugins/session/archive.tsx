import { Plugin } from "@yukioshi/plugin/tui"
import type { Context } from "@yukioshi/plugin/tui/context"
import { useToast } from "../../ui/toast"

// Archiving is the session.update route with archived: true; the server has no
// separate archive endpoint. The TUI only archives, because the session list
// hides archived sessions, so there is nothing to unarchive from here.
export async function archiveSession(
  options: { context: Pick<Context, "client" | "ui">; toast: Pick<ReturnType<typeof useToast>, "show" | "error"> },
  sessionID: string,
) {
  const { context, toast } = options
  const confirmed = await context.ui.dialog.confirm({
    title: "Archive session",
    message: "Archive this session? It will leave the session list.",
    label: { confirm: "Archive", cancel: "Cancel" },
  })
  if (!confirmed) return false
  return context.client.session
    .update({ sessionID, archived: true })
    .then(() => {
      toast.show({ message: "Session archived", variant: "success" })
      return true
    })
    .catch((cause: unknown) => {
      toast.error(cause)
      return false
    })
}

export default Plugin.define({
  id: "yukioshi.archive",
  setup(context) {
    context.ui.slot({
      append: "app",
      render() {
        const toast = useToast()
        context.keymap.layer(() => ({
          mode: "global",
          commands: [
            {
              // Palette and slash commands need a stable ID (keymap.tsx groupCommands).
              id: "yukioshi.archive.session",
              title: "Archive session",
              description: "Hide this session from the session list after you confirm",
              group: "Session",
              palette: true,
              slash: { name: "archive" },
              async run() {
                const route = context.ui.router.current()
                if (route.type !== "session") {
                  toast.show({ message: "Open a session first", variant: "warning" })
                  return
                }
                await archiveSession({ context, toast }, route.sessionID)
              },
            },
          ],
        }))
        return null
      },
    })
  },
})
