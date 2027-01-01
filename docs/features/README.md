# Minicode feature map

What the apps do for their users, one file per feature: where its code lives, how to prove it in
the running app, and its traps. The tools that drive the app are in
[test/TESTING.md](../../test/TESTING.md).

| Feature | File | Read when |
| --- | --- | --- |
| Start a Minicode session or use MiniBot's home, send prompts, read the reply | [chat.md](chat.md) | the composer, sending, streaming or the transcript changes |
| Show an agent's charts, numbers and drawings in its reply | [visuals.md](visuals.md) | `minicode-cli visuals`, the visual catalog, `visual` blocks, their drawing or the Mermaid look change |
| Queue local and remote builds, inspect machine health, run remote subagents and control remote iOS simulators | [jobs.md](jobs.md) | `minicode-cli jobs`, `minicode-cli machines`, `minicode-jobs`, `minicode-remote-agents` or the Jobs screens change |
| Find conversations, files, projects, automations, saved notes and jobs on Minicode desktop | [search.md](search.md) | Spotlight, its scopes, result matching or result navigation changes |
| Create, edit and attach saved notes on Minicode desktop | [notes.md](notes.md) | the Notes sidebar, editor or its entry points change |
| Review and act on connected items on Minicode desktop | [inbox.md](inbox.md) | the Inbox sidebar, filters, item details or actions change |
| Show session badges, enable local machine plugins and use their buttons and settings | [plugins.md](plugins.md) | badge commands, composer pills, plugin buttons in the toolbar or composer, plugin manifests, execution or Settings > Plugins changes |
| Ask and answer async questions in a Minicode session | [session-notes.md](session-notes.md) | `minicode-cli sticky`, `sessionNotes.*`, question cards or how a response reaches the agent changes |
| Approve a tool call in either native app | [approval.md](approval.md) | approval requests, Allow or Deny, or Stop during a request change |
| Detect, configure, and update coding-agent CLIs, pick models and access modes, and handle harness capabilities | [providers.md](providers.md) | Settings > Providers, binary discovery, CLI updates, model or access pickers, `steer`, `text_runs`, `tool_preview`, or a harness descriptor changes |
| Sign in to an account or recover browser and account-access failures | [accounts.md](accounts.md) | Claude browser callbacks, manual codes, sign-in expiry or account restrictions change |
| Minicode session list: filters and archive | [sessions.md](sessions.md) | the session list, its filters or archiving changes |
| MiniBot phone Archive: archived chats per machine in Settings > Chats, their row sheet and Delete all | [sessions.md](sessions.md) | MiniBot's archive listing, paging, row actions or bulk deletion changes |
| Automations and MiniBot routines: the Automations page, results in chats, run sessions, Run history, the rail dot, `@@` mentions, palette search and `minicode-cli automations` | [automations.md](automations.md) | how an automation runs, delivers, pauses or reports, or any of its entry points change |
| Connect locally or recover paired phones and SSH machines | [connections.md](connections.md) | LAN permission, certificate pinning, SSH route selection, ticketed peer transport, network return, wake or liveness changes |
| Name, protect and clean up a machine's worktrees | [worktrees.md](worktrees.md) | branch naming, cleanup rules, local-file policy or removal activity changes |
| Open and edit files from Explorer, preview documents and images | [files.md](files.md) | file opening, source/preview mode, language recognition or unreadable files change |
| Give a Minicode project a name, colour and None, Icon, Mascot or Logo mark, or drag projects into order on desktop | [projects.md](projects.md) | the Project appearance popover, any place that draws a project mark, the project pickers or the saved project order changes |
| How long ago, dates, clock times and durations in both apps | [time.md](time.md) | any screen shows a time, or a time rule or its wording changes |
| Minicode desktop's History tab: commit graph, author avatars and the author card | [history.md](history.md) | `git.history`, `git.commitAuthors`, the lane graph or the History tab's columns change |
| Minicode Widget: usage rings in a screen-edge notch, account cards and its Settings | [minicode-widget.md](minicode-widget.md) | the widget app, its readings, notch, card, Settings or installer change |

Sweep order for a broad check: chat, visuals, plugins, session notes, approval, providers, accounts, sessions, automations, connections, worktrees, files, projects, time, history, minicode-widget, notes, inbox, search.

Not mapped yet: the Changes tab, Terminal,
other Settings pages, projects beyond their appearance and order, MiniBot's other screens, and other phone screens.
