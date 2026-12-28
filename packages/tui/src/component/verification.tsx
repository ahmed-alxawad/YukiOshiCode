import type { RGBA } from "@opentui/core"
import type { Verification } from "@yukioshi/schema/verification"
import { useTheme } from "../context/theme"

/** The check that runs after a finished turn under `--verify`: running, or its summary. */
export type TurnVerification = { status: "running" } | { status: "done"; summary: Verification.Summary }

type BadgeColors = {
  muted: RGBA
  success: RGBA
  error: RGBA
  warning: RGBA
}

/** Green when verified, red when failed, amber when partly verified, grey otherwise. */
export function getVerificationColor(status: Verification.Status, colors: BadgeColors): RGBA {
  switch (status) {
    case "VERIFIED":
      return colors.success
    case "FAILED":
      return colors.error
    case "PARTIALLY_VERIFIED":
      return colors.warning
    case "SKIPPED_BY_USER":
    case "UNAVAILABLE":
    default:
      return colors.muted
  }
}

/** One line under the transcript: the running checks, or the status and explanation of the last turn's checks. */
export function VerificationBadge(props: { state: TurnVerification }) {
  const theme = useTheme()
  const colors = (): BadgeColors => ({
    muted: theme.text.muted,
    success: theme.text.feedback.success.base,
    error: theme.text.feedback.error.base,
    warning: theme.text.feedback.warning.base,
  })
  return (
    <box flexShrink={0} paddingLeft={2}>
      <text>
        {props.state.status === "running" ? (
          <span style={{ fg: theme.text.feedback.info.base }}>⟳ Verifying changes...</span>
        ) : (
          <>
            <span style={{ fg: getVerificationColor(props.state.summary.status, colors()) }}>
              ▣ {props.state.summary.status}
            </span>
            <span style={{ fg: theme.text.muted }}> — {props.state.summary.explanation}</span>
          </>
        )}
      </text>
    </box>
  )
}
