import { Plugin } from "@yukioshi/plugin/tui"
import type { Context } from "@yukioshi/plugin/tui/context"
import { TextAttributes, type ScrollBoxRenderable } from "@opentui/core"
import { useKeyboard } from "@opentui/solid"
import { useTerminalDimensions } from "../../util/terminal-dimensions"
import { createMemo, createSignal, Show } from "solid-js"
import { Spinner } from "../../component/spinner"
import { useConfig } from "../../config"
import { useClipboard } from "../../context/clipboard"
import { Keymap } from "../../context/keymap"
import { useTheme, useThemes } from "../../context/theme"
import { usePlugin } from "../../plugin/context"
import { DIALOG_INSET, DialogBleed, DialogFooter, DialogHeader, DialogLayout } from "../../ui/dialog"
import { useSessionLinks } from "../../ui/session-link"
import { useToast } from "../../ui/toast"
import { getScrollAcceleration } from "../../util/scroll"

// session.generate exposes the session's tools but runs no tool loop, so a
// tool call would surface as an empty answer.
const instructions = [
  "The user is asking a quick side question about the conversation so far.",
  "Answer directly and concisely in markdown from what you already know.",
  "Do not call any tools and do not take any actions.",
].join(" ")

// Fixed question for /recap. It is only sent when the user types the command.
const recapQuestion =
  "Recap this conversation so far in at most five short bullet points: the goal, the decisions made, the results or files that matter, and what is still open."

// /recap on a session with no messages has nothing to summarise: the notice is shown and no model call is made.
export async function recapSession(
  options: {
    context: Pick<Context, "client" | "ui" | "data">
    toast: Pick<ReturnType<typeof useToast>, "show" | "error">
    markdown: ReturnType<typeof usePlugin>["markdown"]
    setPending: (update: (count: number) => number) => void
  },
  sessionID: string,
) {
  if (options.context.data.session.message.list(sessionID).length === 0) {
    options.toast.show({ message: "Nothing to recap yet", variant: "warning" })
    return
  }
  await askSideQuestion(options, sessionID, "/recap", recapQuestion)
}

// /btw and /recap share this path: one generate call, answer shown in a dialog.
// The answer is never added to the session's messages.
export async function askSideQuestion(
  options: {
    context: Pick<Context, "client" | "ui">
    toast: Pick<ReturnType<typeof useToast>, "show" | "error">
    markdown: ReturnType<typeof usePlugin>["markdown"]
    setPending: (update: (count: number) => number) => void
  },
  sessionID: string,
  question: string,
  prompt: string,
) {
  const { context, toast, markdown, setPending } = options
  setPending((count) => count + 1)
  await context.client.session
    .generate({ sessionID, prompt: [instructions, prompt].join("\n\n") })
    .then((result) => {
      context.ui.dialog.show(() => <Answer question={question} answer={result.text.trim()} markdown={markdown} />)
      context.ui.dialog.set({ size: "large", centered: true })
    })
    .catch((cause: unknown) => toast.error(cause))
    .finally(() => setPending((count) => count - 1))
}

export default Plugin.define({
  id: "opencode.btw",
  setup(context) {
    const [pending, setPending] = createSignal(0)

    context.ui.slot({
      append: "prompt.footer.status",
      render: () => {
        const theme = useTheme()
        return (
          <Show when={pending() > 0}>
            <box flexShrink={0}>
              <Spinner color={theme.hue.interactive[200]}>/btw</Spinner>
            </box>
          </Show>
        )
      },
    })

    context.ui.slot({
      append: "app",
      render() {
        const toast = useToast()
        // Dialogs render beside PluginProvider, so Answer cannot call usePlugin().
        const plugins = usePlugin()
        const ask = (sessionID: string, question: string, prompt: string) =>
          askSideQuestion({ context, toast, markdown: plugins.markdown, setPending }, sessionID, question, prompt)
        const recap = (sessionID: string) =>
          recapSession({ context, toast, markdown: plugins.markdown, setPending }, sessionID)
        context.keymap.layer(() => ({
          mode: "global",
          commands: [
            {
              id: "session.aside",
              title: "Ask a side question",
              description: "One-shot answer from the session's context without adding to the conversation",
              group: "Session",
              palette: true,
              slash: { name: "btw", arguments: true },
              async run(input) {
                const route = context.ui.router.current()
                if (route.type !== "session") {
                  toast.show({ message: "Open a session first", variant: "warning" })
                  return
                }
                const question =
                  input?.trim() || (await context.ui.dialog.prompt({ title: "/btw", placeholder: "Ask anything" }))
                if (!question) return
                await ask(route.sessionID, question, question)
              },
            },
            {
              // Palette and slash commands need a stable ID (keymap.tsx groupCommands).
              id: "session.recap",
              title: "Recap the conversation",
              description: "Short recap of the session so far, without adding to the conversation",
              group: "Session",
              palette: true,
              slash: { name: "recap" },
              async run() {
                const route = context.ui.router.current()
                if (route.type !== "session") {
                  toast.show({ message: "Open a session first", variant: "warning" })
                  return
                }
                await recap(route.sessionID)
              },
            },
          ],
        }))
        return null
      },
    })
  },
})

