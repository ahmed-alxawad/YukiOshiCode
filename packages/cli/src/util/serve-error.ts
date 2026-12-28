/** Plain words for why the server could not listen, with what to try next. Other failures stay as they are. */
export function serveStartError(error: unknown, hostname: string, port: number | undefined) {
  // The managed service already says who holds its port and what to do; its cause would otherwise replace that.
  if (error instanceof Error && error.message.startsWith("Managed service port")) return error
  const codes = chain(error).join(" ")
  const at = port === undefined ? "the port" : `port ${port}`
  if (/EADDRINUSE|address already in use/i.test(codes))
    return new Error(
      `${port === undefined ? "The port" : `Port ${port}`} on ${hostname} is already in use. Stop the program using it, or pick another port with \`yukioshi serve --port <number>\` (--port 0 picks a free one).`,
      { cause: error },
    )
  if (/EACCES/.test(codes))
    return new Error(
      `Not allowed to listen on ${at}. Ports below 1024 need elevated rights; use \`--port 4096\` or another high port.`,
      { cause: error },
    )
  if (/EADDRNOTAVAIL|ENOTFOUND|getaddrinfo/.test(codes))
    return new Error(
      `Cannot listen on "${hostname}": that address does not exist on this machine. Use \`--hostname 127.0.0.1\` (this computer only) or \`--hostname 0.0.0.0\` (all interfaces).`,
      { cause: error },
    )
  return error
}

function chain(error: unknown, depth = 0): string[] {
  if (typeof error !== "object" || error === null || depth > 5) return []
  return [
    "code" in error ? String(error.code) : "",
    "message" in error ? String(error.message) : "",
    ...("cause" in error ? chain(error.cause, depth + 1) : []),
  ]
}
