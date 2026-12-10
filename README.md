<p align="center">
  <img src="docs/banner.png" alt="Octo" width="520">
</p>

<p align="center">
  <b>Orchestrate multiple AI agents across multiple projects from a single terminal.</b><br>
  Claude Code, Codex, Kilo, OpenCode, Antigravity, Grok, Qwen Code, Kimi Code, Pi, Cursor, Kiro and plain terminals side by side, organized into sessions.<br>
  A single native binary with no runtime, for Windows, Linux and macOS.
</p>

<p align="center">
  <a href="https://github.com/lucasmarujo/octo/actions/workflows/ci.yml"><img alt="CI" src="https://img.shields.io/github/actions/workflow/status/lucasmarujo/octo/ci.yml?branch=main&style=flat-square&label=CI"></a>
  <a href="https://github.com/lucasmarujo/octo/releases/latest"><img alt="Download" src="https://img.shields.io/badge/download-latest-fe5d87?style=flat-square"></a>
  <img alt="Windows · Linux · macOS" src="https://img.shields.io/badge/Windows%20%C2%B7%20Linux%20%C2%B7%20macOS-1f1d29?style=flat-square">
  <img alt="Claude Code · Codex · +6 agents" src="https://img.shields.io/badge/Claude%20Code%20%C2%B7%20Codex%20%C2%B7%20%2B6%20agents-1f1d29?style=flat-square">
  <img alt="Rust 1.88+" src="https://img.shields.io/badge/Rust-1.88%2B-1f1d29?style=flat-square&logo=rust">
</p>

<p align="center">
  <a href="#installation">Installation</a> ·
  <a href="#getting-started">Getting started</a> ·
  <a href="#keys">Keys</a> ·
  <a href="#command-line">Command line</a> ·
  <a href="#configuration">Configuration</a> ·
  <a href="#security">Security</a>
</p>

<p align="center">
  <b>English</b> · <a href="README.pt-BR.md">Português (Brasil)</a>
</p>

## Octo, the desktop app

