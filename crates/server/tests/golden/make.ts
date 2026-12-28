// Generates the golden cases for the Rust front. Run with bun from this folder:
//   bun make.ts
// Every expected value is computed by the real TypeScript code in packages/server/src (cors.ts, auth.ts,
// request-site.ts) and by the JavaScript built-ins and Effect's Base64 decoder. Nothing is written by hand.
// The data is made up: test passwords and fixed clock values, no paths or keys of a real machine.
import { writeFileSync } from "node:fs"
import path from "node:path"
// The same effect package that packages/server uses, imported by path because this folder has no node_modules.
import { Option, Redacted, Result } from "../../../../packages/server/node_modules/effect/dist/index.js"
import { Base64 } from "../../../../packages/server/node_modules/effect/dist/encoding/index.js"
import * as ServerAuth from "../../../../packages/server/src/auth"
import { isAllowedCorsOrigin, isAllowedHost, isAllowedRequestOrigin, isLoopbackBind } from "../../../../packages/server/src/cors"
import { rejected } from "../../../../packages/server/src/request-site"

const out = (name: string, value: unknown) =>
  writeFileSync(path.join(import.meta.dir, name), JSON.stringify(value, null, 1) + "\n")

const NOW = 1_800_000_000_123
const PAST = NOW - (ServerAuth.SESSION_COOKIE_SECONDS + 3600) * 1000
const SECRET = "golden-secret-0001"

// ---- cors.ts ----------------------------------------------------------------------------------------------

const origins: Array<string | null> = [
  null, "", "null", "http://localhost:3000", "http://localhost", "http://localhost:", "https://localhost:3000",
  "http://127.0.0.1:4096", "http://127.0.0.1", "http://127.0.0.2:4096", "http://[::1]:3000", "oc://renderer",
  "oc://renderer/app", "oc://rendererx", "tauri://localhost", "http://tauri.localhost", "https://tauri.localhost",
  "https://app.yukioshi.com", "https://yukioshi.com", "https://a.b.yukioshi.com", "https://app.preview.yukioshi.com",
  "https://yukioshi.com.evil.test", "https://evil.yukioshi.com.evil.test", "https://Yukioshi.com", "https://.yukioshi.com",
  "https://a..yukioshi.com", "https://-a.yukioshi.com", "https://a_b.yukioshi.com", "http://app.yukioshi.com",
  "https://yukioshi.com:443", "https://editor.example.com:3000", "https://example.com", "http://example.com",
  "https://example.com.evil.test", "http://192.168.1.10:3001", "http://192.168.1.10:3002", "https://untrusted.example",
  "http://localhost:3000/path", "https://example.com/", "https://sub.example.com",
]
const corsLists: string[][] = [[], ["http://192.168.1.10:3001", "https://example.com", "https://editor.example.com:3000"], ["http://localhost:9999"]]

const originCases = origins.flatMap((origin) =>
  corsLists.map((cors) => ({ origin, cors, expected: isAllowedCorsOrigin(origin ?? undefined, { cors }) })),
)

const requestHosts: Array<string | null> = [null, "", "localhost:3000", "127.0.0.1:4096", "192.168.1.10:1029", "example.com", "example.com:443"]
const requestOriginCases = origins.flatMap((origin) =>
  requestHosts.map((host) => ({
    origin,
    host,
    cors: corsLists[1],
    expected: isAllowedRequestOrigin(origin ?? undefined, host ?? undefined, { cors: corsLists[1] }),
  })),
)

const loopbackNames: Array<string | null> = [
  null, "", "localhost", "LOCALHOST", "::1", "[::1]", "127.0.0.1", "127.255.255.255", "127.0.0.0", "127.0.256.1",
  "127.0.0.01", "127.000.000.001", "192.168.1.10", "0.0.0.0", "128.0.0.1", "127.0.0", "127.0.0.1.1", "127.a.0.1",
  "127.0.0.1000", "example.com", "::", "0127.0.0.1", "127.0.0.-1", " 127.0.0.1",
]
const loopbackCases = loopbackNames.map((hostname) => ({ hostname, expected: isLoopbackBind(hostname ?? undefined) }))

