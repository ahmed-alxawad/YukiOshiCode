import { plainNotice } from "./format"
import { FINISHED_PAGE, listJobs } from "@yukioshi/core/background-agents/list"
import { createMemo, createResource, For, createSignal } from "solid-js"
import { TextAttributes, type ScrollBoxRenderable } from "@opentui/core"
import { useKeyboard } from "@opentui/solid"
import type { Answer, JobInfo, Request } from "@yukioshi/agents/types"
import type { AgentSession } from "./session"
import type { JobSetup } from "./dispatch"
import { DIALOG_LIST_INSET, DialogHeader, DialogLayout, dialogWidth, useDialog } from "../ui/dialog"
import { useConfig } from "../config"
import { Keymap } from "../context/keymap"
import { useTheme } from "../context/theme"
import { useTerminalDimensions } from "../util/terminal-dimensions"
import { getScrollAcceleration } from "../util/scroll"
import { useToast } from "../ui/toast"
import { DialogAlert } from "../ui/dialog-alert"
import { DialogConfirm } from "../ui/dialog-confirm"
import { DialogPrompt } from "../ui/dialog-prompt"
import { DialogSelect, dialogSelectContentWidth } from "../ui/dialog-select"
import { agentName } from "./format"
import * as Actions from "@yukioshi/core/background-agents/actions"
import { plain, reportedFiles, requestFiles } from "@yukioshi/core/background-agents/format"
import { answerChoices, jobActions, jobOptions, sendModeFor, type JobAction } from "./jobs-model"

function errorMessage(error: unknown) {
  return error instanceof Error ? error.message : String(error)
}

export function DialogAgentJobs(props: {
  session: AgentSession
  setup(): Promise<JobSetup>
  onOpen(job: JobInfo): void
}) {
  const dialog = useDialog()
  const theme = useTheme()
  // The newest finished jobs first; scrolling to the last row reads more.
  const [finished, setFinished] = createSignal(FINISHED_PAGE)
  const toast = useToast()
  // A page that fails keeps the list shown before, with a short note; the list is not emptied.
  let shown: { jobs: JobInfo[]; more: boolean } | undefined
  const [list] = createResource(finished, async (count) => {
    try {
      shown = await listJobs(await props.session.client(), { finished: count })
    } catch (error) {
      toast.show(plainNotice({ variant: "error", title: "Agent jobs", message: `Could not read every job: ${errorMessage(error)}` }))
    }
    return shown
  })
  // A job older than the list, found by typing its id in the filter.
  const [byId, setById] = createSignal<JobInfo>()
  const find = async (query: string) => {
    const id = query.trim()
    if (id === "" || list.latest?.jobs.some((job) => job.id.includes(id))) return
    const job = await (await props.session.client()).call("job.get", { job: id }).catch(() => undefined)
    if (job?.id === id) setById(job)
  }
  const more = () => setFinished((count) => count + FINISHED_PAGE)
  const [pause] = createResource(() => props.session.pause())
  const options = createMemo(() => {
    const found = byId()
    const jobs = list.latest?.jobs ?? []
    const rows = jobOptions(
      found && !jobs.some((job) => job.id === found.id) ? [...jobs, found] : jobs,
      Date.now(),
      dialogSelectContentWidth(dialogWidth(dialog.size)),
    )
    // The count of older jobs is not read (it would read the whole store): the row is shown when the page was full.
    return list.latest?.more ? [...rows, { title: "Show older finished jobs", value: undefined }] : rows
  })
  return (
    <DialogSelect
      title={pause()?.paused === true ? "Agent jobs (paused)" : "Agent jobs"}
      options={options()}
      onFilter={(query) => void find(query)}
      onMove={(option) => {
        if (option.value === undefined) more()
      }}
      emptyView={
        <box paddingLeft={DIALOG_LIST_INSET} paddingRight={DIALOG_LIST_INSET}>
          <text fg={theme.text.muted}>No jobs yet. Start one from the prompt, for example: %claude fix the failing test</text>
        </box>
      }
      onSelect={(option) => {
        const job = option.value
        if (job === undefined) return more()
        dialog.replace(() => (
          <DialogAgentJob session={props.session} setup={props.setup} job={job} onOpen={props.onOpen} />
        ))
      }}
    />
  )
}

