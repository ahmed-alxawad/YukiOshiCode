import { afterEach, beforeEach, describe, expect, test } from "bun:test"
import fs from "fs/promises"
import path from "path"
import { tmpdir } from "../fixture/tmpdir"
import { writeCrontab } from "../../src/schedule/system"

const saved = process.env.YUKIOSHI_CRONTAB

async function fakeCrontab(dir: string, script: string) {
  const file = path.join(dir, "crontab")
  await fs.writeFile(file, `#!/bin/sh\n${script}\n`)
  await fs.chmod(file, 0o755)
  return file
}

describe.skipIf(process.platform === "win32")("removing the last scheduled job from crontab", () => {
  beforeEach(() => {
    delete process.env.YUKIOSHI_CRONTAB
  })

  afterEach(() => {
    if (saved === undefined) delete process.env.YUKIOSHI_CRONTAB
    else process.env.YUKIOSHI_CRONTAB = saved
  })

  test("reports a refused removal", async () => {
    await using tmp = await tmpdir()
    const program = await fakeCrontab(tmp.path, 'echo "cannot remove" >&2; exit 1')
    await expect(writeCrontab("", program)).rejects.toThrow("Failed to remove crontab (exit 1): cannot remove")
  })

  test("accepts that there was no crontab", async () => {
    await using tmp = await tmpdir()
    const program = await fakeCrontab(tmp.path, 'echo "no crontab for user" >&2; exit 1')
    await writeCrontab("", program)
  })
})
