/**
 * A link written by a model becomes a terminal hyperlink (OSC 8). Only web and mail addresses without control
 * characters may: other schemes would be opened by the terminal, and a control byte could end the sequence early.
 */
export function safeHyperlink(url: string) {
  return /^(https?|mailto):[^\u0000-\u001f\u007f-\u009f]*$/i.test(url)
}
