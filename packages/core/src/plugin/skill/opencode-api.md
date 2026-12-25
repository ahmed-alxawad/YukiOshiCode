## [API](https://opencode.ai/docs/build/api)

YukiOshi exposes an HTTP API from its server.

Use your built-in tools first (including `tools.yukioshi.*` and other Code Mode
namespaces in `search(...)`). Only fall back to `fetch("YukiOshi:///api/...")`
for things they do not cover. It reaches this YukiOshi server,
already signed in, and uses the session's directory. The `sessionID` global
holds the calling session's ID:

```js
const session = await (await fetch(`yukioshi:///api/session/${sessionID}`)).json()
```

Read `skill://opencode/api.md` for the available endpoints, then the file it
points to for the group you need.
