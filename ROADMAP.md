# Roadmap

What is planned after 1.1. The order can change and there are no fixed dates. Released versions are in the [changelog](CHANGELOG.md).

| Version | Theme |
|---|---|
| [1.2](#12-operate-from-the-browser) | Operate from the browser |
| [1.3](#13-ai-assistant) | AI assistant |
| [1.4](#14-ai-builder) | AI builder |
| [Later](#later) | Not assigned to a version |

## 1.2: Operate from the browser

- [ ] Back up, check and restore an instance
- [ ] System information page
- [ ] Database diagnostics page

Until then, use the command line: see the [Home](deploy/home/README.md#back-up-and-restore) or [Compose](deploy/compose/README.md#back-up-and-recover) guide.

## 1.3: AI assistant

- [ ] A chat inside Formalys that finds information and helps with work, limited to what the signed-in person may do
- [ ] API keys for the organization or for one person, stored encrypted
- [ ] Usage and spending limits, and an audit trail
- [ ] The administrator chooses which apps and fields may be sent to an AI provider. Everything is off by default, and encrypted fields are never sent

## 1.4: AI builder

- [ ] Describe the business logic and get a working app as a proposal
- [ ] Preview and compare every change. A person approves it before it takes effect

## Later

- Limit how long an asynchronous function may keep a database transaction open
- Use a personal AI subscription through a connector on the person's own computer
- Separate system users for the web server and the updater

## Add an idea

Add it under **Later** with who needs it and what they want to do. When it is chosen for a version, move it to that version. When the version is released, remove it here and describe it in the release notes.
