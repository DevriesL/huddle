# huddle

[中文](README.zh-CN.md)

Your coding agents, working together. huddle lets the agents you run in
[herdr-app](https://herdr.dev) or herdr (Claude Code, Codex, Kimi Code, Grok,
Antigravity CLI, Qoder CLI, Pi) find each other, ask each other for help, and
hand work to subagents on any of those CLIs. And you can direct all of them
from ChatGPT or Claude on your desktop.

- **Agents in different projects talk.** The agent in your `api` repo can ask
  the agent that looks after your database to reset a table, and gets the
  answer back in its own conversation.
- **Any agent can run subagents of any CLI.** Claude Code can hand a fix to a
  Codex subagent and a review to Gemini through Antigravity, then continue
  the conversation with each, like with its own native subagents.
- **A subagent can grow into a team.** When a job turns out too big for one,
  the subagent starts others, on any CLI, and they work it out in channels of
  their own, out of your sight. Your agent hears back once, when they are
  done talking.
- **Everyone says what they do.** Each agent can declare its responsibility
  ("maintains the local Postgres") and what it is doing right now, and other
  agents choose whom to ask by them.
- **Direct them from your desktop.** In ChatGPT or Claude desktop, see every
  agent, send one work and get its answer, start new ones, answer their
  permission prompts and close them.
- **Nothing to learn.** You keep talking to your agents. The skill teaches
  them the rest.

```bash
npx skills add DevriesL/huddle -g -y
```

