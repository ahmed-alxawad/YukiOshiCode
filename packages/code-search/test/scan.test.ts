import { afterEach, beforeEach, describe, expect, test } from "bun:test"
import { realpathSync } from "node:fs"
import { mkdir, mkdtemp, rm, symlink, writeFile } from "node:fs/promises"
import os from "node:os"
import path from "node:path"
import {
  DEFAULT_EXTENSIONS,
  MAX_FILE_BYTES,
  createFileFilter,
  listFiles,
  normalizeExtensions,
  readIndexable,
  refusedRoot,
} from "../src/scan"

let root: string

beforeEach(async () => {
  root = await mkdtemp(path.join(os.tmpdir(), "scan-test-"))
})

afterEach(async () => {
  await rm(root, { recursive: true, force: true })
})

async function write(relPath: string, content: string | Buffer): Promise<void> {
  await mkdir(path.dirname(path.join(root, relPath)), { recursive: true })
  await writeFile(path.join(root, relPath), content)
}

describe("normalizeExtensions", () => {
  test("adds leading dots, lowercases, sorts and removes duplicates", () => {
    expect(normalizeExtensions(["TS", ".md", "ts", ".Py"])).toEqual([".md", ".py", ".ts"])
  })

  test("default list covers code and markdown", () => {
    expect(DEFAULT_EXTENSIONS).toContain(".ts")
    expect(DEFAULT_EXTENSIONS).toContain(".py")
    expect(DEFAULT_EXTENSIONS).toContain(".md")
    expect(DEFAULT_EXTENSIONS.length).toBeGreaterThanOrEqual(25)
  })
})

describe("listFiles", () => {
  test("honours every ignore file and always skips .git and node_modules", async () => {
    await write(".gitignore", "build/\n")
    await write(".opencodeignore", "secret.ts\n")
    await write(".yukioshiignore", "private/\n")
    await write("src/keep.ts", "export const a = 1\n")
    await write("build/out.ts", "x\n")
    await write("secret.ts", "x\n")
    await write("private/notes.md", "x\n")
    await write("node_modules/dep/index.ts", "x\n")
    await write(".git/hooks/pre.ts", "x\n")

    const filter = await createFileFilter(root)
    expect(await listFiles(root, filter)).toEqual(["src/keep.ts"])
  })

  test("filters by the extension list, with or without dots", async () => {
    await write("a.ts", "x\n")
    await write("b.py", "x\n")
    await write("c.txt", "x\n")
    const filter = await createFileFilter(root, ["py"])
    expect(await listFiles(root, filter)).toEqual(["b.py"])
  })

  test("uses forward slashes and does not follow symlinks", async () => {
    const outside = await mkdtemp(path.join(os.tmpdir(), "scan-outside-"))
    try {
      await writeFile(path.join(outside, "leak.ts"), "x\n")
      await write("dir/inner.ts", "x\n")
      await symlink(outside, path.join(root, "linked"))
      const filter = await createFileFilter(root)
      expect(await listFiles(root, filter)).toEqual(["dir/inner.ts"])
    } finally {
      await rm(outside, { recursive: true, force: true })
    }
  })

  test("refuses to scan the filesystem root", async () => {
    await expect(createFileFilter(path.parse(root).root)).rejects.toThrow("filesystem root")
  })

  test("rejects an empty extension list", async () => {
    await expect(createFileFilter(root, ["."])).rejects.toThrow("must not be empty")
  })
})

describe("readIndexable", () => {
  test("returns the text of a normal file", async () => {
    await write("a.ts", "hello\n")
    expect(await readIndexable(root, "a.ts")).toBe("hello\n")
  })

  test("returns undefined for a missing file", async () => {
    expect(await readIndexable(root, "nope.ts")).toBeUndefined()
  })

  test("returns undefined for a binary file", async () => {
    await write("bin.dat", Buffer.from([0x41, 0x00, 0x42]))
    expect(await readIndexable(root, "bin.dat")).toBeUndefined()
  })

  test("returns undefined for a file over 1 MiB", async () => {
    await write("big.txt", Buffer.alloc(MAX_FILE_BYTES + 1, "a"))
    expect(await readIndexable(root, "big.txt")).toBeUndefined()
  })

  test("rejects a path that escapes the root", async () => {
    await expect(readIndexable(root, "../outside.ts")).rejects.toThrow("escapes")
  })
})

