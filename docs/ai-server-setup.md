# Install an AI tool on the server

[Documentation index](README.md)

Set up an AI command-line tool on the machine that runs Formalys, sign it in and connect it to the chat. If you have an API key, you do not need this page: add the key in **Settings → AI chat**. See [AI chat](ai-chat.md#connect-an-ai-provider).

## Contents

- [What is supported](#what-is-supported)
- [Before you start](#before-you-start)
- [Install Claude Code](#install-claude-code)
- [Sign in](#sign-in)
- [Turn on the connection](#turn-on-the-connection)
- [Sign out, switch account or remove](#sign-out-switch-account-or-remove)
- [When something fails](#when-something-fails)
- [Why the other tools are not supported yet](#why-the-other-tools-are-not-supported-yet)

## What is supported

| Tool | On the server, for the chat inside Formalys | On your own computer, through [AI tools](ai-tools.md) |
|---|---|---|
| Claude Code | **Supported**, for the primary owner | Supported |
| Codex | Not supported yet | Supported |
| Antigravity | Not supported yet | Not tested |
| Grok Build | Not supported yet | Not tested |

The two columns are different features. On the server, Formalys starts the tool and shows the chat in the browser. On your own computer, you work in the tool itself, and it can propose app changes to a `DEV` instance with a token.

Installing Codex, Antigravity or Grok Build on the server does no harm, but Formalys does not start them. To use OpenAI models in the chat, add an OpenAI API key.

## Before you start

| Need | Detail |
|---|---|
| Installation | The [Home kit](../deploy/home/README.md). The Docker image does not contain Claude Code |
| Linux | Kernel 6.12 or later, with Landlock and seccomp. Check with `uname -r` |
| Claude Code | 2.1.295 or later |
| Memory | Up to 2 GB for each run, besides Formalys itself |
| Network | HTTPS (port 443) to `api.anthropic.com`, `claude.ai` and `platform.claude.com` |
| Account | A Claude plan that includes Claude Code, or an Anthropic Console account |

Do every step as the **system user that runs Formalys**. If you installed the Home kit as yourself, that is your own user. Do not use `sudo` or `root`.

## Install Claude Code

1. Run Anthropic's installer:

   ```bash
   curl -fsSL https://claude.ai/install.sh | bash
   ```

   Other ways to install are in [Anthropic's setup guide](https://code.claude.com/docs/en/setup).

2. Check the version and the place:

   ```bash
   claude --version
   command -v claude
   ```

3. Restart Formalys from a terminal where `command -v claude` finds the program, so that Formalys finds it too:

   ```bash
   ./formalys-home stop
   ./formalys-home start
   ```

   If Formalys starts in another way, such as at boot, set `FORMALYS_CLAUDE_BIN` to the full path in the environment of `start`.

The program and every folder above it must belong to this user or to `root`, and other users must not be able to write to them.

## Sign in

Each Formalys instance has its own Claude sign-in. It does not use or change the sign-in of your own Claude Code on the same machine.

1. Open **Settings → AI chat** as the primary owner. Every check under Claude Code must pass.
2. Copy the sign-in command. It looks like this, with the real paths of your instance:

   ```bash
   CLAUDE_CONFIG_DIR='/path/to/instance/ai-cli/claude' '/path/to/claude' auth login
   ```

3. Run it in a terminal on the server. An SSH session works, and the server needs no browser.
4. Claude Code prints a link. Open it in the browser on your own computer and sign in.
5. If the page shows a code, paste it into the terminal and press Enter.

To check the result, look beside the command in **Settings → AI chat** and select **Check again**: it shows **Signed in**, **Not signed in** or **Unknown**. **Unknown** means a check failed or Claude Code did not answer. Formalys asks Claude Code for this and keeps only that answer, not the account details.

You can also run the same command with `auth status` instead of `auth login`. It should print `"loggedIn": true`.

To pay by API usage instead of a plan, add `--console` to the sign-in command.

Claude Code stores the sign-in in that folder. Formalys never asks for your password or the code, and does not include the sign-in in its backups. After you restore an instance on another machine, sign in again.

## Turn on the connection

1. In **Settings → AI chat**, add a connection and choose **Claude Code**.
2. Enter a model, such as `sonnet`.
3. Read and accept the subscription notice, then turn the connection on.
4. Open an app in the Designer, select **AI chat** and ask what the app contains.

Only the primary owner can use and turn on this connection, because a Claude plan belongs to one person. Other Master Admins can switch it off. Check [Anthropic's terms](https://code.claude.com/docs/en/legal-and-compliance) first. For other people, add an API key.

To ask about records as well, open the data in **Settings → AI data access**. See [AI assistant](ai-assistant.md).

## Sign out, switch account or remove

- **Sign out:** run the sign-in command with `auth logout` instead of `auth login`.
- **Switch account:** sign out, then sign in again.
- **Stop using it:** turn the connection off or delete it in **Settings → AI chat**.

## When something fails

| What you see | What to do |
|---|---|
| Claude Code is not found | Install it for the user that runs Formalys, restart Formalys from a terminal that finds `claude`, or set `FORMALYS_CLAUDE_BIN` |
| The file or folder is not trusted | Remove write access for the group and others from the program and the folders above it |
| The version is too old | Run `claude update` |
| Landlock is missing or too old | Use Linux 6.12 or later. Formalys does not run the tool without this protection |
| Managed settings are present | `/etc/claude-code/managed-settings.json` or `managed-settings.d` exists. Formalys refuses to start because those settings can override its own |
| The chat reports a sign-in problem | Check `auth status` with this instance's command, then sign in again |
| The daily limit is reached | Raise it on the connection, or wait until the next day |

## Why the other tools are not supported yet

Formalys starts an AI tool on the server only when the tool can run with **no** file, shell or web tools of its own, so that it reaches nothing but the Formalys tools of one app. Formalys also adds its own Linux protection around it. Each tool needs its own connection, protection and tests.

| Tool | Status, checked on 2026-12-25 |
|---|---|
| Codex 0.180 | It has a setting to turn off its shell tool, but we found no documented way to leave only the Formalys tools |
| Grok Build 2.0 | It has options to limit its built-in tools (`--tools`, `--disallowed-tools`), but its documentation does not say whether they can all be removed. It can sign in on a server with a device code. The most likely next candidate; nothing is built or tested |
| Antigravity | It can sign in over SSH and run without a screen, but we found no documented way to remove its built-in tools, only rules that deny them |
