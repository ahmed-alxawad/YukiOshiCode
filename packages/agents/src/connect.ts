import type { Connect } from "./api"
import { BackendClient } from "./client"
import { openSession } from "./session"

/** Finds the running agent backend or starts one, and returns a client for it. */
export const connect: Connect = async (options) => {
  const connection = await openSession(options)
  return new BackendClient(options, connection)
}
