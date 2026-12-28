import { onMount } from "solid-js"
import { useData } from "../../context/data"
import { useTheme } from "../../context/theme"
import { DialogSelect, type DialogSelectOption } from "../../ui/dialog-select"
import { DIALOG_LIST_INSET, useDialog } from "../../ui/dialog"
import { Locale } from "../../util/locale"
import { findTranscriptHits } from "./transcript-search"

/**
 * Lists the loaded messages whose text matches the typed words. Choosing one jumps to it the same way the timeline
 * does. The list is built from the messages the client already holds, so no older history is fetched.
 */
export function DialogFind(props: {
  sessionID: string
  query?: string
  onMove: (messageID: string) => void
  beforePublish?: () => void
}) {
  const data = useData()
  const dialog = useDialog()
  const theme = useTheme().surface("dialog")

  onMount(() => {
    dialog.setSize("large")
  })

  const search = (query: string): DialogSelectOption<string>[] =>
    findTranscriptHits(data.session.message.list(props.sessionID), query).map((hit) => ({
      title: hit.snippet,
      value: hit.messageID,
      footer: Locale.time(hit.created),
      onSelect: (dialog) => {
        props.beforePublish?.()
        props.onMove(hit.messageID)
        dialog.clear()
      },
    }))

  return (
    <DialogSelect
      title="Find in session"
      searchInTitle
      titlePlaceholder="Find words"
      preserveSelection
      ref={(ref) => {
        if (props.query) ref.setFilter(props.query)
      }}
      search={search}
      options={[]}
      footer={
        data.session.message.more(props.sessionID) ? (
          <box paddingLeft={DIALOG_LIST_INSET} paddingRight={DIALOG_LIST_INSET}>
            <text fg={theme.text.muted}>Older messages are not loaded, so only the loaded ones are searched.</text>
          </box>
        ) : undefined
      }
      noMatchView={
        <box paddingLeft={DIALOG_LIST_INSET} paddingRight={DIALOG_LIST_INSET}>
          <text fg={theme.text.muted}>No message matches</text>
        </box>
      }
    />
  )
}
