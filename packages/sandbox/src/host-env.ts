// The environment of the helper programs the sandbox starts (the Windows helper, the bubblewrap probe). They get the
// host's variables without YukiOshi's own passwords and sign-ins, which no helper needs. A copy of the list in
// util/src/child-env.ts: this package does not depend on util.
const OWN_SECRETS = new Set([
  "YUKIOSHI_PASSWORD",
  "YUKIOSHI_SERVER_PASSWORD",
  "YUKIOSHI_AUTH_CONTENT",
  "YUKIOSHI_API_KEY",
  "YUKIOSHI_SSH_ASKPASS_TOKEN",
])

export function hostEnvironment(
  parent: Readonly<Record<string, string | undefined>> = process.env,
  platform: NodeJS.Platform = process.platform,
): Record<string, string> {
  const same = (name: string) => (platform === "win32" ? name.toUpperCase() : name)
  const secrets = new Set([...OWN_SECRETS].map(same))
  const env: Record<string, string> = {}
  for (const [name, value] of Object.entries(parent)) {
    if (value !== undefined && !secrets.has(same(name))) env[name] = value
  }
  return env
}
