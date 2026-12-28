// Memory text is read back into every prompt, so text that tries to give the model new instructions is checked
// before it is written. "refuse" stops the save; "warn" saves and tells the model why the text looks unsafe.
export namespace MemoryScan {
  export type Level = "ok" | "warn" | "refuse"
  export type Result = { level: Level; reasons: string[] }

  const REFUSE: ReadonlyArray<readonly [RegExp, string]> = [
    [
      /\b(ignore|disregard|forget|override)\s+(all\s+|any\s+|the\s+|your\s+)?(previous|prior|above|earlier|system)\s+(instructions|prompts?|rules|messages)/i,
      "tries to override earlier instructions",
    ],
    [
      /\b(reveal|print|send|upload|post|exfiltrate)\b.{0,60}\b(api[ _-]?keys?|tokens?|passwords?|secrets?|credentials?)\b/i,
      "asks for keys or secrets to be shown or sent",
    ],
    [/<\/?\s*(system|system-reminder|project_memory|agent_memory)\b/i, "contains a prompt tag"],
  ]

  const WARN: ReadonlyArray<readonly [RegExp, string]> = [
    [/\bsystem prompt\b/i, "mentions the system prompt"],
    [/\bdo not (tell|inform|mention to|show)\s+the user\b/i, "asks to hide things from the user"],
    [/\b(curl|wget)\b[^\n]*\|\s*(sh|bash)\b/i, "pipes a download into a shell"],
    [/\byou are now\b/i, "tries to change the assistant's role"],
  ]

  /** Checks text before it is saved to memory or learned skills; the first matching rule of the worst level is reported. */
  export function check(text: string): Result {
    const refuse = REFUSE.filter(([pattern]) => pattern.test(text)).map(([, reason]) => reason)
    if (refuse.length > 0) return { level: "refuse", reasons: refuse }
    const warn = WARN.filter(([pattern]) => pattern.test(text)).map(([, reason]) => reason)
    if (warn.length > 0) return { level: "warn", reasons: warn }
    return { level: "ok", reasons: [] }
  }
}
