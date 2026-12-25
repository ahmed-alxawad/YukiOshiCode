import path from "node:path"
import { YUKIOSHI_CHANNEL } from "./version"

export function databasePath(data: string) {
  const filename =
    process.env.YUKIOSHI_DB ??
    (["latest", "dev", "beta", "next", "prod"].includes(YUKIOSHI_CHANNEL) ||
    process.env.YUKIOSHI_DISABLE_CHANNEL_DB === "1" ||
    process.env.YUKIOSHI_DISABLE_CHANNEL_DB === "true"
      ? "yukioshi.db"
      : `yukioshi-${YUKIOSHI_CHANNEL.replace(/[^a-zA-Z0-9._-]/g, "-")}.db`)
  return filename === ":memory:" ? filename : path.resolve(data, filename)
}
