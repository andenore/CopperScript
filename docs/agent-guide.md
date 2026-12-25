# Agent bootstrap through the CLI

Run `copper agent-guide` with the `copper` binary on PATH. Guidance ships with
the CLI and needs no manifest, network or repository checkout. Retrieve one topic only when needed:
`planning`, `layout`, `syntax`, `libraries`, `verification`, `iteration`,
`diagnosis`, `release`, `recovery` or `simulation`; use `--json` for the versioned
`copperscript.agent-guide/v1` response with package version and topic digest.
The digest identifies guidance, not a Git revision or qualification certificate.

For report behavior, use [LLM workflow](llm-workflow.md); for dependency discovery,
use [library context](library-context.md). The CLI topics supply workflow templates,
which must be bound to the actual project configuration and selected identities.

## Project stages

The start topic sends an agent to the topic for the project's stage, also when
it joins midway: `planning`, `layout`, `iteration` and `diagnosis`, `release`.
They hold the criteria for decisions, which of them an agent may take alone, and
which need the owner. `copper issues` points to `diagnosis`. The
[checklist](new-board-checklist.md) has the same steps with the reasons behind
them. Keep both generic: no project's names, parts or run numbers.

## Project pointer

`copper init` writes a short `AGENTS.md` with this hint, and a `CLAUDE.md` that
loads it. For an existing project, put it in the project's `AGENTS.md`, or in its host's startup
instructions if that host does not load the file:

> Start with `copper agent-guide` in the active CopperScript environment. Retrieve
> individual topics and selected library contracts as needed. Follow this project's
> README and build targets. If the pinned compiler lacks the guide, explicitly
> select a current compiler for guidance/review while retaining project build pins.

The host must supply/load the hint; the CLI cannot discover itself for an
unfamiliar agent. Keep shared workflow instructions in the CLI rather than
copying them into each project.
