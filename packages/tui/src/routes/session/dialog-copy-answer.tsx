import { DialogSelect, type DialogSelectOption } from "../../ui/dialog-select"
import { useClipboard } from "../../context/clipboard"
import { useToast } from "../../ui/toast"
import type { RecentAnswer } from "./recent-answers"

export function DialogCopyAnswer(props: { answers: readonly RecentAnswer[] }) {
  const clipboard = useClipboard()
  const toast = useToast()

  const options: DialogSelectOption<string>[] = props.answers.map((answer, index) => ({
    title: answer.text.split("\n")[0] ?? "",
    value: answer.messageID,
    footer: index === 0 ? "latest" : `${index + 1} back`,
    onSelect: (dialog) => {
      clipboard
        .write?.(answer.text)
        .then(() => toast.show({ message: "Answer copied to clipboard!", variant: "success" }))
        .catch(() => toast.show({ message: "Failed to copy to clipboard", variant: "error" }))
      dialog.clear()
    },
  }))

  return <DialogSelect title="Copy an answer" options={options} />
}