**Octo, by OctoAI**, is the desktop app that grew out of orkai: the same agents, sessions and phone pairing in
one window, with a board of who needs you, who is working and who is done. Octo updates itself, and closing it
never stops an agent. Download it from the
[newest release](https://github.com/lucasmarujo/octo/releases/latest):

| System | Download |
| --- | --- |
| Windows 10 and 11 x64 (installer) | `Octo-setup.exe` |
| Windows 10 and 11 x64 (no install) | `Octo.exe` |
| macOS 11+ (Apple Silicon and Intel) | `Octo-macos.zip` |
| Linux x64 (WebKitGTK 4.1) | `Octo-linux-x86_64` |

`Octo-setup.exe` installs Octo for your user in `%LOCALAPPDATA%\Programs\Octo`, without admin rights, with a
Start menu shortcut; running it again upgrades Octo in place, even while it's open, and Settings › Apps
uninstalls it. Neither file is code signed yet (see [Code signing policy](#code-signing-policy)), so SmartScreen
may show "Windows protected your PC": click **More info** › **Run anyway**. On macOS, unzip the file and drag
Octo to Applications: it's signed with a Developer ID and notarized by Apple, so it opens like any other app.

The orkai CLI described below is legacy: the releases no longer carry it, so it only installs
[from source](#installation) and no longer updates itself. New features land in Octo.

## Octo in 60 seconds

https://github.com/user-attachments/assets/1e8cbd53-b2b6-4318-97d8-74d33790c49c

<p align="center">
  <img src="docs/overview.png" alt="orkai overview: sessions in the sidebar, counters and usage at the top, agents grouped by project">
  <br>
  <sub>The overview: sessions in the sidebar, counters and plan usage at the top, and every agent live, grouped by project.</sub>
</p>

## Highlights

- **Every agent on one screen.** Claude Code, Codex, Kilo, OpenCode, Antigravity, Grok, Qwen Code, Kimi
  Code, Pi, Cursor, Kiro and terminals grouped by folder, with status, time, type, a line saying what each one is doing and the
  subagents that Claude Code and Codex spawn.
- **Exact status, instantly.** Hooks, plugins and each agent's own protocols tell when it is working,
  waiting for you or done, without relying on the screen text (see
  [Supported agents](#supported-agents)).
- **You know when you're needed.** Bell, terminal notification, window title and `alt+n` to jump straight
  to the agent that is waiting; or send the alert to your phone.
- **One worktree per agent.** Several agents in the same repository, each on its own branch, with `/diff` and
  `/merge` without leaving orkai.
- **Plan usage in plain sight.** 5-hour, weekly and monthly windows (or the balance) of every agent you're
  logged into, with a countdown to the reset; agents without a login don't show up.
- **Nothing gets lost.** Closing, crashing or updating the interface takes down no agent; after a reboot,
  `ctrl+r` resumes every conversation where it left off.
- **Skills in `/`, from any agent.** Each agent's skills show up in the autocomplete and start an agent
  already invoking the skill, and every agent can use the skills of the others: a Claude Code skill in Codex,
  a Codex one in Antigravity.
- **orkai on your phone, from anywhere.** `ctrl+p` shows a QR code; the phone opens the overview, each
  agent's terminal and creates new agents, end-to-end encrypted (see
  [orkai on your phone](#orkai-on-your-phone-pwa)).
- **A single binary that updates itself.** Every new build is checked by size and SHA-256 before it
  replaces the executable.

## Supported agents

| `who` | Agent | Program | Exact status | Usage in overview | Resume after reboot |
| --- | --- | --- | --- | --- | --- |
| `claude` | Claude Code | `claude` | hooks (`--settings`) | 5h and weekly | `--resume <id>` |
| `codex` | Codex | `codex` | `notify` | 5h and weekly | `codex resume <id>` |
| `kilo` | Kilo CLI | `kilo` | event plugin | balance (`funds`) and Kilo Pass | `--session <id>` |
| `opencode` | OpenCode | `opencode` | event plugin | OpenCode Go (5h and weekly) | `--session <id>` |
| `agy` | Antigravity CLI (successor to Gemini CLI) | `agy` | OSC 7501 | 5h and weekly | `--conversation=<id>` |
| `grok` | Grok Build | `grok` | window title | weekly or monthly | `--resume=<id>` |
| `qwen` | Qwen Code | `qwen` | hooks (system defaults) | no usage API | `--resume <id>` |
| `kimi` | Kimi Code | `kimi` | screen | 5h, weekly or monthly | `--session <id>` |
| `pi` | Pi | `pi` | OSC 7501 | no usage API | `--session-id <id>` |
| `cursor` | Cursor CLI | `cursor-agent` | screen and window title | no usage API | `--resume <id>` |
| `kiro` | Kiro CLI | `kiro-cli` | screen | no usage API | `chat --resume` (latest chat of the folder) |
| `terminal` | PowerShell, bash… | `shell` | output activity | — | reruns the command |

- **Launch.** The task goes into the agent as soon as it is ready. In OpenCode and Kilo it goes through
  `--prompt`, which they send themselves once they finish loading; in the others, orkai types the task and
  presses `enter`. Claude Code, Grok, Qwen Code and Pi start with a session id chosen by orkai. For the
  others, orkai finds the session when it is time to resume: through the `session list` of OpenCode/Kilo, the
  `session_index.jsonl` of Kimi Code (`~/.kimi-code`), the `last_conversations.json` of Antigravity or the
  chats Cursor keeps for the folder (`~/.cursor/chats`). In
  each case, it is the session of that folder created after the agent and not already used by any other agent.
- **Exact status.** On top of reading the screen, which applies to all of them:
  - OpenCode and Kilo load an orkai plugin (`OPENCODE_CONFIG_CONTENT`/`KILO_CONFIG_CONTENT`, only in
    that process) that reports when the session is working, asks for permission or asks a question, and when it
    goes idle;
  - Qwen Code gets hooks in the Claude Code format through a system defaults file of the agent's own
    (`QWEN_CODE_SYSTEM_DEFAULTS_PATH`), which adds to its hooks;
  - Antigravity is started with `AGY_CLI_OSC7501=on` and Pi with `PI_PROGRAM_STATUS=1`, and both report
    working, blocked and done through the OSC 7501 protocol;
  - Grok Build shows its status in the window title (spinner and `⚠ Action Required`), and so does Qwen Code
    (`◐` and `✳`).

  orkai doesn't touch any of your config files. If you already set one of these variables, it doesn't
  replace it. Grok Build, Kimi Code and Cursor only accept hooks in the user's global config, so they rely on
  reading the screen and the title. Cursor shows its status in the title only after you turn on
  `/status-indicators` in it; a Cursor that is not signed in counts as waiting for you, and the task is typed
  after you sign in.
- **Skills in `/`.** Each agent suggests the skills and commands from the folders it reads itself, and also
  the ones of the other agents (see [below](#agent-skills-skill)).

## Installation

The orkai CLI no longer ships in the releases, which carry only [Octo](#octo-the-desktop-app). To use it, build
it from source with Rust 1.88+ (goes to `~/.cargo/bin`):

```sh
git clone https://github.com/lucasmarujo/octo.git
cd octo
cargo install --path .
```

Local builds show up as `dev` and don't update themselves.

> [!IMPORTANT]
> To use an AI agent, its program must be on the `PATH`: `claude`, `codex`, `kilo`, `opencode`,
> `agy`, `grok`, `qwen`, `kimi`, `pi`, `cursor-agent` or `kiro-cli` (or point to its path in [Configuration](#configuration)).

## Getting started

1. Open orkai in any terminal: `orkai`.
2. Pick the project folder with `ctrl+l` (or `/where <folder>`).
3. Pick who runs it with `tab`: one of the installed agents (claude, codex, opencode…) or terminal; `/who <name>`
   picks one directly.
4. Type the task in "write a task" and press `enter`: the agent starts already working on it.
5. `enter` (or a click) opens the agent in a tab; `ctrl+]` goes back to the overview.

You can quit whenever you want (`ctrl+q`): the agents keep running and orkai reconnects to all of them when you open it again.

## The interface

| Area | What it shows |
| --- | --- |
| Sidebar | machine, sessions with the number of active agents in each one, `+ new session` |
| Top | the little pixel-art man, the session's `agents`, `working`, `paused` and `done` counters and, on the right, the usage of the agents you're logged into (see [below](#plan-usage)) |
| List | agents grouped by folder (with the count of each one), the folder and the agent you used last on top: number, status, name, time in the current status, lifetime, type (`claude`, `codex`, `kilo`, `opencode`, `agy`, `grok`, `qwen`, `kimi`, `pi`, `terminal`) and a line saying what the agent is doing; right below each agent, the subagents it spawned that are still running (`↳`, type, how long ago, description and the tool in use) |
| Footer | `write a task`, `pc`, `who`, `worktree`, `bypass` and `where` to launch new agents |

### States

| Symbol | State |
| :---: | --- |
| `⠋` | working |
| `‖` | in yellow, waiting for your answer (approval, question or choice inside the agent) |
| `✔` | done (not seen yet) |
| `●` | idle |
| `$` | terminal |
| `↻` | interrupted (crash/reboot) |
| `✗` | ended |

A terminal where you run an agent (`claude`, `codex`, `kilo`, `opencode`, `agy`, `grok`, `qwen`, `kimi`
or `pi`) becomes that agent on its own: within 2 seconds the overview shows its type, status
(working, waiting for you, done), subagents and counters just like an agent launched by
orkai. When you exit the agent, it goes back to being a `terminal`. Qwen Code runs on Node and is recognized by
its session registry (`~/.qwen/sessions`), like Claude Code.

### Exact status from hooks

When it launches Claude Code (2.1.78 or newer), orkai passes a `--settings` with async hooks, which don't
slow the agent down. They tell orkai when you send a task, when the agent uses a tool, asks for
permission or asks a question, and when the turn ends. So the status changes instantly, without relying on the
screen text; for example, a final answer that ends with "Would you like to…?" no longer turns into `‖`. In Codex,
orkai uses `notify` to know when the turn ends. The other agents are in
[Supported agents](#supported-agents).

- The hooks add to yours (user, project and plugins) without replacing them. If you already pass
  `--settings` in `claude_args`, or already have a `notify` in the Codex `config.toml`, orkai leaves it alone.
- Each hook only writes the event type and the time to a file inside the agent's folder; the prompt, the commands and
  the answers are never written to disk.
- Reading the screen stays as a fallback: for agents started before this version, older versions of
  Claude Code, interruptions with `esc`, dialogs without a hook (like the one to trust the folder) and, on Windows,
  when there is no Git Bash (Claude Code hooks run in it).

### Alerts

When an agent you're not looking at starts waiting for you (`‖`) or finishes (`✔`):

- the orkai chime plays, in two tones: falling when an agent is waiting for you, rising when it finishes, with
  the timbre of the bell from the launch video, synthesized by orkai itself (on Windows by the system, on macOS by
  `afplay` and on Linux by `paplay`, `pw-play` or `aplay`). Over SSH, or without any of these players, the terminal
  rings the default bell (in Windows Terminal, the taskbar flashes);
- the terminal gets a desktop notification (OSC 9, shown by iTerm2, WezTerm, Ghostty, kitty
  and others);
- the footer shows `<agent> is waiting for you · alt+n opens it`;
- the window title shows how many are waiting and how many are done, across all sessions
  (`‖2 ✔1 · Orkai`), visible in the taskbar even with orkai in the background.

`alt+n` (in the overview or inside any tab) opens the agent that has been waiting the longest; the ones that
are done come next. Inside a tab, the bottom bar shows how many others need you.
Opening the agent marks it as seen. The same agent doesn't chime again for the same reason within 15 s.

To get the alert somewhere else (phone, native system notification), set
`notify_command` (see [Configuration](#configuration)). The command runs on every alert, without a shell, with
these environment variables: `ORKAI_MESSAGE`, `ORKAI_AGENT_ID`, `ORKAI_AGENT_NAME`, `ORKAI_AGENT_KIND`,
`ORKAI_AGENT_STATE` (`paused` or `done`), `ORKAI_SESSION`, `ORKAI_AGENT_CWD` and `ORKAI_AGENT_ACTIVITY`
(the line saying what the agent is doing). It is killed if it runs longer than 30 s.

### Plan usage

To the right of the counters, the overview shows the usage **only of the agents you're logged into**, whether
you're using the agent right now or not; agents without a login don't show up, to keep the screen clean. Each one
gets two lines: the 5-hour window (`5h`) and the weekly one (`week`), or the monthly one (`month`) when the plan has
no week, or the balance (`funds`). Each window has a bar (green, yellow from 70%, red from 90%) and the
countdown to the reset. Up to three agents fit in a column next to the little man; with more, they
split into columns, and only on a narrow screen does the top grow. The values are fetched every 2 minutes, in
the background, with the login the agent itself already keeps on the machine:

- **Claude Code**: `~/.claude/.credentials.json` (or `CLAUDE_CONFIG_DIR`; on macOS, the Keychain);
- **Codex**: `~/.codex/auth.json` (or `CODEX_HOME`), with a ChatGPT login;
- **Kilo CLI**: the Kilo account in `~/.local/share/kilo/auth.json`, with the balance in dollars and the Kilo Pass of the month;
- **OpenCode**: the OpenCode Go key in `~/.local/share/opencode/auth.json` (5h, week and month). Only the Zen key
  shows up as `api key · no plan limits`; other OpenCode providers don't count;
- **Antigravity**: `agy -p /usage --output-format json`, the query `agy` itself makes without spending
  quota (its login lives in the system vault and orkai doesn't read it);
- **Grok Build**: `~/.grok/auth.json` (or `GROK_HOME`/`GROK_AUTH_PATH`), with the weekly or monthly period of the
  subscription;
- **Kimi Code**: `~/.kimi-code/credentials` (or `KIMI_CODE_HOME`), on the endpoint from its `config.toml`.

Qwen Code has no usage API (the free OAuth plan ended in April 2026, and the Coding Plan only
shows usage in the Alibaba Cloud console), so it doesn't show up at the top.

With an expired login it shows `login expired` (opening the agent renews it); if the query fails, the last value
stays on screen with `unavailable`.

## Keys

**Tasks and launching**

| Key | Action |
| --- | --- |
| type + `enter` | starts an agent with the typed task |
| `!command` + `enter` | runs the command in a new terminal, without changing `who` (e.g. `!npm run dev`) |
| `shift+enter` (or `alt+enter`) | line break in the task, without sending; pasting text with several lines also keeps the line breaks |
| `ctrl+↑` (and `ctrl+↓`) | recalls the tasks you already sent in this session; the history is forgotten when orkai closes |
| `tab` / `shift+tab` | picks who runs it among the installed agents and the terminal; `/who <name>` picks any of them |
| `/where <folder>` or `ctrl+l` | picks the session folder (see [below](#choosing-the-folder-where)); clicking a project name does too |
| `ctrl+t` | turns its own worktree on/off for the next agents (see [below](#one-worktree-per-agent-ctrlt)) |
| `/bypass` | turns the permission bypass mode on/off for the next agents (see [below](#bypass-mode-bypass)) |
| `/` | commands (`tab` completes the name): `/where`, `/cd`, `/who`, `/session`, `/new-session`, `/rename-session`, `/delete-session`, `/rename`, `/kill`, `/restart`, `/recover`, `/open`, `/worktree`, `/bypass`, `/diff`, `/merge`, `/cross-review`, `/tests`, `/trust`, `/race`, `/compare`, `/pick`, `/help`, `/quit`, plus the skills of the current `who` and of the other agents (see [below](#agent-skills-skill)) |

**Agents**

| Key | Action |
| --- | --- |
| `↑` `↓` / mouse | selects; `enter` or a click opens the agent in a tab |
| `ctrl+]` | leaves the agent's tab and goes back to the overview |
| `shift+pgup` / mouse wheel | agent history |
| drag · `ctrl`+click | in an agent that doesn't use the mouse: selects and copies its text · opens the web link under the pointer |
| `alt+1..9` | jumps to an open tab |
| `alt+n` | opens the next agent waiting for you (or that is done), from any screen |
| `ctrl+e` / `f2` | renames the agent |
| `delete` | stops and removes the selected agent (with empty text), after confirming in the popup |
| `ctrl+x` | stops a running agent / removes an ended one (also asks for confirmation in the popup) |
| `ctrl+r` | recovers the interrupted agents of the session |
| `ctrl+p` · `/pwa` | turns on the orkai PWA and shows the QR code to pair your phone (`/pwa off` turns it off, `/pwa new` changes the code) |

**Sessions and general**

| Key | Action |
| --- | --- |
| `ctrl+n` · `alt+↑↓` | new session · switch session |
| `f1` (or `?` with empty text) | shows/hides help |
| `ctrl+c` / `ctrl+q` | quits orkai; the agents keep running |

Inside an agent's tab every key goes to it (Claude Code, OpenCode, PowerShell, bash…),
including `esc`, arrows, paste and the mouse when the program uses the mouse. When it doesn't (a shell,
Codex, Claude Code's classic screen), orkai does what the terminal would: dragging selects the text and
copies it when you let go (`ctrl+c` copies it again instead of interrupting the agent), and `ctrl`+click
opens a link, including the ones shown only by their title.

## Choosing the folder (`/where`)

Type `/where ` (or `/cd `) in "write a task". The line below shows, live, the folders
of where you are (current `where`) and filters them as you type. Relative paths start
from the current `where`; `~` is your user folder.

- `tab` with a single possible folder enters it and lists its subfolders right away;
- `tab` with several completes the common prefix and, pressed again, cycles through the options
  (`shift+tab` goes back);
- `enter` sets the folder. Each session remembers its own: when you switch sessions, `where` goes back to
  that session's folder.

`ctrl+l` (or clicking `where`) opens the same picker already filled in with the current folder.

## One worktree per agent (`ctrl+t`)

With `worktree on` in the footer (`ctrl+t`, `/worktree` or a click), each new AI agent starts in its own
[git worktree](https://git-scm.com/docs/git-worktree), on an `orkai/<agent-name>` branch created from
the latest commit of the `where` folder. That way several agents work on the same repository without stepping on
each other, and your checkout stays intact. Terminals (`!command`) keep running straight in the folder.

- The worktree lives in `orkai home`/`worktrees/<agent number>`, in the same repository subfolder you were
  in. Uncommitted changes and files outside git (like `.env`) don't go into it. The agent may
  ask whether you trust the new folder.
- In the list, the agent stays in the project group and shows `⎇ 4 files +12 −3`: what changed since it
  started, counting commits, edits and new files (updated every 10 s). Inside the tab, the bar
  shows the branch.
- When two agents of the session change the same file of a repository, each one shows `⚠ #<other agent>`
  next to its changes and orkai warns you once (`docker-install and physics-merge both change src/app.rs`),
  before the second merge turns into a conflict. `/diff` lists the files they share.
- `/diff` shows the changes of the selected agent, including new files (`esc` closes, arrows and
  `pgup`/`pgdn` scroll).
- `/merge` (with the agent stopped or done) commits whatever is pending on its branch and merges it into the
  current branch of the repository. If there is a conflict, the merge is undone, the repository stays as it was and
  orkai tells you the command to resolve it by hand. After the merge, the count starts over from zero.
- `/cross-review` starts another agent in the selected agent's worktree to review its work: it gets the branch
  and the commit to compare against, lists bugs, risks and missing tests, and is told not to change any file. By
  default it is an installed agent other than the one that did the work (codex reviews claude, claude reviews
  codex); `/cross-review <agent>` picks one. It shows up in the same project group, as `review-<name>`.
- Deleting the agent (`delete` or `ctrl+x`) also deletes the worktree and the `orkai/…` branch; the popup warns you first.
- On the command line: `orkai new --worktree …`; `orkai rm` also deletes the worktree.

## Race agents on one task (`/race`)

`/race claude,codex,opencode fix the login redirect` hands the same task to 2 to 4 agents (a kind can repeat),
each in its own worktree and branch of the `where` repository, so you keep the best result:

- `/compare`, with one of them selected, shows each agent of the race with its state, its tests (see
  [Project settings](#project-settings-orkaijson)) and the files it changed, with their `+`/`−`;
- `/pick` merges the selected agent like `/merge` and then deletes the other agents of the race with their
  worktrees and branches; the popup says how many go, and if the merge conflicts nothing is deleted.

The agents are named after their kind and the task (`claude-fix-login`, `codex-fix-login`…), sit in the
project's group like any other worktree agent, and the conflict radar (`⚠`) shows where they touch the same
files.

## Project settings (`.orkai.json`)

A `.orkai.json` at the root of a repository tells orkai two things about the agents that work on it in
worktrees:

```json
{
  "copy": [".env", "config/local.toml"],
  "test": "cargo test"
}
```

- **`copy`**: files copied from your checkout into each new worktree, like a `.env` that git doesn't bring
  along. Only files that git ignores are copied, so they never show up in the changes or in a `/merge`; paths
  outside the repository are refused.
- **`test`**: a command orkai runs in the agent's worktree each time the agent finishes a turn (with `cmd` on
  Windows and `sh` elsewhere, for up to 30 minutes; a new turn replaces a run still going). The list shows
  `⠋ test` while it runs, then `✓ test` or `✗ test`; a failure shows up in the footer, `/tests` shows the
  output of the last run and `/merge` warns when it failed. The command has to finish on its own, without a
  watch mode.

Because `test` runs a command that came with the repository, orkai only runs it after you trust that exact
file: `/trust` (for the repository of the selected agent or of `where`) shows the command and asks first, and
`orkai trust` does the same from the command line. Any change to `.orkai.json` needs a new `/trust`; until
then the list shows `? test`. The trust is saved in `trusted.json`, in the data folder. The agent's holder runs
the tests, so they run even with orkai closed, and only once with several orkai windows open.

## Bypass mode (`/bypass`)

With `bypass on` in the footer (`/bypass`, `/bypass on|off` or a click), each new AI agent starts already in the
agent's own full permission bypass mode: it runs tools, commands and edits without asking for
approval. Only use it in folders and on machines where you trust that. Terminals (`!command`) don't change.

| Agent | Flag added |
| --- | --- |
| Claude Code | `--dangerously-skip-permissions` |
| Codex | `--dangerously-bypass-approvals-and-sandbox` (also without a sandbox) |
| Kilo CLI | `--auto`, with `KILO_NO_DAEMON=1` (with a daemon running, Kilo ignores `--auto`) |
| OpenCode | `--auto` |
| Antigravity | `--dangerously-skip-permissions` |
| Grok Build | `--always-approve` |
| Qwen Code | `--yolo` |
| Kimi Code | `--auto` (Kimi's `--yolo` still asks on risky actions) |
| Pi | `--approve` (Pi never asks before a tool call; this trusts the folder's `.pi` settings and extensions) |
| Cursor | `--force` (Cursor runs every command it was not told to deny) |
| Kiro | `--trust-all-tools` (Kiro runs every tool without asking; the folder trust screen is still yours to answer) |

- The mode is saved with the agent: `ctrl+r`, `/restart` and `orkai recover` resume the conversation still bypassed.
- If the agent args in `config.json` already pick a permission mode (like `-a on-request` in Codex or
  `--approval-mode` in Qwen Code), orkai doesn't add the flag, because the agent would refuse both together.
- The first time, Claude Code asks you to accept bypass mode; the task is only typed after that. Each
  agent's "trust this folder" screens still show up.

## Attach files to a task

In Octo, the paperclip in the task box opens the file dialog, and files dropped on the window are attached too.
Any kind of file works, up to 20 per task. Octo doesn't copy them: the agent gets the task followed by the full
path of each file and reads them from where they are, so a file you delete before the agent opens it is gone
for the agent too. A terminal takes no files, and the files go with one task only.

An agent that is already running takes files the way it does in any terminal: drop them on its terminal and
Octo types their paths, and paste a copied image with `ctrl+v` and Octo saves it and types the path of the
saved file. Pasted images stay in the `pasted` folder of Octo's data for a week.

## Agent skills (`/skill`)

With an AI agent in `who`, `/` also suggests the skills and commands that agent has, read from
disk and updated on their own (install a skill and it shows up within seconds). The project folders go from
the `where` folder up to the repository root:

- **Claude Code**: `~/.claude/skills`, `~/.claude/commands`, `.claude/skills` and `.claude/commands`, and the
  skills of enabled plugins (`/plugin:skill`);
- **Codex**: `.agents/skills`, `~/.agents/skills` and `~/.codex/skills` (including the system skills);
- **OpenCode** and **Kilo CLI**: `skill(s)` and `command(s)` from `~/.config/opencode` (or `~/.config/kilo`),
  `~/.opencode` (`~/.kilo`) and `.opencode` (`.kilo`, `.kilocode`), plus `.claude/skills` and
  `.agents/skills`; commands in subfolders become `/folder/command`;
- **Antigravity**: `~/.gemini/antigravity-cli/skills` and `.agents/skills` (or the older `.agent/skills`);
- **Grok Build**: `skills` and `commands` from `~/.grok`, `.grok`, `.agents`, `.claude` and `.cursor`;
- **Qwen Code**: `~/.qwen/skills`, `~/.qwen/commands`, `.qwen/skills`, `.qwen/commands` and `.agents/skills`;
- **Kimi Code**: `~/.kimi-code/skills`, `.kimi-code/skills` and `.agents/skills`;
- **Pi**: `~/.pi/agent/skills`, `~/.agents/skills`, `.pi/skills` and `.agents/skills`;
- **Cursor**: `~/.cursor/skills`, `~/.agents/skills`, `.cursor/skills` and `.agents/skills`.

`tab` completes (or extends the common prefix), and `/skill arguments` + `enter` starts an agent already
invoking the skill. In Codex orkai sends it in its format (`$skill arguments`) and in Kimi Code and Pi as
`/skill:skill arguments`. orkai's own commands take precedence when the name is the same.

### Skills from other agents

`/` also suggests the skills and commands of every other agent, in the color of the agent they come from, so
a Claude Code skill works in Codex, a Codex one in Antigravity, and so on. orkai starts the `who` agent telling
it to read the skill's file (its `SKILL.md`, or the command's `.md`) and follow it, with the arguments you
typed. Nothing is copied or installed, and no agent's folders or settings change. The path goes with `/` on
every system, and the files the skill mentions are read from its folder.

When `who` has a skill with the same name, its own wins; among the other agents, the first in the order of the
[table](#supported-agents) wins. A skill outside the project may make the agent ask before reading it, like
any other file of yours.

## Command line

```text
orkai ls [-s session] [--json]   lists agents with their live status
orkai new -k <agent> -C <folder> [--worktree] <task...>   (claude, codex, kilo, opencode, agy, grok, qwen, kimi, pi, cursor, kiro, terminal)
orkai send <id> <text...>        types into the agent and presses enter
octo agent pr-comments <id> [--json]   asks the PR agent to address review comments, test and push
orkai wait <id> [--timeout s]    waits until the agent finishes its turn, needs you or ends
orkai attach <id>                uses the current terminal straight in the agent (ctrl+] detaches)
orkai logs <id> [-n lines]       recorded transcript of the agent
orkai kill <id> · orkai rm <id>
orkai recover [-s session]       relaunches interrupted agents, resuming the conversation
orkai sessions · orkai home
orkai trust [-C folder]          lets agents in the repository's worktrees run its .orkai.json test
orkai update                     downloads and installs the newest build
orkai spend [--today|--days N|--from D --to D|--all] [--json]   what the agents spent, priced at API rates
orkai bot list|show <id>         the bots (agents with memory that run by hand or on a schedule), with their history
orkai bot add <name> -C <folder> -i <text> [--daily HH:MM|--weekdays mon,fri --at HH:MM|--every H] [--autonomy folder|ask|full] [--cap USD]   creates a bot
orkai bot edit <id> [flags]      changes only what is given · orkai bot rm <id> deletes it with its memory
orkai bot run|pause|resume <id>  runs it now · stops its schedules · lets it run again (also after its daily cap)
orkai bot approve|deny <id>      answers a bot that waits for permission (autonomy ask)
orkai bot chat <id> <message>    talks to a bot: prints its reply (it keeps its memory, autonomy, cap and the same agent session)
orkai bot chat <id> --history [--limit N]|--clear   reads or forgets the conversation
orkai bot avatar <id> [--seed S] [--color #hex|--no-color] [--style flat|plush]   changes the mascot of a bot
orkai group add <name> -b <bot ids> [--lead <id>] [-i text]   groups bots · orkai group list|show|edit|rm|archive|restore <id>
orkai group say <id> <message>   `@name` sends to one bot, `@everyone` (or `@todos`) to all; with no mention the lead picks who answers and a coordinator line shows the choice
orkai group history <id> [--limit N] · orkai group clear <id>   reads or forgets the conversation (2 bots work at once, up to 8 hand-offs per request)
orkai mcp                        serves orkai to an agent over MCP (see below)
orkai serve                      runs the server until stopped, with no desktop (see Run Octo on a server)
orkai pwa [--tunnel cloudflare|tailscale]   turns on the orkai PWA and prints the QR code
orkai pwa --stop · orkai pwa --new-code     turns it off · forgets the paired phones
```

With `--json` a command prints one JSON document and exits 0, or exits non-zero with either `{"error": "..."}` (it could
not run) or the array of replies that holds a warning or error notice (it ran and was refused).

The pull request menu also offers **Send review comments to the agent**. This fetches unresolved, current
review threads and review summaries only when requested, then sends one task through the agent's message
queue. A busy agent gets it after its turn. Bot presentation is stripped, long threads keep the first comment
and last two replies, and size limits are reported in the task. An identical queued task is not added twice; repeated immediate deliveries are suppressed for 30 seconds.
The backend requires an open PR and ignores approved or dismissed review summaries. Threads and reviews are
paginated, and each thread keeps its root and two most recent replies. If the fetch exceeds its page or time
budget, no partial task is sent. Review text is enclosed as untrusted data, with instructions to ignore requests
for actions outside the review scope.
The action only reads GitHub; it asks the agent to fix the code, run tests and push to the same branch without
publishing, resolving or replying to reviews on GitHub.

### Running a command on another Octo (`--device`)

Any command that works on agents, sessions, routines, bots, profiles, views, the trash, search or folders takes
`--device <name or id>` and runs on that device instead of this computer: another computer's Octo added by link or a
Linux server added over ssh (see `octo device list`). It uses the same encrypted link as the Devices screen and prints
the reply exactly like a local run, including `--json` and the exit code. An offline device fails after 5 seconds; give
`--wait SECONDS` before the command to wait longer.

```text
octo --device build-01 state --json
octo --device build-01 start -k claude -C /srv/app "fix the failing test"
octo --device build-01 send 3 "go on"
octo --device build-01 attach 3
```

Folders are written as they are on the device (`/path`, `~/path` or `C:\path`). `settings`, `agents`, `defender`,
`commit`, `device`, and `ls`, `new`, `wait`, `kill`, `rm`, `recover`, `logs`, `home`, `trust`, `update`, `pwa`,
`serve` and `mcp` cannot run on a device yet and say so. A server that asks for its ssh password needs `octo device unlock` first.

## Run Octo on a server

One line installs the Octo CLI on a Linux server (x86_64 or aarch64) and keeps Octo running 24/7 there, so routines,
queues and agents carry on with no desktop open:

```sh
curl -fsSL https://octo.marujo.dev/install.sh | sh
```

The script downloads the latest release, checks its SHA-256 against the published `SHA256SUMS` (it installs nothing if
they differ), puts `octo` in `~/.local/bin` (`/usr/local/bin` as root) and, on systemd, sets up a service that runs
`octo serve` and restarts it on failure (a user service kept alive after logout with `loginctl enable-linger`, or a
system service as root). Without systemd it installs the program and prints how to run `octo serve` in the background.
`--no-service` installs only the program and `OCTO_VERSION=<version>` pins one; the server needs Octo 0.2.63 or newer and
the script refuses older versions. A Mac uses the Octo app instead.

- **Pair the phone:** on the server, run `octo pwa` and scan the QR code.
- **Pair a desktop:** in the Octo app (or any `octo`), run `octo device add-server <address> --user <user>`; Octo reaches
  the server over ssh and installs its own copy there. A server that already shows a pairing link can also be added
  with `echo '<link>' | octo device add --link-stdin` (the link holds the pairing key, so keep it off the command line;
  `octo device add <link>` also works).
- **Several servers:** add each one and drive any of them from your computer with `--device`:

```sh
octo device add-server vps-1.example.com --user deploy
octo device add-server vps-2.example.com --user deploy
octo device list
octo --device vps-1 start -k claude -C /srv/app "fix the failing test"
octo --device vps-2 state --json
```

- **Upgrade:** run the same line again; it replaces the program and restarts the service.
- **Uninstall:** `curl -fsSL https://octo.marujo.dev/install.sh | sh -s -- --uninstall` removes the service and the
  program and keeps your data in `~/.local/share/Octo` (`$XDG_DATA_HOME/Octo` when that is set).

## Agents that start agents (`orkai mcp`)

`orkai mcp` serves orkai to an agent over [MCP](https://modelcontextprotocol.io), so one agent can lead:
hand parts of the work to other agents, of any kind, and follow them.

| Tool | What it does |
| --- | --- |
| `start_agent` | starts another agent on a task (`claude`, `codex`, `opencode`… or a `terminal`), in the lead's folder or another one, optionally in its own worktree |
| `wait_for_agent` | waits until that agent finishes its turn, needs an answer or ends, and returns the last lines of its screen |
| `read_agent` | reads the last lines of its terminal |
| `send_to_agent` | types a message into it and presses `enter`, optionally waiting for the turn it starts |
| `stop_agent` | stops it |
| `list_agents` | lists the agents of the session with their state, folder, branch and tests |

Add it once to the agents that should be able to lead:

```sh
claude mcp add --scope user orkai -- orkai mcp
```

```toml
# ~/.codex/config.toml
[mcp_servers.orkai]
command = "orkai"
args = ["mcp"]
```

The agents a lead starts go into its session and show up right under it in the overview (`↳`), where you can
open, answer or stop them like any other. A lead only messages or stops the agents it started; they only get
the bypass mode when the lead has it, and only a lead in bypass mode can start a `terminal`, which runs its task
without asking; a lead runs at most 8 of them at a time; and agents started by agents go at most 3 levels deep.
Outside an orkai agent, new agents go into the `default` session and the tools can message or stop any agent.

For scripts, `orkai ls --json` lists the agents and `orkai wait <id>` blocks until the agent finishes its turn,
needs you or ends (`--timeout` gives up with an error). An `orkai new` run inside an orkai agent records that
agent as the parent of the new one.

## orkai on your phone (PWA)

The orkai PWA is your orkai on your phone, from anywhere: the overview with the sessions, the usage and the
live agents; each agent's terminal with its colors; messages, keys (esc, tab, arrows, `1`/`2`/`3` for
permissions, `^c`); new agents with who, where and worktree; stopping, removing, renaming, recovering
interrupted ones, seeing the diff and merging a worktree. The desktop and the phone show the same thing at
the same time.

### How to use

1. In orkai, press `ctrl+p` (or click **▣ orkai pwa** in the sidebar, or type `/pwa`). It stays on until
   you turn it off, even after closing and reopening orkai.
2. Point your phone's camera at the QR code. The browser opens orkai already paired. Without the camera,
   click **copy** under the `link` shown next to the code (or press `c`), send it to the phone and open it
   there, or paste it into the page the address opens.
3. Optional: *share › add to home screen* puts orkai one tap away, like an app.

The sidebar shows `off`, `on` or how many phones are connected (`● 2`). On the PWA screen, `d` turns it off
and `n` generates a new code, which disconnects and forgets the phones already paired.
Turning it off in one orkai window turns it off in all of them, and it stays off until you turn it on.
The bridge writes what happens to the tunnel and the phones in `pwa.log`, in the data folder.

From the terminal:

```sh
orkai pwa                        # turns it on and prints the QR code
orkai pwa --tunnel tailscale     # uses your tailnet instead of cloudflare
orkai pwa --new-code             # forgets the paired phones
orkai pwa --stop                 # turns it off
```

### How the phone reaches the computer

orkai starts a light bridge in a separate process, which listens **only on `127.0.0.1`** and serves the app
itself. It doesn't weigh on orkai: it only exists while the PWA is on and, with no phone connected, it sits
idle. The bridge only connects to the agents while a phone is open, and only sends the phone what changed:
the overview when a state changes and, in the terminal, only the screen rows that changed.

To work away from home without opening ports on your router, orkai uses a tunnel that only carries bytes:

- **cloudflare** (default, no account): a Cloudflare *quick tunnel* behind a **fixed address**. The first
  time, orkai downloads the official `cloudflared` from `github.com/cloudflare/cloudflared` into the `bin/`
  folder and checks the published SHA-256 before using it. If `cloudflared` is already on the `PATH`, it
  uses that one. The tunnel is saved in `pwa-tunnel.json` and reused, but Cloudflare deletes a quick tunnel
  that has been offline for a while (somewhere between 5 and 20 minutes), for example while the computer is
  off or asleep, and orkai then opens a new one. The phone never notices: the QR code carries the fixed
  address of this computer, `https://<id>.octo.marujo.dev`, which only answers with a redirect to the tunnel
  of the moment. Restart the computer or turn the PWA off and on, and the phone reconnects by itself, with
  no new scan. The id is 128 random bits made on this computer and kept in `pwa-relay.json` next to a
  secret; only that secret can change where the address points, so nobody else can take it or be given the
  same one. The service behind it (`relay/` in this repository) carries no traffic: it sees the id, the
  address of the tunnel and the IP of whoever asks, and keeps no log of them. A phone paired before fixed
  addresses existed is told the address once, by notification.
- **tailscale**: the phone talks to the computer **peer to peer** over your tailnet (`tailscale serve`),
  with a fixed address. The phone needs to be on the same tailnet.

No server of yours or of orkai carries what the phone and the computer say to each other: the fixed address
only points the phone to the tunnel.

### Security

- The QR code carries a 256-bit secret in the URL **fragment** (`#k=…`). The browser never sends the
  fragment over the network, so the tunnel doesn't see the secret. The app removes the fragment from the
  address bar and keeps the secret only on that phone.
- Each connection does a fresh ECDH P-256 exchange and derives, with HKDF-SHA256 salted by the secret and
  bound to both public keys, one AES-256-GCM key for each direction. Whoever doesn't have the secret can't
  derive the keys, and the bridge closes the connection on the first frame that doesn't authenticate.
- The nonce of each frame is a counter. A repeated, lost or out-of-order frame doesn't open, so the tunnel
  can't resend a command already typed.
- The bridge accepts at most 8 connections, gives pairing 10 s and responds with a strict CSP, without
  `unsafe-inline`.
- A paired phone controls your agents (and the terminals) just like you at the keyboard. `n` on the PWA
  screen or `orkai pwa --new-code` forgets every phone at once.

## Auto-update

Every push to `main` goes through the tests on the three systems and publishes nothing. When a push raises
the `version` in `Cargo.toml`, CI also builds Octo for every platform and publishes the `v<version>`
release, whose files never change, with the Windows installer, a `manifest.json` holding the version, the
commit and the SHA-256 of each app binary, and a `SHA256SUMS` with the SHA-256 of every file in the release
(`sha256sum --check SHA256SUMS`, or `Get-FileHash` on Windows).

Every time you open Octo, it checks the manifest of the newest version in the background. If that version is
newer than yours, it downloads the binary for your platform, checks size and SHA-256, replaces its own
executable and offers to restart into it. Running agents aren't affected, because they run from their own
copies of the binary.

Octo updates from one version to the next, not on every push: each version is the same file on every
machine, so Windows Defender and SmartScreen judge one binary per version instead of a new unsigned one
every few hours.

The releases no longer carry the orkai CLI, so an orkai already installed keeps its version, and
`orkai update` has nothing to download.

- `ORKAI_NO_UPDATE=1` turns the check off; `ORKAI_UPDATE_URL` points to another
  build server.

## Persistence and recovery

Each agent runs inside its own detached `holder` process, which owns the pseudo-terminal
(ConPTY on Windows, PTY on Unix). The interface only connects to them.

```mermaid
flowchart LR
    ui["orkai · interface"]
    subgraph holders["one holder per agent, detached from the interface"]
        h1["holder"] -- "ConPTY / PTY" --> a1["claude"]
        h2["holder"] -- "ConPTY / PTY" --> a2["codex"]
        h3["holder"] -- "ConPTY / PTY" --> a3["pwsh / bash"]
    end
    ui -- "127.0.0.1 + token" --> h1
    ui --> h2
    ui --> h3
```

That's why:

- **Closing, restarting or updating orkai takes down no agent.** When you open it again, it
  reconnects to all of them. The holder runs from a copy of the binary in `bin/`, so you can
  rebuild and reinstall `orkai` with agents running.
- **If the interface freezes**, the agents keep going untouched.
- **If a holder dies or the machine reboots**, the agent shows up as `↻ interrupted`.
  `ctrl+r` (or `orkai recover`) relaunches all the interrupted agents of the session, each one in
  its folder: Claude Code comes back with `--resume <conversation id>` (orkai starts every Claude
  with a known `--session-id`), Codex with `codex resume <id>`, the other agents as in
  [Supported agents](#supported-agents), and the terminals rerun the original command.
- All the output of each agent is recorded (with rotation) in `agents/<id>/output.log`. Opening an
  ended or interrupted agent shows the last screen, and `orkai logs <id>` prints the transcript.

The data lives in `orkai home`:

| System | Folder |
| --- | --- |
| Windows | `%LOCALAPPDATA%\Octo` |
| Linux | `~/.local/share/Octo` |
| macOS | `~/Library/Application Support/Octo` |

The `ORKAI_HOME` variable changes this location.

## Configuration

`config.json` inside the data folder (created on the first run):

```json
{
  "shell": null,
  "shell_args": [],
  "claude_command": "claude",
  "claude_args": [],
  "codex_command": "codex",
  "codex_args": [],
  "kilo_command": "kilo",
  "kilo_args": [],
  "opencode_command": "opencode",
  "opencode_args": [],
  "agy_command": "agy",
  "agy_args": [],
  "grok_command": "grok",
  "grok_args": [],
  "qwen_command": "qwen",
  "qwen_args": [],
  "kimi_command": "kimi",
  "kimi_args": [],
  "pi_command": "pi",
  "pi_args": [],
  "cursor_command": "cursor-agent",
  "cursor_args": [],
  "kiro_command": "kiro-cli",
  "kiro_args": [],
  "notify": true,
  "notify_sound": true,
  "notify_volume": 100,
  "notify_command": null,
  "notify_args": [],
  "pwa_tunnel": "cloudflare",
  "pwa_port": 7470
}
```

A null `shell` uses `pwsh`/`powershell` on Windows and `$SHELL` on Unix.
Examples: `"claude_args": ["--model", "opus"]`, `"opencode_args": ["-m", "opencode/big-pickle"]`. Fields
missing from the file use the default, so an old `config.json` still works.

`pwa_tunnel` picks the orkai PWA tunnel (`cloudflare` or `tailscale`) and `pwa_port` the bridge's local
port, which only listens on `127.0.0.1`.

`notify: false` turns off the chime, the bell and the terminal notification; `notify_sound: false` swaps the orkai
chime for the terminal's default bell in the TUI and plays no sound in the Octo window. `notify_volume` (0 to 100) sets how loud the chime plays, without touching the
system volume; the terminal's bell has no volume of its own. `notify_command` works independently of them;
for example, to send it to your phone through [ntfy](https://ntfy.sh):

```json
"notify_command": "sh",
"notify_args": ["-c", "curl -s -d \"$ORKAI_MESSAGE\" ntfy.sh/my-topic"]
```

Turn on **Remote Control** in the Octo composer and the Claude Code agents it starts open with
`--remote-control`, so their sessions can be continued in the Claude app or at claude.ai/code; a resumed
agent keeps the choice it was started with. Codex has no equivalent for the interactive session in the terminal.

## Terminal icons

No terminal lets a program change the icon of a tab that is already open, so orkai uses what each terminal
offers. When orkai opens:

- **Windows Terminal**: the `orkai` profile, with the sailor icon, shows up in the `+` menu (a
  [fragment](https://learn.microsoft.com/windows/terminal/json-fragment-extensions) in
  `%LOCALAPPDATA%\Microsoft\Windows Terminal\Fragments\orkai`). Open orkai through it, or make it your default
  profile, and the tab shows the icon. `orkai.exe` carries the icon too (Explorer, taskbar, Alt+Tab).
- **iTerm2**: a dynamic profile `orkai · <your profile>` inherits everything from the tab's profile and only swaps the
  icon; the tab uses that profile while orkai is open and goes back to yours when you quit. The first time, the icon
  shows up after iTerm2 loads the new profile (about a second).
- **Linux**: the `orkai` shortcut goes into the applications menu (`~/.local/share/applications/orkai.desktop`);
  Linux terminals don't show an icon per tab.

These are new files in the folders each terminal sets aside for extensions; the Windows Terminal `settings.json`
and your iTerm2 profiles aren't changed. Local builds (`dev`) don't create anything, and
`ORKAI_NO_TERMINAL_PROFILE=1` turns it off.

## Security

- Holders listen only on `127.0.0.1`, on a random port, and require a 256-bit
  token per agent, which lives only in the user's data folder (`0700`/`0600` permissions on Unix).
- To show usage, orkai reads each agent's login token in memory only and sends it only, over
  HTTPS, to the service that issued it (`api.anthropic.com`, `chatgpt.com`, `api.kilo.ai`, `opencode.ai`,
  `cli-chat-proxy.grok.com` and the HTTPS `base_url` of Kimi Code); it is never written, logged or
  renewed by orkai. The Antigravity login isn't read: `agy` itself makes the query.
- `.cmd`/`.bat` commands on Windows only get arguments without cmd special characters; a task with
  any of them is typed into the agent's terminal. npm shims that only forward to an `.exe` (like the
  OpenCode one) run the `.exe` directly, without cmd.exe.
- The Claude Code and Qwen Code hooks, the Codex `notify` and the OpenCode and Kilo plugin call the orkai copy
  in `bin/` and only write the event type (working, waiting for you, done) to the agent's folder;
  the content received from the agent is discarded in memory. The hook files and the plugin live in the
  agent's folder and only apply to the process orkai launched; none of your config files is changed.
- The `test` of a repository's `.orkai.json` only runs after you trust that exact content (`/trust` or
  `orkai trust`); an edited file runs nothing until it is trusted again (see
  [Project settings](#project-settings-orkaijson)).
- The profile with the icon (see [Terminal icons](#terminal-icons)) only points to the orkai executable and
  to the icon image, saved in the data folder.
- The orkai PWA bridge listens only on `127.0.0.1` and only accepts the phone that has the QR code's
  secret (see [orkai on your phone](#orkai-on-your-phone-pwa)). The tunnel never gets the secret, which
  travels in the URL fragment, and only carries AES-256-GCM frames with a counter nonce.

## Code signing policy

`Octo.exe` and `Octo-setup.exe` are not code signed yet. Until they are, Windows SmartScreen may warn about
them when they're downloaded with a browser: click **More info** › **Run anyway**.

Signing will go through [SignPath](https://about.signpath.io) once the [SignPath Foundation](https://signpath.org)
accepts the project: only builds of this repository will be signed, and every signing request will be approved
by hand.

- Committers and reviewers: [Lucas Marujo](https://github.com/lucasmarujo)
- Approvers: [Lucas Marujo](https://github.com/lucasmarujo)

`Octo.app`, in `Octo-macos.zip` for Apple Silicon and Intel, is signed with a Developer ID
Application certificate (team `8VRVBA2X7C`), with the hardened runtime, and notarized by Apple, with the ticket
stapled to the app. Only CI signs it, from builds of this repository; `codesign -dv /Applications/Octo.app`
shows the team.

**Privacy.** Octo and orkai have no telemetry and send nothing about you or your projects; the full policy is
at [octo.marujo.dev/privacy](https://octo.marujo.dev/privacy/). They only use the network for:

- updates: each time it opens, it reads the `manifest.json` of this repository's newest version release on
  GitHub and downloads the new version when there is one (`ORKAI_NO_UPDATE=1` turns it off, see
  [Auto-update](#auto-update)); the Octo from the Microsoft Store never does this, since the Store installs
  its updates;
- agent versions: each time its window opens, Octo reads the public version number of each installed agent
  from its maker (`downloads.claude.ai`, `registry.npmjs.org`, `x.ai`, `code.kimi.com`, `pi.dev`, `cursor.com` and the
  Antigravity update server) to offer an update;
- plan usage: each agent's login token goes only to the service that issued it (see Security, above);
- the orkai PWA, only after you turn it on: the Cloudflare quick tunnel, with `cloudflared` downloaded from
  Cloudflare's GitHub release, a query to `cloudflare-dns.com` that waits for the tunnel's address to
  exist before showing the QR code, and `octo-relay.marujo.dev`, which is told the tunnel's address so the
  fixed address of this computer points to it; or `tailscale serve`;
- the Windows Terminal profile, whose icon Windows Terminal loads from `https://octo.marujo.dev/orkai.ico`.

## Development

```sh
cargo test        # unit + e2e with a real PTY (holder and the TUI itself)
cargo clippy --all-targets -- -D warnings
cargo fmt --check
```

CI runs all three on Windows, Linux and macOS on every push to `main` and on every pull request. A push to
`main` that raises the `version` in `Cargo.toml` and passes becomes the
[`v<version>`](https://github.com/lucasmarujo/octo/releases/latest) release; other pushes publish nothing.
The Windows installer is built from [`installer/octo.iss`](installer/octo.iss) (see
[`installer/README.md`](installer/README.md)).

## License

[MIT](LICENSE).

---

<p align="center">
  <img src="docs/banner.png" alt="Octo" width="120"><br>
  <sub><a href="https://github.com/lucasmarujo/octo/issues">Report an issue</a> · <a href="https://github.com/lucasmarujo/octo/releases/latest">Download the latest version</a></sub>
</p>
