# YukiOshi agent image: the RECIPE only. Nothing here is built or pulled by YukiOshi.
# Read images/README.md first: what is in, what is not, and how to build it by hand.
#
# A value written as <PIN-...> is a placeholder. The guard RUN below makes the build fail while any
# placeholder is left, so an unpinned image cannot be built by accident.
#
# No vendor program is installed by default: each install is behind an INSTALL_* build argument that
# defaults to 0. Turn one on only after the user's explicit yes, with --build-arg INSTALL_CLAUDE=1.
#
# Not copied in: no project, no sign-in, no settings, no token, no socket, no host file (no COPY, no
# ADD, no RUN --mount). The forwarder that a `service` job needs is a static binary built on the
# user's side and mounted at run time.

FROM docker.io/library/node:22-slim@sha256:<PIN-DIGEST>

ARG INSTALL_CLAUDE=0
ARG CLAUDE_CODE_VERSION=<PIN-VERSION>
ARG INSTALL_CODEX=0
ARG CODEX_VERSION=<PIN-VERSION>

# Refuses to build while a version is still a placeholder.
RUN for v in "$CLAUDE_CODE_VERSION" "$CODEX_VERSION"; do case "$v" in *'<'*|*'>'*) echo "a version is still a placeholder: pin it first" >&2; exit 1;; esac; case "$v" in *[!0-9.]*|""|.*|*.|*..*) echo "a version must be digits and dots, such as 1.2.3, not $v (a --build-arg can replace a default)" >&2; exit 1;; esac; done

# Claude Code, npm package @anthropic-ai/claude-code, only when INSTALL_CLAUDE=1.
RUN if [ "$INSTALL_CLAUDE" = "1" ]; then npm install -g "@anthropic-ai/claude-code@${CLAUDE_CODE_VERSION}" && npm cache clean --force; fi

# Codex, npm package @openai/codex, only when INSTALL_CODEX=1. The package name is not verified on
# this computer: check it before turning this on.
RUN if [ "$INSTALL_CODEX" = "1" ]; then npm install -g "@openai/codex@${CODEX_VERSION}" && npm cache clean --force; fi

# Agy (Antigravity) and opencode are not in this image: their vendor install is not pinned in any
# recorded source, so no line is written for them. Jobs that need them are refused until pinned.

# The unprivileged user (uid 1000) owns only its own home folder.
RUN mkdir -p /home/agent && chown 1000:1000 /home/agent
WORKDIR /home/agent
USER 1000:1000
