import { afterEach, beforeEach, describe, expect, test } from "bun:test"
import { readFile, writeFile } from "node:fs/promises"
import { join } from "node:path"
import { installEmbedded, resolveProgram, sha256Hex } from "../src/program"
import { makeDataDir, removeDataDir } from "./helpers"

let dataDir: string
let sourceFile: string
const bytes = new TextEncoder().encode("#!/bin/sh\necho backend\n")
const digest = sha256Hex(bytes)

beforeEach(async () => {
  dataDir = await makeDataDir()
  sourceFile = join(dataDir, "embedded-source")
  await writeFile(sourceFile, bytes)
})

afterEach(async () => {
  await removeDataDir(dataDir)
})

const embedded = () => ({ file: sourceFile, sha256: digest, version: "0.0.0" })

describe("installEmbedded", () => {
  test("copies the program under a name with its hash", async () => {
    const target = await installEmbedded(dataDir, embedded())
    expect(target).toBe(join(dataDir, "agents", "bin", `yukioshi-agentd-${digest.slice(0, 16)}`))
    expect(await readFile(target)).toEqual(Buffer.from(bytes))
  })

  test("replaces a damaged copy before it is used", async () => {
    const target = await installEmbedded(dataDir, embedded())
    await writeFile(target, "damaged")
    await installEmbedded(dataDir, embedded())
    expect(await readFile(target)).toEqual(Buffer.from(bytes))
  })

  test("lets two installs at the same time finish with the same program", async () => {
    const [first, second] = await Promise.all([
      installEmbedded(dataDir, embedded()),
      installEmbedded(dataDir, embedded()),
    ])
    expect(first).toBe(second)
    expect(await readFile(first)).toEqual(Buffer.from(bytes))
  })

  test("refuses a program that does not match its checksum", async () => {
    const error = await installEmbedded(dataDir, { ...embedded(), sha256: "0".repeat(64) }).catch((caught) => caught)
    expect(error.code).toBe("program")
    expect(error.message).toContain("checksum")
  })
})

describe("resolveProgram", () => {
  test("uses the path given", async () => {
    expect(await resolveProgram({ dataDir, program: sourceFile })).toBe(sourceFile)
  })

  test("fails when the build has no program and no path was given", async () => {
    const error = await resolveProgram({ dataDir, embedded: null }).catch((caught) => caught)
    expect(error.code).toBe("program")
  })
})