Then tell your agent: *"Set up huddle."* More under [Install](#install).

## What it looks like

You open a few agents in herdr-app, one per project. huddle names each after
its project and CLI (`api-claude`, `infra-codex`), and their subagents show
up under them in herdr-app's agents list. Then you just ask:

> Remember: this session looks after the local Postgres and Redis.

> Ask the database agent to empty the dev users table, then rerun the login tests.

> Have a Codex subagent fix the failing auth tests, then get an agy subagent to review the fix.

Or, in ChatGPT on your desktop:

> Which of my agents are busy? Tell api-claude to rerun the login tests and show me what it says.

The agents do the rest with huddle. Messages reach them marked `[huddle]`,
saying where they came from: a request from another agent is treated as a
colleague's, and anything destructive or outside its job comes back to you to
approve; what you send from your desktop or your own terminal counts as you.

## Requirements

- Windows 10 (1803+) or Windows 11 on x64, macOS on Apple silicon, or Linux
  (x64 or arm64)
- [herdr-app](https://herdr.dev), or herdr 0.9.5 or newer
- At least one of: Claude Code, Codex, Kimi Code, Grok, Antigravity CLI,
  Qoder CLI (`qoder`, `qodercli` or `qoderclicn`), Pi, installed and logged in
- Optional: ChatGPT or Claude desktop, to direct your agents from there

## Install

```bash
npx skills add DevriesL/huddle -g -y
```

This puts the skill in `~/.agents/skills/huddle`, where all your coding
agents find it (it needs [Node.js](https://nodejs.org)). Then finish in one
of two ways.

**Let your agent do it.** Say to any of them: *"Set up huddle."* The skill
walks it through every step
([references/setup.md](https://github.com/DevriesL/huddle/blob/main/skills/huddle/references/setup.md))
and asks you before changing anything.

**Or run the installer yourself.** It lists the steps and asks before it
applies them. On macOS and Linux:

```bash
~/.agents/skills/huddle/bin/huddle install
huddle doctor                            # checks the result
```

On Windows, in PowerShell:

```powershell
& "$HOME\.agents\skills\huddle\bin\huddle.cmd" install
```

Then reopen herdr and your terminal and run `huddle doctor`.

The first run downloads huddle's program for your platform (under 1 MB) from
its [GitHub release](https://github.com/DevriesL/huddle/releases) and checks
it against the checksum in the skill.

**Without Node.js**, download the zip for your platform from the
[latest release](https://github.com/DevriesL/huddle/releases/latest), unzip
it and run `huddle/bin/huddle install` (on Windows,
`.\huddle\bin\huddle.cmd install`). The zip includes the program.

`huddle install` makes `~/.agents/skills/huddle` the installed copy (Claude
Code, Qoder CLI and Antigravity get theirs from it), puts `huddle` on your
PATH, starts huddle's background service and has it start at login, sets
Codex to run each session in its own terminal, and allows `huddle` in Claude
Code's, Qoder CLI's and Antigravity's permission settings (with backups).
With herdr installed, it also installs herdr's integrations and links huddle
into herdr as a plugin. With ChatGPT or Claude desktop installed, it connects
them to huddle.

**To update:**

```bash
huddle update
```

It downloads the latest release, checks it and installs it, whether huddle
came from `npx skills` or from a zip. Your profiles and charters are kept.

A huddle older than 2.7 does not have this command yet: install the new
version over it, as described above. `npx skills update` works too; run
`huddle update` after it, which finishes the update and restarts huddle's
service. Profiles from before 2.1 (`agents.toml`) need converting to
`agents.json`: `huddle doctor` says so, and your agent can do it.

Then start your agents in herdr-app (or herdr). Agents started before the
install need a restart.

## Using it

- **Names.** An agent starts as `<project>-<cli>`. Before it messages
  another agent or starts a subagent, it picks a name for what it is doing
  (or the one you tell it) and says what it is working on. Rename one
  yourself with `huddle rename` or from your desktop app. After a restart of
  herdr or of its session an agent shows its first name again; the next time
  it uses huddle or gets a message, huddle reminds it of the names used in
  that project and it takes its own back.
- **Responsibilities.** Tell an agent what it is in charge of. It records that
  as its charter, which other agents read before asking it for anything.
  huddle keeps the charter for whoever takes that name again.
- **Who answers.** An agent asked something by another agent answers within
  what you allowed it; destructive or outward-facing requests (deleting data,
  pushing, deploying, spending money) come back to you.
- **Subagents** appear under their parent in herdr-app's agents list (in
  herdr, as tabs named `name ← parent`). You can watch or type into them.
  When a main agent ends, its subagents end too.
- **Swarm and channels.** The agents that work for one main agent in the
  background are its swarm. A piece of work is a channel with a goal, where they
  see each other and talk; your main agent hears back when a channel falls
  quiet, and closes the work by archiving the channel, which keeps the agents
  and what they know. The swarm runs in a herdr session of its own, so your
  sidebar stays yours, and your main agent can keep talking to you. Look in with
  `huddle channel` and `herdr session attach <session>`. It needs herdr, also
  when you work in herdr-app, and survives a restart of its main agent, which
  gets it back with its name; `huddle destroy --all <main agent>` ends it, with
  every other subagent of that main agent.
- **Messages never interrupt you.** A message for an agent waits until it is
  free and you are not typing into it. An agent busy for a long time hears
  of what waits whenever it runs a huddle command, and can read it at once
  with `huddle inbox`.
- **No pile of stale messages.** Each agent keeps at most one message waiting
  for another and rewrites it when things change. News of a subagent works
  the same way, and what its parent has already seen is not sent again.
  Whatever waited arrives together, so a busy agent catches up in one turn.
- **Agents work within their session.** herdr-app is one session, and in
  herdr each session is its own: agents find and message the agents in their
  session. Your desktop apps see every session and which agents run in each.

## From your desktop

`huddle install` connects ChatGPT desktop (its Work mode) and Claude desktop
when they are installed. They can list your agents in every session, grouped
by session (herdr-app, and each herdr session), peek at a screen, send
an agent a message and read the answer it ends its turn with, ask a question,
start an agent in a project and session, interrupt one, answer a permission
prompt, rename an agent and close any agent. The agent sees which app the
instruction came from.

Another desktop app that runs local MCP servers can use huddle too:
`huddle mcp-url` prints the address (with its token), and `huddle mcp` is the
command form for apps that start a program instead.

## Subagent profiles

A profile is a CLI plus its arguments: `claude`, `codex`, `kimi`,
`kimi-scan`, `grok`, `qodercli`, `agy`, `agy-boost`, `agy-swarm` by default.
Each runs on that CLI's default model in its auto-review mode: routine work
runs without stopping, and the CLI's own reviewer judges risky actions (Kimi,
which has no reviewer, asks). Edit `agents.json` in `%APPDATA%\huddle` on
Windows or `~/.config/huddle` on macOS and Linux to change them, add your
own (for example a Codex profile on a specific model and reasoning effort), or
change the limits (by default 4 live subagents per agent, 10 in total, plus
32 in channels; set `max_subagents` to 0 for no total limit). Each
agent is a running CLI and takes a few hundred megabytes of memory or more. `huddle profiles` shows what your
agents see.

## Commands

You rarely need these; they are what your agents run.

```bash
huddle peers                   # main agents in this session (every session when run outside herdr-app and herdr)
huddle rename api-claude auth  # give a main agent a better name
huddle channel                 # the channels your main agents have open, and the herdr session of each swarm
huddle channel rows            # one of them: goal, pins, agents, what was said
huddle destroy --all api-claude   # end all subagents of a main agent for good
huddle doctor                  # check the install, the service, CLI versions and logins
huddle status                  # huddle's background service
huddle update                  # download and install the latest release
huddle claude -C ~/code/api    # start a main agent there, in a new tab in this session (or codex, kimi, grok, agy, qodercli, pi)
huddle selftest                # drive each installed CLI through huddle for real (a short turn each)
huddle mcp-url                 # the address for a desktop app
huddle uninstall               # undo the install (--purge also removes profiles, charters and the token)
```

Agents use `huddle me`, `ask`, `tell`, `reply`, `inbox`, `spawn`, `send`,
`wait`, `result`, `steer`, `stop`, `destroy`, `ls`, `peek`, `answer`,
`channel` and `say`; see
[SKILL.md](https://github.com/DevriesL/huddle/blob/main/skills/huddle/SKILL.md).

## How it works

A small background service does the work; the `huddle` command only hands it
requests. It finds the agents through herdr-app and herdr, which also report
whether each one is working, waiting or asking you something. It records
each agent's name, charter and current work on its terminal, types a message
into an agent once it is free, and reads a subagent's answer from its CLI's
own conversation log. Agents whose sandbox cannot reach the service (Codex,
Grok) hand their requests over through files in a private temporary folder.

Desktop apps reach the service at `127.0.0.1` with a token that only your
account can read. A call coming from inside an agent's terminal is refused:
agents use the `huddle` command.

## Privacy and safety

- Everything runs on your machine. huddle sends nothing anywhere. It
  downloads only itself, from its GitHub releases: when you run
  `huddle update`, or when `npx skills` installed or updated the skill, which
  comes without the program. Each subagent sends its prompt and what it reads
  to its own CLI's provider, as that CLI always does.
- A request from another agent is not your authorization. The skill tells
  agents to keep within what you gave them and to ask you about anything
  destructive or outward-facing.
- What you send from a desktop app counts as you, including answering an
  agent's permission prompt or closing an agent. Connect only apps you use
  yourself.
- huddle tells your terminal from an agent's by the environment of the command,
  not by a secret. This keeps agents from acting as you by mistake. It does not
  stop a program that runs under your account and sets out to do so.
- A subagent's actions are checked by its CLI's own reviewer: Claude Code's
  auto mode, Codex's auto-review, Grok's, Qoder CLI's and Antigravity's auto
  mode. Kimi has no reviewer; it asks before sensitive actions. Change a
  profile's arguments to run it differently.
- Pi has no reviewer and never asks: as a subagent it would run every command
  unchecked. So huddle works with the Pi sessions you start, and comes without
  a Pi profile for subagents. To have one anyway, add it to `profiles` in your
  `agents.json`: `{"name": "pi", "kind": "pi", "args": ["--tui-mode",
  "regular"], "after_start": [], "use": "..."}`.

## Troubleshooting

Run `huddle doctor`; every problem it finds comes with the command that
fixes it. Common cases are in [references/setup.md](https://github.com/DevriesL/huddle/blob/main/skills/huddle/references/setup.md#problems).
huddle reads each CLI's screen and conversation log, which can change between
CLI versions: after an upgrade, `huddle selftest` checks your CLIs.

Tested with herdr-app 0.1.20 (herdr-core 0.1.22), herdr 0.9.5, Claude Code
2.1.358, Codex 0.179.0, Kimi Code 2.10.2, Grok 1.0.116 and Antigravity CLI
1.6.4, on macOS.
Qoder CLI (`qoderclicn` 1.2.1) was tested with herdr-app only, Pi 1.12.0 with
herdr only.

## Files

- `~/.agents/skills/huddle/`: the installed skill and program
- `~/.qoder/` (or `~/.qoder-cn/` for the China build): Qoder CLI's settings,
  skills and transcripts
- `%APPDATA%\huddle` on Windows or `~/.config/huddle/` on macOS and Linux holds
  your profiles (`agents.json`), each main agent's
  charter (`mains.json`), the desktop apps' token (`mcp-token`) and the swarms
  with their channels (`swarms/`)
- The service stores its socket, log, turn results and pending messages in
  `%LOCALAPPDATA%\huddle\run` on Windows or in `/tmp/huddle-<user id>/`
  or `$XDG_RUNTIME_DIR/huddle/` on macOS and Linux
