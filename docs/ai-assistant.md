# AI assistant for records

[Documentation index](README.md)

Ask questions about records in an app, summarize them, or ask the assistant to prepare a new or updated record for you to confirm. Nothing is saved until you confirm. The assistant works in `DEV`, `UAT`, and `PROD`.

To change an app's structure or code instead, use [AI chat in the Designer](ai-chat.md) (`DEV` only). The two modes never share a conversation or tools.

## Contents

- [Turn it on](#turn-it-on)
- [Who can use which connection](#who-can-use-which-connection)
- [Use the assistant](#use-the-assistant)
- [Confirm a record change](#confirm-a-record-change)
- [What leaves the server](#what-leaves-the-server)
- [Limits](#limits)

## Turn it on

Everything is off by default. Two things must be turned on before anyone can use the assistant in an app:

1. **An AI connection.** Open **Settings → AI chat** (Master Admin, reachable in `DEV`, `UAT`, and `PROD`) and add and enable an organization connection. The primary owner can instead enable Claude Code on the server. Creating or changing an organization connection needs a recent sign-in. People with **Customize** can also add personal API keys under **AI Tools** in the account menu.
2. **AI data access for the app.** Open **Settings → AI data access** (Master Admin, recent sign-in required). Select an app, turn on **Allow AI assistant to use data in this app**, and choose:
   - Which tables allow **Read**, **Create**, and **Edit** (**Create** and **Edit** require **Read**).
   - Which fields on each opened table are open to AI.

Removing or replacing a table or field also closes it and cancels the pending proposals that touch it. New fields added later stay closed until the Master Admin opens them. Encrypted fields and attachments are locked and cannot be opened to AI.

## Who can use which connection

| Connection | Who adds it | Who can use it in the assistant | Where |
|---|---|---|---|
| Organization API key (Anthropic, OpenAI, or OpenAI-compatible) | Master Admin | Anyone with **Open** on the app | **Settings → AI chat** |
| Personal API key (Anthropic or OpenAI) | A person with **Customize** (up to 5) | That person | **AI Tools** in the account menu |
| Claude Code on the server | Primary owner | Primary owner only | **Settings → AI chat** |

## Use the assistant

1. Open an app you have **Open** access to and select **Assistant** in the header.
2. Choose a connection and accept the record data notice. This notice is separate from the Designer chat notice, and names the destination: the provider, and for an OpenAI-compatible server its host. If a connection's provider or address changes, you must accept it again; a notice that was already open when it changed is not accepted and is shown again.
3. Ask about records (for example, to search, inspect a record, or calculate totals and averages) or ask the assistant to prepare a new or updated record. The panel shows each step as it runs.

Effective access is always the intersection of your own permissions on the app and data and what the Master Admin opened in **Settings → AI data access**. This applies to the Master Admin as well. The server checks rights and policy again on every tool call.

Losing **Open**, turning off the app's AI data access, or disabling the connection ends a live run and hides the conversation. While only the connection is off or removed, the list keeps an entry marked unavailable, with its date and no title or text, so its author can delete it.

A run also ends when what the assistant may use in the app changes while it is running: tables, **Read**, **Create** or **Edit**, open fields, or your row limits, whether they become narrower or wider. Later messages in the same conversation send the AI only what you wrote in the earlier turns made under the old access, not the assistant's answers or what it looked up. You still see the whole conversation.

A change to any app's metadata counts as such a change.

A running answer stops within about two seconds of a revocation. Until then Claude Code may still send the AI again what it had already read with permission.

The server checks your rights as the last step before it sends anything to the AI, including a tool result. Nothing is sent after a check that already sees the revocation; data already sent cannot be recalled.

## Confirm a record change

The assistant cannot save records itself. When it proposes a new record or an edit, the chat shows a proposal card with **Before** and **After** values for the open fields (a long proposed value is folded; open it to read all of it), a note that the app's rules may still change values on save, and **Confirm** and **Discard** buttons.

- Only the conversation's author can confirm or discard, in a signed-in browser session (never with an API token).
- Confirming re-checks the session, account status, **Open** access, AI data access policy for every field in the proposal, and the record's version (`sys_version`), then saves through the data engine as the person, running validation and hooks.
- If the record changed after the proposal was created, the card is marked **Out of date** and cannot be confirmed; ask the assistant to prepare a fresh proposal.
- Proposals expire after 24 hours, also when the time runs out while the save is running.
- The app's own scripts, hooks and rules, written by the app builder, still run as you when you confirm, and may set other fields, including fields that are not open to AI. Only the reference rules below are limited by the AI data access policy.
- A table can have lookup filters and copy rules on its references. A confirmation applies them only when everything they read and write is open to the assistant: the reference field, the target table, the fields used in the filter, and the source and destination of each copy. Otherwise it is refused, and you can make the change in the form yourself.
- If validation or a hook refuses the save, no record is written and the proposal stays pending with the error, so you can try again or discard it.
- After a save, the card links to the saved record. Open list views and unmodified forms refresh automatically; if a form has unsaved edits, your edits are kept.

## What leaves the server

When you send a message in the assistant, the chosen AI provider receives:

- Your message and conversation history.
- The names, labels, and types of tables and fields opened for that app (and a reference field's target table only when that target table is also open).
- Values of open fields from records that match your request and that you are allowed to read. Reference fields include the target record's display text only when both the target table and its title field are open; otherwise only the ID is sent.

Closed tables, closed fields, encrypted fields, attachments, stored secrets, and other apps are never sent. Hidden tables and fields are not named in tool descriptions, results, filters, sorting, search, summaries, or errors.

Reads, proposals, confirmations, and discards are recorded in the audit log without storing record values.

## Limits

| Item | Limit |
|---|---|
| Search results per call | Default 20 rows, maximum 50 rows (`truncated: true` when more match) |
| Summary measures per call | Up to 5 (`count`, `sum`, `avg`, `min`, `max`), at most 1 group-by field, up to 100 groups |
| Tool result size | 39 KB per call (fewer rows returned with `truncated: true` if larger); long text cut at 2,000 characters |
| Data tool call timeout | 5 seconds |
| Pending record proposals | 1 record per proposal, at most 20 pending per person, expire after 24 hours |
| Conversation scope | One app per conversation, private to its author |

Daily token limits (including cached tokens), daily run limits, run timeouts, and history retention are shared with [AI chat](ai-chat.md#limits-and-history).

**Not in 1.4.0:** deleting records, bulk edits or confirm-all, document lines, attachments, running functions, scheduled AI work, questions across apps, and assistant access over `/mcp`.
