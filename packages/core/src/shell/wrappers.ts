export * as ShellWrappers from "./wrappers.js"

// Programs whose arguments are themselves a command or a script: "always allow `timeout 60 npm test`"
// must not become `timeout *`, which would allow any command at all.
export const RUNNERS = new Set([
  "env", "sudo", "doas", "su", "timeout", "nice", "nohup", "time", "command", "exec", "xargs", "eval", "watch",
  "busybox", "stdbuf", "find", "sh", "bash", "zsh", "dash", "ksh", "fish", "pwsh", "powershell", "cmd", "ssh",
  "npx", "bunx", "pnpx", "uvx", "python", "python3", "node", "deno", "perl", "ruby", "php",
])

type Wrapper = {
  /** Options that take a value: the next word, or the rest of a short-option word (`-u root`, `-uroot`). */
  values: ReadonlySet<string>
  /** Options that take no value. */
  flags: ReadonlySet<string>
  /** Words after the options that belong to the wrapper, such as the duration of `timeout 5`. */
  operands: number
}

const set = (names = "") => new Set(names.split(" ").filter(Boolean))
const wrapper = (values = "", flags = "", operands = 0): Wrapper => ({
  values: set(values),
  flags: set(flags),
  operands,
})

// Wrappers and the options they take. An option that is not listed here makes the command unclear: the
// program behind it cannot be told for sure, so the caller asks a person instead of guessing.
const WRAPPERS = new Map<string, Wrapper>([
  ["env", wrapper("-u --unset -C --chdir", "-i --ignore-environment -0 --null -v --debug")],
  ["command", wrapper("", "-p -v -V")],
  ["builtin", wrapper()],
  ["exec", wrapper("-a", "-c -l")],
  ["nohup", wrapper()],
  ["time", wrapper("-f --format -o --output", "-p -a --append -v --verbose -q --quiet")],
  ["nice", wrapper("-n --adjustment")],
  ["timeout", wrapper("-s --signal -k --kill-after", "-v --verbose --foreground --preserve-status", 1)],
  [
    "sudo",
    wrapper(
      "-C --close-from -D --chdir -g --group -p --prompt -r --role -t --type -T --command-timeout -U --other-user " +
        "-u --user",
      "-A --askpass -b --background -E --preserve-env -e --edit -H --set-home -h --help -i --login -K " +
        "--remove-timestamp -k --reset-timestamp -l --list -n --non-interactive -P --preserve-groups -S --stdin " +
        "-s --shell -V --version -v --validate",
    ),
  ],
  ["doas", wrapper("-u -C", "-L -n -s")],
  ["busybox", wrapper()],
  ["stdbuf", wrapper("-i --input -o --output -e --error")],
  [
    "xargs",
    wrapper(
      "-I -n --max-args -P --max-procs -L --max-lines -s --max-chars -E -d --delimiter -a --arg-file",
      "-0 --null -r --no-run-if-empty -t --verbose -p --interactive -x --exit -o --open-tty",
    ),
  ],
])

const MAX_WRAPPERS = 16

const find = (word: string) => WRAPPERS.get(word.replace(/^\\/, "").split("/").pop()!)

/**
 * Where the program itself starts, past leading `VAR=x` assignments and wrappers with their options. `unclear`
 * is set when a wrapper has an option that is not in the table, so the program cannot be told for sure.
 */
export function wrappedProgram(words: string[]): { index: number; unclear: boolean } {
  let index = 0
  for (let guard = 0; guard < MAX_WRAPPERS && index < words.length; guard++) {
    const word = words[index]!
    if (/^[A-Za-z_][A-Za-z0-9_]*=/.test(word)) {
      index++
      continue
    }
    const found = find(word)
    if (!found) return { index, unclear: false }
    const options = skipOptions(words, index + 1, found)
    if (options.unclear) return { index: options.index, unclear: true }
    index = options.index + found.operands
  }
  const rest = words[index]
  return { index, unclear: rest !== undefined && find(rest) !== undefined }
}

function skipOptions(words: string[], start: number, wrapper: Wrapper): { index: number; unclear: boolean } {
  let index = start
  while (index < words.length) {
    const word = words[index]!
    if (word === "--") return { index: index + 1, unclear: false }
    if (!word.startsWith("-") || word === "-") return { index, unclear: false }
    if (word.startsWith("--")) {
      const name = word.split("=")[0]!
      if (wrapper.values.has(name)) index += word.includes("=") ? 1 : 2
      else if (wrapper.flags.has(name)) index += 1
      else return { index, unclear: true }
      continue
    }
    const option = shortOptions(word, wrapper)
    if (option === undefined) return { index, unclear: true }
    index += option ? 2 : 1
  }
  return { index, unclear: false }
}

// A cluster of short options such as `-Eu root`: true when its last option takes the next word as value.
function shortOptions(word: string, wrapper: Wrapper): boolean | undefined {
  // `nice -5` is the old spelling of `-n 5`.
  if (/^-\d+$/.test(word)) return false
  for (let at = 1; at < word.length; at++) {
    const name = `-${word[at]}`
    if (wrapper.values.has(name)) return at === word.length - 1
    if (!wrapper.flags.has(name)) return undefined
  }
  return false
}
