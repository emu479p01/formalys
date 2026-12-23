# Roadmap

What is planned after 1.1. The order can change and there are no fixed dates. Released versions are in the [changelog](CHANGELOG.md).

| Version | Theme |
|---|---|
| [1.2](#12-ai-chat-in-the-designer) | AI chat in the Designer |
| [1.3](#13-operate-from-the-browser) | Operate from the browser |
| [1.4](#14-ai-assistant) | AI assistant |
| [Later](#later) | Not assigned to a version |

## 1.2: AI chat in the Designer

- [ ] Describe a change in a chat, compare the proposal and approve it in the same place. Nothing takes effect without a person's approval
- [ ] Connect with an API key for the organization or for one person, stored encrypted
- [ ] Or connect an AI command-line tool installed on the server, for the Master Admin only and kept inside a boundary
- [ ] Usage limits, a stop button and an audit trail
- [ ] App structure and code are sent to the chosen AI provider. Records are not

## 1.3: Operate from the browser

- [ ] Back up, check and restore an instance
- [ ] System information page
- [ ] Database diagnostics page

Until then, use the command line: see the [Home](deploy/home/README.md#back-up-and-restore) or [Compose](deploy/compose/README.md#back-up-and-recover) guide.

## 1.4: AI assistant

- [ ] The same chat finds information and helps with work, limited to what the signed-in person may do
- [ ] The administrator chooses which apps and fields may be sent to an AI provider. Everything is off by default, and encrypted fields are never sent

## Later

- Limit how long an asynchronous function may keep a database transaction open
- Use a personal AI subscription through a connector on the person's own computer
- Separate system users for the web server and the updater

## Add an idea

Add it under **Later** with who needs it and what they want to do. When it is chosen for a version, move it to that version. When the version is released, remove it here and describe it in the release notes.