const hostNames: Array<string | null> = [
  null, "", "localhost:3000", "localhost", "LOCALHOST:3000", "project.localhost:3000", "localhost.:3000", "127.0.0.1:3000",
  "127.0.0.1", "0.0.0.0:3000", "10.0.0.1", "192.168.1.10:1029", "256.0.0.1", "[::1]:3000", "[::1]", "[fe80::1]:3000",
  "editor.example.com:3000", "editor.example.com", "EDITOR.example.com:3000", "editor.example.com.:3000",
  "other.example.com:3000", "attacker.example", "attacker.example@localhost", "attacker.example/path",
  "attacker.example\\path", "attacker.example?x", "attacker.example#x", "attacker.example x", "user:pass@localhost",
  "localhost:99999", "2130706433", "0x7f.1", "127.1", "xn--80ak6aa92e.com", "exa mple.com", "example.com\u00a0",
  "ex\u00e4mple.com", "localhost\u00a0", "a.localhost", "localhost.localhost", "[::1", "1.2.3.4.5", "1.2.3.4:",
  "example.com:", ":3000", "http://localhost:3000",
]
const hostCases = hostNames.flatMap((host) => [
  { host, cors: [] as string[], expected: isAllowedHost(host ?? undefined, { cors: [] }) },
  {
    host,
    cors: ["https://editor.example.com:3000"],
    expected: isAllowedHost(host ?? undefined, { cors: ["https://editor.example.com:3000"] }),
  },
])

// ---- auth.ts ----------------------------------------------------------------------------------------------

const configs: Array<{ password: string | null; username: string }> = [
  { password: SECRET, username: "yukioshi" },
  { password: "p@ss:word/with?odd#chars", username: "yukioshi" },
  { password: "pässwörd-ünïcode", username: "yukioshi" },
  { password: "", username: "yukioshi" },
  { password: null, username: "yukioshi" },
  { password: SECRET, username: "custom" },
]
const configOf = (c: { password: string | null; username: string }) => ({
  password: c.password === null ? Option.none<string>() : Option.some(c.password),
  username: c.username,
})

const session = ServerAuth.issueSession(configOf(configs[0]), NOW)!
const pastSession = ServerAuth.issueSession(configOf(configs[0]), PAST)!
const sessionTokens: string[] = [
  session,
  pastSession,
  `${session}x`,
  `${session.split(".")[0]}.${session.split(".")[1].slice(0, -1)}`,
  `${Number(session.split(".")[0]) + 1}.${session.split(".")[1]}`,
  ` ${session}`,
  `+${session}`,
  `0${session}`,
  `0x${Number(session.split(".")[0]).toString(16)}.${session.split(".")[1]}`,
  `${session.split(".")[0]}.`,
  `.${session.split(".")[1]}`,
  `${session}.extra`,
  `1.abc`,
  `9007199254740991.${session.split(".")[1]}`,
  `9007199254740992.${session.split(".")[1]}`,
  `00${session}`,
  `${session.toUpperCase()}`,
  "",
  "not-a-token",
  "1.",
  "123456789012345678901234567890.abc",
]

const authorizedCases: Array<Record<string, unknown>> = []
for (const config of configs) {
  const creds = [
    { username: "yukioshi", password: SECRET },
    { username: "yukioshi", password: "wrong" },
    { username: "yukioshi", password: "" },
    { username: "custom", password: SECRET },
    { username: "yukioshi", password: SECRET + "x" },
    { username: "yukioshi", password: session },
    { username: "yukioshi", password: pastSession },
    { username: "yukioshi", password: `${session}x` },
    { username: "", password: "" },
    { username: "yukioshi", password: "p@ss:word/with?odd#chars" },
    { username: "yukioshi", password: "pässwörd-ünïcode" },
  ]
  for (const cred of creds) {
    authorizedCases.push({
      config,
      credential: cred,
      expected: ServerAuth.authorized(
        { username: cred.username, password: Redacted.make(cred.password) },
        configOf(config),
      ),
    })
  }
}