describe("nested ignore files", () => {
  test("a subfolder rule applies only inside its folder, and deeper rules override it", async () => {
    await write("pkg/.gitignore", "*.gen.ts\n")
    await write("pkg/.kilocodeignore", "!keep.gen.ts\n")
    await write("pkg/a.gen.ts", "x\n")
    await write("pkg/keep.gen.ts", "x\n")
    await write("other/a.gen.ts", "x\n")

    const filter = await createFileFilter(root)
    expect(await listFiles(root, filter)).toEqual(["other/a.gen.ts", "pkg/keep.gen.ts"])
  })

  test("an excluded directory is not entered, and a negation cannot bring back its files", async () => {
    await write(".opencodeignore", "vendor/\n")
    await write("vendor/.yukioshiignore", "!lib.ts\n")
    await write("vendor/lib.ts", "x\n")
    await write("src/main.ts", "x\n")

    const filter = await createFileFilter(root)
    expect(await listFiles(root, filter)).toEqual(["src/main.ts"])
    expect(filter.allowsDirectory("vendor")).toBe(false)
  })
})

describe("readIndexable through a link", () => {
  test("does not read through a folder that is a link", async () => {
    const outside = await mkdtemp(path.join(os.tmpdir(), "scan-outside-"))
    await writeFile(path.join(outside, "config.py"), "key = 'outside the project'\n")
    await symlink(outside, path.join(root, "vendor"), "junction")

    expect(await readIndexable(root, "vendor/config.py")).toBeUndefined()
    await rm(outside, { recursive: true, force: true })
  })
})

describe("git's rules outside the tree", () => {
  const saved = { ...process.env }
  let home: string

  beforeEach(async () => {
    home = await mkdtemp(path.join(os.tmpdir(), "scan-home-"))
    process.env.HOME = home
    delete process.env.XDG_CONFIG_HOME
    delete process.env.GIT_CONFIG_GLOBAL
  })

  afterEach(async () => {
    process.env = { ...saved }
    await rm(home, { recursive: true, force: true })
  })

  const listed = async (folder = root) => listFiles(folder, await createFileFilter(folder, [".ts"]))

  test("honours info/exclude and the default global file, which .gitignore overrides", async () => {
    await write(".git/info/exclude", "local.ts\n")
    await mkdir(path.join(home, ".config/git"), { recursive: true })
    await writeFile(path.join(home, ".config/git/ignore"), "global.ts\nkept.ts\n")
    await write(".gitignore", "!kept.ts\n")
    for (const name of ["local.ts", "global.ts", "kept.ts", "a.ts"]) await write(name, "x")

    expect(await listed()).toEqual(["a.ts", "kept.ts"])
  })

  test("follows core.excludesFile of the user's config and ignores that of the project", async () => {
    await writeFile(path.join(home, ".gitconfig"), '[core]\n\texcludesFile = "~/mine" # comment\n')
    await writeFile(path.join(home, "mine"), "secret.ts\n")
    await write(".git/config", "[core]\n\texcludesFile = /nonexistent\n")
    for (const name of ["secret.ts", "a.ts"]) await write(name, "x")

    expect(await listed()).toEqual(["a.ts"])
  })

  test("finds info/exclude from a worktree, where .git is a file", async () => {
    await write("main/.git/info/exclude", "tree/private.ts\nprivate.ts\n")
    await write("main/.git/worktrees/tree/commondir", "../..\n")
    await write("tree/.git", "gitdir: ../main/.git/worktrees/tree\n")
    await write("tree/private.ts", "x")
    await write("tree/a.ts", "x")

    expect(await listed(path.join(root, "tree"))).toEqual(["a.ts"])
  })
})

describe("folders that are never indexed", () => {
  test("refuses the root, the home folder and its parents, not a project inside it", () => {
    // The real path: these folders do not exist, so a link above them (the temporary folder of macOS) stays unresolved.
    const top = realpathSync(root)
    const home = path.join(top, "users", "me")
    for (const folder of [path.parse(top).root, top, path.join(top, "users"), home])
      expect(refusedRoot(folder, home)).toContain("Open a project folder")
    expect(refusedRoot(path.join(home, "project"), home)).toBeUndefined()
    expect(refusedRoot(path.join(top, "elsewhere"), home)).toBeUndefined()
  })
})
