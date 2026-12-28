// C0 and C1 control characters, DEL, but not newline and tab. An agent can put an escape sequence in any text it sends:
// it could clear the screen or write the clipboard (OSC 52). Shown as \xNN, the text stays readable and harmless.
const CONTROL = /[\u0000-\u0008\u000b-\u001f\u007f-\u009f]/g

/** Text sent by an agent, made safe for the terminal: control characters become a visible \xNN. */
export function plain(text: string): string {
  return text.replace(CONTROL, (char) => `\\x${char.charCodeAt(0).toString(16).padStart(2, "0")}`)
}