const sessionCases = []
for (const config of configs) {
  for (const token of sessionTokens) {
    sessionCases.push({ config, token, expected: ServerAuth.verifySession(token, configOf(config)) })
  }
}

const issueSessionCases = []
for (const config of configs) {
  for (const now of [0, 1_000, NOW, PAST, 1_700_000_000_999]) {
    const token = ServerAuth.issueSession(configOf(config), now)
    issueSessionCases.push({ config, now, expected: token ?? null })
  }
}

const TICKET_PATHS = ["gpu:~/clip.mp4", "gpu:~/other.mp4", "", "a\nb", "pässwörd/ünï.png", "C:\\Users\\example\\a.png", "x"]
const fileIssueCases = []
for (const config of configs) {
  for (const p of TICKET_PATHS) {
    const issued = ServerAuth.issueFileTicket(configOf(config), p, NOW)
    fileIssueCases.push({ config, path: p, now: NOW, expected: issued ? { ticket: issued.ticket, expires: issued.expires } : null })
  }
}

const fileTicketCases = []
const ticket = ServerAuth.issueFileTicket(configOf(configs[0]), "gpu:~/clip.mp4", NOW)!.ticket
const expiredTicket = ServerAuth.issueFileTicket(configOf(configs[0]), "gpu:~/clip.mp4", PAST)!.ticket
const [tStamp, tMac] = ticket.split(".")
for (const [candidate, p, now] of [
  [ticket, "gpu:~/clip.mp4", NOW],
  [ticket, "gpu:~/other.mp4", NOW],
  [ticket, "gpu:~/clip.mp4", Number(tStamp) * 1000],
  [ticket, "gpu:~/clip.mp4", Number(tStamp) * 1000 - 1],
  [ticket, "gpu:~/clip.mp4", NOW + 3600 * 1000],
  [`${ticket}x`, "gpu:~/clip.mp4", NOW],
  [`${Number(tStamp) + 1}.${tMac}`, "gpu:~/clip.mp4", NOW],
  [expiredTicket, "gpu:~/clip.mp4", NOW],
  [session, "gpu:~/clip.mp4", NOW],
  [`${tStamp}.`, "gpu:~/clip.mp4", NOW],
  [` ${tStamp}.${tMac}`, "gpu:~/clip.mp4", NOW],
  [`+${tStamp}.${tMac}`, "gpu:~/clip.mp4", NOW],
  ["1.abc", "gpu:~/a.png", NOW],
  ["", "gpu:~/a.png", NOW],
  [ticket, "gpu:~/clip.mp4\n", NOW],
  [ticket, "", NOW],
] as const) {
  for (const config of [configs[0], configs[3], configs[4]]) {
    fileTicketCases.push({
      config,
      ticket: candidate,
      path: p,
      now,
      expected: ServerAuth.verifyFileTicket(candidate, p, configOf(config), now),
    })
  }
}

// ---- request-site.ts --------------------------------------------------------------------------------------

const urls = [
  "/api", "/api/", "/api/path", "/API/path", "/Api/Info", "/api/info?x=1", "/api/info#frag", "/api/info;x=1",
  "/%61pi/path", "/%61PI/path", "//api/experimental/machine/file/read", "///api//path", "//a:b/api/info", "//api/info",
  "http://localhost:3000/api/info", "https://example.com/api/path", "http://localhost/", "/api/fs/read/../../../api/x",
  "/api/experimental/artifacts/art_1/view/", "/api/experimental/artifacts/art_1/view", "/api/experimental/artifacts/art_1/viewer",
  "/api/experimental/artifacts/art_1/view/x", "/api/experimental/artifacts//view", "/api/experimental/artifacts/view",
  "/api/experimental/artifacts/art_1/VIEW/", "/api/experimental/artifacts/art_1/view;x", "/%41pi/path",
  "/api%2Fpath", "/api%2fpath", "/%E4%BD%A0/api", "/%ZZ/api", "/%C3%28/api", "/apiary", "/", "/app", "/workspace/api",
  "/api/%25", "/api/%2e%2e/x", "/api/a%20b", "*", "",
]
const siteValues: Array<string | undefined> = [undefined, "same-origin", "same-site", "cross-site", "none"]
const modeValues: Array<string | undefined> = [undefined, "navigate", "cors", "no-cors"]
const originValues: Array<string | undefined> = [undefined, "", "null", "https://app.yukioshi.com", "oc://renderer", "http://localhost:3000", "https://example.com", "http://127.0.0.1:4096"]
const siteCases = []
for (const url of urls) {
  for (const site of siteValues) {
    for (const mode of modeValues) {
      const origin = originValues[(urls.indexOf(url) + siteValues.indexOf(site) + modeValues.indexOf(mode)) % originValues.length]
      const headers: Record<string, string> = {}
      if (site !== undefined) headers["sec-fetch-site"] = site
      if (mode !== undefined) headers["sec-fetch-mode"] = mode
      if (origin !== undefined) headers.origin = origin
      headers.host = "localhost:4096"
      siteCases.push({
        url,
        headers,
        cors: [] as string[],
        expected: rejected({ url, headers } as never, { cors: [] }),
      })
    }
  }
}

