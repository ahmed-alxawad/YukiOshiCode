# Taking OpenCode releases

YukiOshi Code is built from OpenCode's command-line product, renamed.

- `paths.json`: what is taken from a release and what is left out. A new upstream package stops
  the import until it is listed.
- `rebrand.mjs`: the renaming rules. Every decision depends only on the line, so the same line is
  renamed the same way in every release.
- `import.mjs`: applies both.

YukiOshi's own packages, docs, installers, workflows and licences are outside the listed paths and
are never touched.

## A later release

1. Fetch the tags into the OpenCode clone (`OPENCODE_CLONE`).
2. In a clean checkout: `node script/upstream/import.mjs upgrade v2.6.7 vX.Y.Z`. Both releases are
   renamed the same way and merged into `HEAD` with the old one as the base.
3. Fix conflicts. For `bun.lock` take the new release's file with `git show <printed tree>:bun.lock > bun.lock`
   and run `bun install`.
4. Run `bun install`, `bun run typecheck` and the tests, then commit.

Change a renaming rule only together with the files it affects, or the next merge reports the
difference as YukiOshi's own change.
