export * as MandatoryPermission from "./mandatory"

import type { PermissionV1 } from "@yukioshi/schema/permission-v1"
import { PrivateAddressPermission } from "./private-address"

/**
 * Asks that only a person, or one specific setting in their own global config, may answer. Auto modes,
 * general allow rules, saved approvals and the review model do not, and an unattended run refuses them.
 */

/** The permission to run one shell command outside the sandbox. */
export const SANDBOX_ESCAPE = "unsandboxed"

export function isMandatory(request: { permission: string; metadata?: PermissionV1.Request["metadata"] }) {
  return request.permission === SANDBOX_ESCAPE || PrivateAddressPermission.isPrivateAddressAsk(request.metadata)
}

/** The feedback an unattended runner sends back when it refuses one. */
export function refusalText(request: Pick<PermissionV1.Request, "permission" | "patterns" | "metadata">) {
  if (request.permission !== SANDBOX_ESCAPE) return PrivateAddressPermission.refusalText(request)
  return (
    "Running this command outside the sandbox was refused: an unattended run has no one to approve it. " +
    'To allow it for yourself, set "permission": { "unsandboxed": ... } in the global config; otherwise find a way that works inside the sandbox.'
  )
}