// ---- decodeURI (JavaScript built-in) and Effect's Base64 decoder ------------------------------------------

const decodeInputs = [
  "", "abc", "%41", "%61pi", "%2e", "%2F", "%3b", "%3B", "%3f", "%23", "%25", "%7e", "%E4%BD%A0", "%e4%bd%a0", "%C3%A9",
  "%C3", "%C3%28", "%E4%BD", "%F0%9F%98%80", "%F0%9F%98", "%ED%A0%80", "%C0%AF", "%80", "%ZZ", "%4", "%", "a%20b",
  "%2e%2E", "%2e.", "%c3%a9%2f", "/x%2Fy", "%5C", "pässwörd", "%E6%96%87%E5%AD%97", "%F4%90%80%80",
]
const decodeCases = decodeInputs.map((input) => {
  try {
    return { input, expected: decodeURI(input) }
  } catch {
    return { input, expected: null }
  }
})

const base64Inputs = [
  "", "eXVraW9zaGk6Z29sZGVuLXNlY3JldC0wMDAx", "eXVraW9zaGk6Z29sZGVuLXNlY3JldC0wMDAx=", "eXVraW9zaGk6Z29sZGVu",
  "eXVraW9zaGk6Z29sZGVuLXNlY3JldC0wMDAy", "Zm9vOmJhcg==", "Zm9vOmJhcg", "Zm9vYmFy", "Zm9vOg==", "OmJhcg==", "Og==",
  "Zm9vOmJhcg==\n", " Zm9vOmJhcg==", "Zm9vOmJhcg== ", "Zm9v+mJhcg==", "Zm9vL2Jhcg==", "Zm9v_2Jhcg", "!!!!", "Zm9v%3A",
  "w6k=", "eHk6cGFzc3dvcmQ6d2l0aDpjb2xvbnM=", "dXNlcjpwYXNzd29yZA==", "dXNlcg==", "/w==", "wQ==", "eHk6w6k=",
]
const base64Cases = base64Inputs.map((input) => {
  const decoded = Base64.decodeString(input)
  if (Result.isFailure(decoded)) return { input, expected: null }
  const text = decoded.success
  const separator = text.indexOf(":")
  if (separator === -1) return { input, expected: null }
  return { input, expected: { username: text.slice(0, separator), password: text.slice(separator + 1) } }
})

out("cors.json", { origin: originCases, requestOrigin: requestOriginCases, loopback: loopbackCases, host: hostCases })
out("auth.json", {
  now: NOW,
  authorized: authorizedCases,
  session: sessionCases,
  issueSession: issueSessionCases,
  fileIssue: fileIssueCases,
  fileTicket: fileTicketCases,
})
out("request-site.json", { rejected: siteCases, decodeURI: decodeCases, credential: base64Cases })

const total =
  originCases.length + requestOriginCases.length + loopbackCases.length + hostCases.length +
  authorizedCases.length + sessionCases.length + issueSessionCases.length + fileIssueCases.length +
  fileTicketCases.length + siteCases.length + decodeCases.length + base64Cases.length
console.log(`golden cases: ${total}`)
