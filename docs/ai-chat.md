# AI chat in the Designer

[Documentation index](README.md)

Describe a change in the chat, compare the proposal and approve it in the same place. Nothing changes until a person approves. The chat works in `DEV` instances only.

## Contents

- [Connect an AI provider](#connect-an-ai-provider)
- [Use the chat](#use-the-chat)
- [What leaves the server](#what-leaves-the-server)
- [Limits and history](#limits-and-history)
- [Use Claude Code on the server](#use-claude-code-on-the-server)

## Connect an AI provider

Every connection is off until someone turns it on. Creating or changing an organization connection needs a recent sign-in.

| Connection | Who adds it | Who can use it | Where |
|---|---|---|---|
| Organization API key: Anthropic, OpenAI, or an address compatible with OpenAI Chat Completions | Master Admin | People with Customize | **Settings → AI chat** |
| Personal API key: Anthropic or OpenAI | A person with Customize, up to 5 | That person | **AI Tools** in the account menu |
| Claude Code on the server | Master Admin | Master Admin | **Settings → AI chat** |

Keys are stored encrypted. Formalys never shows a saved key again. If you change the provider or the address, enter the key again.

An address inside your own network may use `http`. Any other address needs `https`.

## Use the chat

1. Open an app in the Designer and select **AI chat**.
2. Choose a connection and accept the data notice.
3. Describe the change. The chat shows each step, such as reading the app or checking the change.
4. Compare the proposal, then approve or reject it. The rules are the same as in **AI Proposals**: you need Customize on every affected app, and code changes need the Master Admin.

A conversation is private to its author and covers one app.

## What leaves the server

The structure and code of the selected app, and what you type, go to the provider you chose. Records, stored secrets and other apps are not sent. The AI has no tool that reads records, approves or applies.

## Limits and history

| Limit | Default | Changed by |
|---|---|---|
| Tokens per person and connection, per day | 500,000 | Owner of the connection |
| Tokens per connection, per day | 2,000,000 | Owner of the connection |
| Runs per person and connection, per day | 100 | Owner of the connection |
| History, counted from the last activity | 30 days | Master Admin |

A daily token limit must be at least 20,000.

One person can have one active run, and an instance two. A run ends after 5 minutes (10 with Claude Code), 12 calls to the AI or 30 tool calls. Signing out, losing Customize or turning the connection off also ends it.

Deleting a conversation keeps its proposals and the audit record. An account can have up to 20 pending proposals from the chat.

## Use Claude Code on the server

> **Preview in 1.2.0.** A signed-in run has not been repeated since the last changes to the Linux boundary. The connection is off until the Master Admin turns it on. Try it on a test instance first.

The Master Admin can use the unmodified Claude Code command-line tool instead of an API key.

**Requirements:** the Home kit on Linux 6.12 or later, and Claude Code 2.1.295 or later. The Docker image does not contain Claude Code. Codex is not supported yet.

1. Install Claude Code for the system user that runs Formalys. If it is not on that user's `PATH`, set `FORMALYS_CLAUDE_BIN` to its full path.
2. Open **Settings → AI chat**. The page lists each check and shows the sign-in command for this instance.
3. Run that command on the server. The sign-in is separate from your own Claude Code settings and is not part of a Formalys backup.
4. Add the Claude Code connection, read the subscription notice and turn it on.

**Subscriptions:** a subscription belongs to one person. Check the provider's terms first. An API key is the usual choice for shared or automated use.

**Boundary:** Claude Code starts without its built-in tools and can call only the Formalys tools for the selected app. Any other call ends the run. Linux also blocks files outside its own folder, other processes and other network ports. If one part of the boundary is missing, the connection cannot be turned on.

**Known limit:** Linux filters outgoing connections by port, not by host.
