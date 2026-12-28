# Agent image recipe

`agents.Containerfile` is the recipe for the image that the optional agent VM runs jobs in. It is text
only. YukiOshi does not build, pull, download or install anything from it. Building is done by hand,
after the user has said yes.

## What is in the recipe

- Base: `node:22-slim`, named by its sha256 digest. The digest is a placeholder (`<PIN-DIGEST>`). The
  base image is not present on this computer, so no digest could be read with `docker image inspect`,
  and none was taken from the network. Replace the placeholder with the digest of the tag you choose.
- Two vendor programs, each behind a build argument that defaults to off:
  - `INSTALL_CLAUDE=0` with `CLAUDE_CODE_VERSION`: npm package `@anthropic-ai/claude-code`.
  - `INSTALL_CODEX=0` with `CODEX_VERSION`: npm package `@openai/codex`. The package name is not verified
    on this computer. Check it before turning the install on.
- Each version is a placeholder (`<PIN-VERSION>`) until the user pins it. A guard step in the recipe
  fails the build while any placeholder is left.
- The image runs as user 1000 (`USER 1000:1000`). Root installs the programs, then the image drops root.
- Nothing is copied in: no `COPY`, no `ADD`, no `ENV`, no `RUN --mount`. No project, no sign-in, no
  settings, no token, no socket and no host file is in the image. The agent's folders are mounted when
  a job runs, not in the image.

## What is not in the recipe

- Antigravity (`agy`) and opencode. Their vendor install is not pinned in any recorded source, so no
  line is written for them. Jobs that need them are refused until a recipe is pinned.
- The relay forwarder. It is a static (musl) binary that the user's side builds, and the backend mounts
  it at run time. The image does not build it.
- Sign-in inside the container. This is an owner question (see `backend-vm.md`, sign-in options). The
  recipe does not decide it.

## Build by hand (after the user's yes)

1. Replace `<PIN-DIGEST>` in the `FROM` line with the digest of the base image you chose.
2. Choose the versions and the programs. Build with the switches and versions as build arguments, in an
   empty folder that holds only the Containerfile:

       podman build -f agents.Containerfile \
         --build-arg INSTALL_CLAUDE=1 --build-arg CLAUDE_CODE_VERSION=<version> \
         -t yukioshi-agents:<tag> .

   The same works with `docker build`. Any version still written as `<PIN-VERSION>` makes the build fail.
3. Start the backend with `--agent-vm podman --vm-image yukioshi-agents:<tag>` (or `docker`).

## Checks

The checks read the file as text and run in the crate's tests, with no engine and no network:

    # from wt-agents/crates, with the shared cargo wrapper of the reports folder
    bash <reports/backend-2026-12>/verify/cargo.sh test -p yukioshi-agent-vm --test agents_image

They fail on: an unpinned or non-numeric version; a vendor install that is on by default; an install
that is not behind its switch; a placeholder with no guard; `COPY` or `ADD` (including a URL); a secret
word (token, password, `.npmrc`, `.ssh`, `.claude`, and similar); a `RUN` that mounts a host file, downloads,
or builds Rust; a base without a digest; and a last `USER` that is missing, root, or uid 0. Each check
has a test that changes a copy of the file in memory and expects the check to fail.