function DialogAgentJob(props: {
  session: AgentSession
  setup(): Promise<JobSetup>
  job: JobInfo
  onOpen(job: JobInfo): void
}) {
  const dialog = useDialog()
  const toast = useToast()
  const theme = useTheme()

  const run = async (title: string, step: () => Promise<unknown>, after?: () => void) => {
    try {
      await step()
      after?.()
    } catch (error) {
      toast.show(plainNotice({ variant: "error", title, message: errorMessage(error) }))
    }
  }

  const choose: Record<JobAction, () => void> = {
    read: () => void readResult(),
    send: () => dialog.replace(() => <DialogSendMessage session={props.session} setup={props.setup} job={props.job} />),
    answer: () => dialog.replace(() => <DialogAnswer session={props.session} job={props.job} />),
    rename: () => dialog.replace(() => <DialogRenameJob session={props.session} job={props.job} />),
    stop: () =>
      dialog.replace(() => (
        <DialogConfirm
          title="Stop this job?"
          message={`${agentName(props.job.agent)} job ${props.job.id} will end. Its work so far stays.`}
          onConfirm={() =>
            void run(
              "Could not stop the job",
              async () => (await props.session.client()).call("job.stop", { job: props.job.id }),
              () => dialog.clear(),
            )
          }
        />
      )),
    open: () => {
      dialog.clear()
      props.onOpen(props.job)
    },
  }

  async function readResult() {
    await run("Could not read the job", async () => {
      const result = await (await props.session.client()).call("job.result", { job: props.job.id })
      // The agent wrote this text: control characters are shown as \xNN, not sent to the terminal.
      const message = [plain(result.text ?? result.error ?? "No answer yet."), ...reportedFiles(result)].join("\n")
      dialog.replace(() => <DialogAlert title={`Job ${props.job.id}`} message={message} />)
    })
  }

  return (
    <DialogSelect
      title={`Job ${props.job.id}`}
      // The full title is wrapped under the id, never cut: a long title is still read in full.
      titleView={
        <box flexDirection="column" flexGrow={1} minWidth={0}>
          <text attributes={TextAttributes.BOLD} fg={theme.text.base}>
            {`Job ${props.job.id}`}
          </text>
          {props.job.title ? (
            <text fg={theme.text.muted} wrapMode="char">
              {shown(props.job.title)}
            </text>
          ) : undefined}
        </box>
      }
      options={jobActions(props.job).map((item) => ({ title: item.title, value: item.action }))}
      onSelect={(option) => choose[option.value as JobAction]()}
    />
  )
}

/** The new title of a job. It starts empty: the current title is agent text and is not written back escaped. */
function DialogRenameJob(props: { session: AgentSession; job: JobInfo }) {
  const dialog = useDialog()
  const toast = useToast()
  return (
    <DialogPrompt
      title={`Rename job ${props.job.id}`}
      placeholder="Type a title"
      onCancel={() => dialog.clear()}
      onConfirm={(title) => {
        if (title.trim() === "") return
        void (async () => {
          try {
            await Actions.rename(await props.session.client(), props.job.id, title)
            dialog.clear()
          } catch (error) {
            toast.show(plainNotice({ variant: "error", title: "Could not rename the job", message: errorMessage(error) }))
          }
        })()
      }}
    />
  )
}

function DialogSendMessage(props: { session: AgentSession; setup(): Promise<JobSetup>; job: JobInfo }) {
  const dialog = useDialog()
  const toast = useToast()
  return (
    <DialogPrompt
      title={`Message to job ${props.job.id}`}
      placeholder="Type a message"
      onCancel={() => dialog.clear()}
      onConfirm={(text) => {
        if (text.trim() === "") return
        void (async () => {
          try {
            const { policy } = await props.setup()
            await (
              await props.session.client()
            ).call("job.send", {
              job: props.job.id,
              text,
              mode: sendModeFor(props.job.state),
              policy,
            })
            dialog.clear()
          } catch (error) {
            toast.show(plainNotice({ variant: "error", title: "Could not send the message", message: errorMessage(error) }))
          }
        })()
      }}
    />
  )
}

/** Agent text as shown on screen: control characters escaped, a tab shown as \t. */
function shown(text: string) {
  return plain(text).replace(/\t/g, "\\t")
}

/**
 * Every part of a request, one screen row per line of its text: a multi-line command keeps its lines and no
 * file is left out. Rows are wrapped by the dialog, never cut.
 */
export function requestRows(request: Request): string[] {
  const rows = [`Action: ${request.action ?? "unknown"}`]
  if (request.detail) rows.push("", ...shown(request.detail).split("\n"))
  const files = requestFiles(request)
  // The one target of a command request is the command itself, so it is not named a file.
  const label = request.action === "command" && !request.targets ? "Command:" : `Files (${files.length}):`
  if (files.length > 0) rows.push("", label, ...files.map((file) => `  ${shown(file)}`))
  return rows.map((row) => (row === "" ? " " : row))
}

