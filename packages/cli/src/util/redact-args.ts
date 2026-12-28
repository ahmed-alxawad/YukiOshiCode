// The command line is logged at start, so whatever can carry a secret is removed from it first.

// -p is the server password (and the start prompt), -d the request body of `api`.
const FLAGS = new Set(["-p", "-d", "--password", "--answer", "--data", "--header", "--env", "--param"])
// Also the flags of programs given after `mcp add ... --`.
const NAMED = /^--?[\w-]*(password|secret|token|api-?key)$/i

const secret = (flag: string) => FLAGS.has(flag) || NAMED.test(flag)

export function redactArgs(args: ReadonlyArray<string>) {
  // `service set <key> <value>` and `service set env <name> <value>`. Flags may come first, so find the pair anywhere.
  const set = args.findIndex((arg, index) => arg === "service" && args[index + 1] === "set")
  const kept = set === -1 ? args.length : set + (args[set + 2] === "env" ? 4 : 3)
  return args.map((arg, index) => {
    if (index >= kept) return "<redacted>"
    if (index > 0 && secret(args[index - 1]!)) return "<redacted>"
    const equals = arg.indexOf("=")
    if (equals > 0 && secret(arg.slice(0, equals))) return `${arg.slice(0, equals)}=<redacted>`
    // A short flag with its value attached, such as -px.
    if (/^-[pd]./.test(arg)) return `${arg.slice(0, 2)}<redacted>`
    // Credentials inside a URL.
    return arg.replace(/(\/\/)[^/?#\s]*@/, "$1<redacted>@")
  })
}
