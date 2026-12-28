import { EOL } from "node:os"

/**
 * Reads one line from the terminal without echo, so a password is never shown or kept in the shell history.
 * Without a terminal (a pipe), the first line of standard input is read. Ctrl+C cancels.
 */
export function readHidden(prompt: string): Promise<string> {
  const stdin = process.stdin
  process.stderr.write(prompt)
  return new Promise((resolve, reject) => {
    let text = ""
    const finish = (error?: Error) => {
      stdin.removeListener("data", onData)
      stdin.removeListener("end", onEnd)
      if (stdin.isTTY) stdin.setRawMode(false)
      stdin.pause()
      process.stderr.write(EOL)
      if (error) reject(error)
      else resolve(text)
    }
    const onData = (chunk: Buffer | string) => {
      // Arrow and other keys send escape sequences (ESC [ ... letter): they are dropped whole, not typed as letters.
      for (const char of chunk.toString("utf8").replace(/\u001b\[[0-9;?]*[A-Za-z~]/g, "")) {
        if (char === "\r" || char === "\n") return finish()
        if (char === "\u0003") return finish(new Error("cancelled"))
        if (char === "\u007f" || char === "\b") text = text.slice(0, -1)
        // Other control keys (arrows send escape sequences) are not part of a password.
        else if (char >= " ") text += char
      }
    }
    // A pipe that ends without a line break still gives its text; without this the command would wait forever.
    const onEnd = () => finish()
    if (stdin.isTTY) stdin.setRawMode(true)
    stdin.on("data", onData)
    stdin.on("end", onEnd)
    stdin.resume()
  })
}