/**
 * The full request before its choices. A long command or file list scrolls inside the dialog; nothing is shortened
 * with an ellipsis, so a permission is never answered without its whole command in view.
 */
export function DialogRequestDetail(props: { request: Request; onBack(): void; onContinue(): void }) {
  const theme = useTheme().surface("dialog")
  const config = useConfig().data
  const dimensions = useTerminalDimensions()
  let scroll: ScrollBoxRenderable | undefined

  Keymap.createLayer(() => ({
    mode: "modal",
    commands: [{ bind: "return", title: "Choose an answer", group: "Dialog", run: props.onContinue }],
  }))

  useKeyboard((event) => {
    if (event.name === "up") return scroll?.scrollBy(-1)
    if (event.name === "down") return scroll?.scrollBy(1)
    if (event.name === "pageup") return scroll?.scrollBy(-10)
    if (event.name === "pagedown") return scroll?.scrollBy(10)
  })

  return (
    <DialogLayout
      header={
        <DialogHeader
          onClose={props.onBack}
          titleView={
            <text attributes={TextAttributes.BOLD} fg={theme.text.base} flexGrow={1} minWidth={0} wrapMode="char">
              {shown(props.request.title)}
            </text>
          }
        />
      }
      footer={{ actions: { primary: [{ title: "choose", key: "enter", onTrigger: props.onContinue }] } }}
    >
      <scrollbox
        ref={(element: ScrollBoxRenderable) => (scroll = element)}
        maxHeight={Math.max(4, dimensions().height - 10)}
        contentOptions={{ minHeight: 0 }}
        scrollbarOptions={{ visible: false }}
        scrollAcceleration={getScrollAcceleration(config)}
      >
        <For each={requestRows(props.request)}>
          {(row) => (
            <text fg={theme.text.base} wrapMode="char">
              {row}
            </text>
          )}
        </For>
      </scrollbox>
    </DialogLayout>
  )
}

export function DialogAnswer(props: { session: AgentSession; job: JobInfo }) {
  const dialog = useDialog()
  const toast = useToast()
  const theme = useTheme()
  const [job] = createResource(async () => (await props.session.client()).call("job.get", { job: props.job.id }))

  const pending = () => job()?.requests ?? []

  async function send(requestID: string, answer: Answer) {
    try {
      await (await props.session.client()).call("job.answer", { job: props.job.id, request: requestID, answer })
      dialog.clear()
    } catch (error) {
      toast.show(plainNotice({
        variant: "error",
        title: "Could not answer",
        message: `${errorMessage(error)} The request may already be answered: reopen the job to see its current requests.`,
      }))
    }
  }

  return (
    <DialogSelect
      title="Requests waiting for an answer"
      emptyView={
        <box paddingLeft={DIALOG_LIST_INSET} paddingRight={DIALOG_LIST_INSET}>
          <text fg={theme.text.muted}>No request is waiting for an answer.</text>
        </box>
      }
      options={pending().map((request) => ({
        title: shown(request.title),
        // One row per request: a line break in a command shows as \n, so the row does not grow over the list.
        description:
          [request.detail, ...requestFiles(request)]
            .flatMap((text) => (text ? [shown(text).replace(/\n/g, "\\n")] : []))
            .join(", ") || undefined,
        value: request,
      }))}
      onSelect={(option) => {
        const request = option.value
        const choices = () => (
          <DialogSelect
            title={shown(request.title)}
            options={answerChoices(request).map((choice) => ({ title: choice.title, value: choice }))}
            onSelect={(choice) => {
              if (choice.value.answer === "text") {
                dialog.replace(() => (
                  <DialogPrompt
                    title={shown(request.title)}
                    placeholder="Type a reply"
                    onCancel={() => dialog.clear()}
                    onConfirm={(text) =>
                      void send(request.id, { decision: "reply", scope: "once", option: null, text })
                    }
                  />
                ))
                return
              }
              void send(request.id, choice.value.answer)
            }}
          />
        )
        // The whole request comes before the choices: a choice is never made without seeing its command and files.
        dialog.replace(() => (
          <DialogRequestDetail
            request={request}
            onBack={() => dialog.clear()}
            onContinue={() => dialog.replace(choices)}
          />
        ))
      }}
    />
  )
}
