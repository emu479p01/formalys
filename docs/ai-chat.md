# AI chat in the Designer

[Documentation index](README.md)

Describe a change in the chat, compare the proposal and approve it in the same place. Nothing changes until a person approves. The Designer chat works in `DEV` instances only.

To ask questions about records or propose record edits in `DEV`, `UAT`, or `PROD`, use the [AI assistant](ai-assistant.md). Designer chat and the record assistant are separate modes and never share a conversation or tools.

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
| Organization API key: Anthropic, OpenAI, or an address compatible with OpenAI Chat Completions | Master Admin | People with Customize (Designer chat) or Open (record assistant) | **Settings → AI chat** |
| Personal API key: Anthropic or OpenAI | A person with Customize, up to 5 | That person | **AI Tools** in the account menu |
| Claude Code on the server | Primary owner | Primary owner | **Settings → AI chat** |

**Settings → AI chat** is reachable by the Master Admin in `DEV`, `UAT`, and `PROD` so connections can be configured for the [AI assistant](ai-assistant.md). Designer chat itself stays `DEV` only.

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

A daily token limit must be at least 20,000. Input tokens include cached tokens (cache creation and cache read) for both API keys and Claude Code, so a daily token limit is reached sooner than in 1.2 and 1.3.

One person can have one active run, and an instance two. A run ends after 5 minutes (10 with Claude Code), 12 calls to the AI or 30 tool calls. Signing out, losing Customize or turning the connection off also ends it.

Claude Code makes its calls by itself, so the server counts them from its output. A 31st tool call is refused and the run stops. A 13th call to the AI can only be seen once it has started: the server stops Claude Code at that moment, and that call may still be billed. The same applies to the daily token limit: usage is known as Claude Code reports it, so the call in progress can pass the limit before the run stops.

A run that is stopped or fails is charged what the provider reported; an estimate is used only for what it did not report.

Deleting a conversation keeps its proposals and the audit record. An account can have up to 20 pending proposals from the chat.

## Use Claude Code on the server

> The connection is off until the primary owner turns it on. Try it on a test instance first.

The primary owner can use the unmodified Claude Code command-line tool instead of an API key. Other Master Admins can switch this connection off.

Since 1.4.0, Claude Code can propose app changes in the Designer chat (in 1.2 and 1.3 proposals failed because the CLI cut the large change-set schema; 1.4.0 splits artifact schemas by kind and keeps tool results under 40 KB). On 2026-12-25, real Claude Code 2.1.358 proposed a table, form, and menu through the chat on 1.4.0 code; it was approved and a record was saved.

**Requirements:** the Home kit on Linux 6.12 or later, and Claude Code 2.1.295 or later. The Docker image does not contain Claude Code. Codex, Antigravity and Grok Build are not supported here yet.

The steps in short are below. For installation, sign-in over SSH and troubleshooting, see [Install an AI tool on the server](ai-server-setup.md).

1. Install Claude Code for the system user that runs Formalys. If it is not on that user's `PATH`, set `FORMALYS_CLAUDE_BIN` to its full path.
2. Open **Settings → AI chat**. The page lists each check and shows the sign-in command for this instance.
3. Run that command on the server. The sign-in is separate from your own Claude Code settings and is not part of a Formalys backup.
4. Add the Claude Code connection, read the subscription notice and turn it on.

**Subscriptions:** a subscription belongs to one person. Check the provider's terms first. An API key is the usual choice for shared or automated use.

**Boundary:** Claude Code starts without its built-in tools and can call only the Formalys tools for the selected app. Any other call ends the run. Linux also blocks files outside its own folder, other processes and other network ports. If one part of the boundary is missing, the connection cannot be turned on.

**Known limit:** Linux filters outgoing connections by port, not by host.