export function Answer(props: {
  question: string
  answer: string
  markdown: ReturnType<typeof usePlugin>["markdown"]
}) {
  const toast = useToast()
  const clipboard = useClipboard()
  const theme = useTheme().surface("dialog")
  const overlay = useTheme()
  const syntax = useThemes().currentSyntax
  const config = useConfig().data
  const dimensions = useTerminalDimensions()
  const maxHeight = createMemo(() => Math.max(8, Math.floor(dimensions().height * 0.6)))
  const [copied, setCopied] = createSignal(false)
  let scroll: ScrollBoxRenderable | undefined

  const copy = () => {
    void clipboard
      .write(props.answer)
      .then(() => setCopied(true))
      .catch(toast.error)
  }

  Keymap.createLayer(() => ({
    mode: "modal",
    commands: [{ bind: "c", title: "Copy answer", group: "Dialog", run: copy }],
  }))

  useKeyboard((event) => {
    if (!scroll) return
    if (event.name === "up" || event.name === "k") return scroll.scrollBy(-1)
    if (event.name === "down" || event.name === "j") return scroll.scrollBy(1)
    if (event.name === "pageup") return scroll.scrollBy(-maxHeight())
    if (event.name === "pagedown") return scroll.scrollBy(maxHeight())
    if (event.name === "home") return scroll.scrollTo(0)
    if (event.name === "end") return scroll.scrollTo(scroll.scrollHeight)
  })

  return (
    <DialogLayout
      header={
        <DialogHeader
          gap={2}
          titleView={
            <text attributes={TextAttributes.BOLD} fg={theme.text.base} flexShrink={0}>
              /btw
            </text>
          }
        >
          <text fg={theme.text.muted} wrapMode="none" flexGrow={1} truncate>
            {props.question.replace(/\s+/g, " ")}
          </text>
        </DialogHeader>
      }
      footer={{
        actions: {
          primary: [
            copied()
              ? { title: "✓ copied", color: theme.text.feedback.success.base, onTrigger: copy }
              : { title: "copy response", key: "c", onTrigger: copy },
          ],
        },
      }}
      legacyFooter={
        <DialogFooter
          actions={{
            secondary: [
              copied()
                ? { title: "✓ copied", color: theme.text.feedback.success.base, onTrigger: copy }
                : { title: "copy", key: "c", onTrigger: copy },
              { title: "scroll", key: "j/k ↑/↓" },
            ],
          }}
        />
      }
    >
      <DialogBleed>
        <scrollbox
          ref={(element: ScrollBoxRenderable) => (scroll = element)}
          maxHeight={maxHeight()}
          contentOptions={{ minHeight: 0 }}
          backgroundColor={overlay.background.raised.high}
          scrollbarOptions={{ visible: false }}
          scrollAcceleration={getScrollAcceleration(config)}
        >
          <box paddingLeft={DIALOG_INSET} paddingRight={DIALOG_INSET} paddingTop={1} paddingBottom={1}>
            <markdown
              ref={useSessionLinks()}
              syntaxStyle={syntax()}
              renderBlock={props.markdown()}
              content={props.answer}
              conceal
              tableOptions={{ style: "grid", cellPaddingX: 1, borderColor: overlay.border.base }}
              fg={overlay.markdown.text}
              bg={overlay.background.raised.high}
            />
          </box>
        </scrollbox>
      </DialogBleed>
    </DialogLayout>
  )
}
