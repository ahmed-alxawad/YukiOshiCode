/** @jsxImportSource @opentui/solid */
import { Plugin } from "@yukioshi/plugin/tui"
import { DialogAlert } from "../../ui/dialog-alert"

// Shift+Enter only inserts a new line in terminals that send it as a separate key. Ctrl+J and Alt+Enter work in
// every terminal, so the help always names them. The text only explains; it changes no setting.
export const TERMINAL_SETUP_MESSAGE = [
  "Shift+Enter adds a new line in the prompt when your terminal sends it as a separate key.",
  "Kitty, WezTerm, Ghostty, foot and iTerm2 do this. Many other terminals send Shift+Enter as a plain Enter.",
  "",
  "In any terminal, these also add a new line: Ctrl+J and Alt+Enter.",
  "If you use another key, set input.newline in your keybinds config.",
  "",
  "Your terminal may need its own setting before Shift+Enter works. Look for a setting called",
  "CSI u, the kitty keyboard protocol or modifyOtherKeys in its documentation.",
].join("\n")

export default Plugin.define({
  id: "yukioshi.terminal-setup",
  setup(context) {
    context.ui.slot({
      append: "app",
      render() {
        context.keymap.layer(() => ({
          mode: "global",
          commands: [
            {
              // Palette and slash commands need a stable ID (keymap.tsx groupCommands).
              id: "yukioshi.terminal-setup.show",
              title: "Terminal setup for new lines",
              description: "Explain how Shift+Enter and the fallback keys add a new line",
              group: "Session",
              palette: true,
              slash: { name: "terminal-setup" },
              run() {
                context.ui.dialog.show(() => <DialogAlert title="Terminal setup" message={TERMINAL_SETUP_MESSAGE} />)
              },
            },
          ],
        }))
        return null
      },
    })
  },
})
