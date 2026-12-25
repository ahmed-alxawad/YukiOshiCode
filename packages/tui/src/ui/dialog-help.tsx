import { createMemo } from "solid-js"
import { useTuiConfig } from "../config"
import { TuiKeybind } from "../config/keybind"
import { formatKeySequence, useOpencodeKeymap } from "../keymap"
import { useDialog } from "./dialog"
import { DialogSelect, type DialogSelectOption } from "./dialog-select"

// Keys typed into the prompt itself. They are not in the keybind config, so they are listed here.
const PROMPT_KEYS: DialogSelectOption<string>[] = [
  { title: "Run a shell command in this folder (empty prompt)", value: "!", footer: "!" },
  { title: "Show this keyboard help (empty prompt)", value: "?", footer: "?" },
  { title: "Run a command", value: "/", footer: "/" },
]

export function DialogHelp() {
  const dialog = useDialog()
  const config = useTuiConfig()
  const keymap = useOpencodeKeymap()

  // Built from the configured keys, not from the bindings active right now, so a key shows
  // even when its screen is not open. "none" means unbound and is left out.
  const options = createMemo<DialogSelectOption<string>[]>(() => {
    const actions = Object.entries(TuiKeybind.CommandMap).flatMap(([name, command]) => {
      const bindings = config.keybinds.get(command)
      if (bindings.length === 0) return []
      const footer = bindings
        .map((binding) => formatKeySequence(keymap.parseKeySequence(binding.key), config))
        .join(", ")
      return [
        {
          title: TuiKeybind.Descriptions[name as keyof typeof TuiKeybind.Descriptions],
          value: command,
          footer,
        },
      ]
    })
    return [...PROMPT_KEYS, ...actions]
  })

  return (
    <DialogSelect
      title="Keyboard help"
      placeholder="Search keys and actions"
      options={options()}
      onSelect={() => dialog.clear()}
    />
  )
}
