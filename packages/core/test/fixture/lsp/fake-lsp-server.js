// A stand-in language server for tests: it publishes one error for any document whose text contains ERROR.
const { Buffer } = require("node:buffer")

let buffer = Buffer.alloc(0)

function send(message) {
  const body = Buffer.from(JSON.stringify(message), "utf8")
  process.stdout.write(`Content-Length: ${body.length}\r\n\r\n`)
  process.stdout.write(body)
}

function handle(message) {
  switch (message.method) {
    case "initialize":
      return send({ jsonrpc: "2.0", id: message.id, result: { capabilities: {} } })
    case "shutdown":
      return send({ jsonrpc: "2.0", id: message.id, result: null })
    case "exit":
      return process.exit(0)
    case "textDocument/didOpen":
    case "textDocument/didChange": {
      const uri = message.params.textDocument.uri
      const text =
        message.method === "textDocument/didOpen"
          ? message.params.textDocument.text
          : message.params.contentChanges[0].text
      const diagnostics = text.includes("ERROR")
        ? [{ range: { start: { line: 0, character: 0 }, end: { line: 0, character: 5 } }, severity: 1, message: "fake error" }]
        : []
      return send({ jsonrpc: "2.0", method: "textDocument/publishDiagnostics", params: { uri, diagnostics } })
    }
    case "textDocument/documentSymbol": {
      // One symbol over the first three lines of any file.
      const range = { start: { line: 0, character: 0 }, end: { line: 2, character: 1 } }
      return send({ jsonrpc: "2.0", id: message.id, result: [{ name: "fake", kind: 12, range, selectionRange: range }] })
    }
    default:
      if (message.id !== undefined) send({ jsonrpc: "2.0", id: message.id, result: null })
  }
}

process.stdin.on("data", (chunk) => {
  buffer = Buffer.concat([buffer, chunk])
  for (;;) {
    const end = buffer.indexOf("\r\n\r\n")
    if (end === -1) return
    const match = /Content-Length: (\d+)/.exec(buffer.subarray(0, end).toString("ascii"))
    const length = Number(match[1])
    if (buffer.length < end + 4 + length) return
    const message = JSON.parse(buffer.subarray(end + 4, end + 4 + length).toString("utf8"))
    buffer = buffer.subarray(end + 4 + length)
    handle(message)
  }
})
