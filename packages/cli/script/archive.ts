import { $ } from "bun"
import { copyFile } from "node:fs/promises"
import path from "node:path"

const root = path.resolve(import.meta.dirname, "../../..")
const licenseFiles = ["LICENSE", "THIRD-PARTY-NOTICES.md"]

// Writes `<outdir>/<target>.tar.gz` (Linux) or `.zip` with the program and the licence files at its root.
// The install scripts and the updater of released versions download exactly these names and this layout.
export async function archiveRelease(input: { binDir: string; outdir: string; target: string; os: string }) {
  for (const file of licenseFiles) await copyFile(path.join(root, file), path.join(input.binDir, file))
  const archive = path.join(input.outdir, input.target)
  if (input.os === "linux") return void (await $`tar -czf ${archive}.tar.gz *`.cwd(input.binDir))
  await $`zip -qr ${archive}.zip *`.cwd(input.binDir)
}
