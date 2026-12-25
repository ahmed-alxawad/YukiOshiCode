import { TextAttributes } from "@opentui/core"
import { createSignal, onCleanup } from "solid-js"
import { DialogPrompt } from "../ui/dialog-prompt"
import { useDialog } from "../ui/dialog"
import { useSDK } from "../context/sdk"
import { useTheme } from "../context/theme"
import { useToast } from "../ui/toast"

const FAILED = "Side question failed. Check the model connection and spending limit, then try again."

interface DialogSideQuestionProps {
  session: string
  model: { providerID: string; modelID: string }
}

export function DialogSideQuestion(props: DialogSideQuestionProps) {
  const dialog = useDialog()
  const sdk = useSDK()
  const toast = useToast()
  const [busy, setBusy] = createSignal(false)
  const abort = new AbortController()
  onCleanup(() => abort.abort())

  const ask = async (question: string) => {
    setBusy(true)
    try {
      const result = await sdk.client.session.sideQuestion(
        { sessionID: props.session, question, providerID: props.model.providerID, modelID: props.model.modelID },
        { signal: abort.signal },
      )
      if (abort.signal.aborted) return
      dialog.replace(() => <DialogSideAnswer question={question} answer={result.data?.answer ?? ""} />)
    } catch {
      if (abort.signal.aborted) return
      toast.show({ variant: "error", message: FAILED, duration: 6000 })
      dialog.clear()
    }
  }

  return (
    <DialogPrompt
      title="Side question"
      placeholder="Ask about this conversation. The question and answer are not saved to it."
      busy={busy()}
      busyText="Asking the model..."
      onConfirm={(value) => {
        const question = value.trim()
        if (!question) {
          toast.show({ variant: "warning", message: "Type a question first.", duration: 3000 })
          return
        }
        void ask(question)
      }}
      onCancel={() => {
        abort.abort()
        dialog.clear()
      }}
    />
  )
}

interface DialogSideAnswerProps {
  question: string
  answer: string
}

function DialogSideAnswer(props: DialogSideAnswerProps) {
  const dialog = useDialog()
  const { theme } = useTheme()

  return (
    <box paddingLeft={2} paddingRight={2} gap={1}>
      <box flexDirection="row" justifyContent="space-between">
        <text attributes={TextAttributes.BOLD} fg={theme.text}>
          Side question
        </text>
        <text fg={theme.textMuted} onMouseUp={() => dialog.clear()}>
          esc
        </text>
      </box>
      <text fg={theme.textMuted}>{props.question}</text>
      <scrollbox maxHeight={20}>
        <text fg={theme.text}>{props.answer}</text>
      </scrollbox>
      <text fg={theme.textMuted}>Not added to the session.</text>
    </box>
  )
}
