import { createMemo, createResource } from "solid-js"
import type { Answer, JobInfo } from "@yukioshi/agents/types"
import type { AgentSession } from "./session"
import { useDialog } from "../ui/dialog"
import { useToast } from "../ui/toast"
import { DialogAlert } from "../ui/dialog-alert"
import { DialogConfirm } from "../ui/dialog-confirm"
import { DialogPrompt } from "../ui/dialog-prompt"
import { DialogSelect } from "../ui/dialog-select"
import { agentName } from "./format"
import { answerChoices, jobActions, jobOptions, sendModeFor, type JobAction } from "./jobs-model"

function errorMessage(error: unknown) {
  return error instanceof Error ? error.message : String(error)
}

export function DialogAgentJobs(props: { session: AgentSession; onOpen(job: JobInfo): void }) {
  const dialog = useDialog()
  const [jobs] = createResource(async () => (await props.session.client()).call("job.list", { all: true }))
  const options = createMemo(() => jobOptions(jobs() ?? [], Date.now()))
  return (
    <DialogSelect
      title="Agent jobs"
      options={options()}
      onSelect={(option) =>
        dialog.replace(() => <DialogAgentJob session={props.session} job={option.value} onOpen={props.onOpen} />)
      }
    />
  )
}

function DialogAgentJob(props: { session: AgentSession; job: JobInfo; onOpen(job: JobInfo): void }) {
  const dialog = useDialog()
  const toast = useToast()

  const run = async (title: string, step: () => Promise<unknown>, after?: () => void) => {
    try {
      await step()
      after?.()
    } catch (error) {
      toast.show({ variant: "error", title, message: errorMessage(error) })
    }
  }

  const choose: Record<JobAction, () => void> = {
    read: () => void readResult(),
    send: () => dialog.replace(() => <DialogSendMessage session={props.session} job={props.job} />),
    answer: () => dialog.replace(() => <DialogAnswer session={props.session} job={props.job} />),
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
      const message = result.text ?? result.error ?? "No answer yet."
      dialog.replace(() => <DialogAlert title={`Job ${props.job.id}`} message={message} />)
    })
  }

  return (
    <DialogSelect
      title={`Job ${props.job.id}`}
      options={jobActions(props.job).map((item) => ({ title: item.title, value: item.action }))}
      onSelect={(option) => choose[option.value as JobAction]()}
    />
  )
}

function DialogSendMessage(props: { session: AgentSession; job: JobInfo }) {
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
            await (
              await props.session.client()
            ).call("job.send", {
              job: props.job.id,
              text,
              mode: sendModeFor(props.job.state),
            })
            dialog.clear()
          } catch (error) {
            toast.show({ variant: "error", title: "Could not send the message", message: errorMessage(error) })
          }
        })()
      }}
    />
  )
}

function DialogAnswer(props: { session: AgentSession; job: JobInfo }) {
  const dialog = useDialog()
  const toast = useToast()
  const [job] = createResource(async () => (await props.session.client()).call("job.get", { job: props.job.id }))

  const pending = () => job()?.requests ?? []

  async function send(requestID: string, answer: Answer) {
    try {
      await (await props.session.client()).call("job.answer", { job: props.job.id, request: requestID, answer })
      dialog.clear()
    } catch (error) {
      toast.show({
        variant: "error",
        title: "Could not answer",
        message: `${errorMessage(error)} The request may already be answered.`,
      })
    }
  }

  return (
    <DialogSelect
      title="Requests waiting for an answer"
      options={pending().map((request) => ({
        title: request.title,
        description: request.detail ?? undefined,
        value: request,
      }))}
      onSelect={(option) => {
        const request = option.value
        dialog.replace(() => (
          <DialogSelect
            title={request.title}
            options={answerChoices(request).map((choice) => ({ title: choice.title, value: choice }))}
            onSelect={(choice) => {
              if (choice.value.answer === "text") {
                dialog.replace(() => (
                  <DialogPrompt
                    title={request.title}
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
        ))
      }}
    />
  )
}
