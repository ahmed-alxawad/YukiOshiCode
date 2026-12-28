import { listCheckpoints, restoreCheckpoint, type CheckpointInfo } from "@yukioshi/core/checkpoint/git"
import { DialogConfirm } from "../../ui/dialog-confirm"
import { DialogSelect } from "../../ui/dialog-select"
import { useDialog } from "../../ui/dialog"
import { useToast } from "../../ui/toast"

const when = (time: number) => new Date(time * 1000).toISOString().replace("T", " ").slice(0, 16)

function failure(error: unknown) {
  return error instanceof Error ? error.message : String(error)
}

/** The git checkpoints of this session in the current folder; restoring one saves the current files first. */
export function DialogCheckpoints(props: { sessionID: string }) {
  const dialog = useDialog()
  const toast = useToast()

  const restore = (id: string) => {
    try {
      restoreCheckpoint({ directory: process.cwd(), id, yes: true, sessionID: props.sessionID })
      toast.show({ message: `Restored checkpoint ${id.slice(0, 12)}. The files before it were saved first.`, variant: "success" })
    } catch (error) {
      toast.show({ message: failure(error), variant: "error" })
    }
    dialog.clear()
  }

  const confirm = (item: CheckpointInfo) =>
    dialog.replace(() => (
      <DialogConfirm
        title="Restore checkpoint"
        message={`Restore ${item.id.slice(0, 12)}? The current files are saved in a checkpoint first.`}
        onConfirm={() => restore(item.id)}
        onCancel={() => dialog.clear()}
      />
    ))

  let items: CheckpointInfo[] = []
  try {
    items = listCheckpoints(process.cwd(), props.sessionID)
  } catch (error) {
    toast.show({ message: failure(error), variant: "error" })
  }

  return (
    <DialogSelect
      title="Git checkpoints"
      placeholder="Select a checkpoint to restore"
      options={items.map((item) => ({
        title: when(item.time),
        value: item.id,
        description: `${item.files.length} files · ${item.message.split(/\r?\n/, 1)[0]}`,
        onSelect: () => confirm(item),
      }))}
    />
  )
}
