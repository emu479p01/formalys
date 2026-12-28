# Formalys: open-source low-code framework for business applications

![Formalys, a self-hosted low-code framework for your business logic: data tables, code, validation, security, reports and AI](docs/brand/cover.png)

**Formalys is a self-hosted, open-source framework for building business applications in the browser.** Describe your tables, forms, permissions, scripts and reports. Formalys provides the sign-in, access control, audit, backups and updates around them. It is free to use, for commercial work too.

**[Install Formalys](docs/install.md)** · **[Read the documentation](docs/README.md)** · **[Download the latest release](https://github.com/emu479p01/formalys/releases/latest)**

## Why Formalys

Every internal system needs the same foundation before it does anything useful: accounts, roles, forms, search, import, export, an audit trail and backups. Formalys gives you that foundation, so your time goes into the part only you know: **your business logic**.

![Focus on your business logic: design your app in the browser, set your rules with scripts or AI, and manage who can view and edit records](docs/brand/focus-on-business-logic.png)

| You decide | Formalys takes care of |
|---|---|
| What you record, and how records relate | Storage, validation, search and line items |
| Who may do what | Checking those rights on the server for every request |
| The rules and calculations | Running them on the server, kept apart from the rest of the system |
| What people see and print | Forms, lists, charts and PDF reports |
| When to change an app | A preview of every change before it is applied |

## See it in action

One small sales app, built in the Designer with made-up data.

**Find the record you need.** Search, filter and sort a list, and choose the columns you want to see.

![List of sales orders beside the menu, with customer, dates, status and total](docs/images/list.png)

**Work on a whole document in one place.** An order keeps its details, totals and lines on one page.

![Sales order with its details, totals and order lines](docs/images/sales-order.png)

**Take it with you.** The same app works on a phone, with compact lists, large buttons and the menu one tap away.

![Sales order list, one order and the menu on a phone](docs/images/phone.png)

**Shape the app yourself.** Add tables, fields and pages in the browser, and check every change before you apply it.

![Designer with the fields of the sales order table and the properties of one field](docs/images/designer.png)

**Ask AI, then decide.** The assistant answers from your records and prepares changes. Nothing is saved until you confirm.

![AI assistant beside the list, with a proposed new delivery date waiting for confirmation](docs/images/ai-assistant.png)

**Print or send it as a PDF.** The report is designed in the same place as the app.

![PDF report of the same sales order](docs/images/report.png)

## What you get

### A visual app designer in the browser

Build tables, forms, menus, views, charts, reports and permissions in one Designer. Start with a wizard and add JavaScript where your rules need it. See a preview of each change before you apply it, then move finished apps from development to testing and production as packages.

### Access control that is closed by default

A new app is open to nobody but the Master Admin until you grant access. Roles, duties and privileges decide who can read, create, change, delete, export or run something. People join by invitation, and single sign-on is optional.

### AI that proposes while people decide

- **Build with AI:** describe a change to your app in a chat while you develop it, compare the proposal and approve it.
- **Work with AI:** ask questions about your records, get summaries and prepare edits. Nothing is saved until you confirm.
- **Stay in control:** AI is off by default. You choose the provider, and the tables and fields the record assistant may use. It never gets more access than the person using it.

Bring your own Anthropic or OpenAI key, or use a compatible service. [See how the AI assistant works](docs/ai-assistant.md). Tools such as Claude Code and Codex can also connect to propose changes to an app's design, without access to its records. [See how to connect AI tools](docs/ai-tools.md).

### Records, reports and spreadsheets

Search and filter records, attach files, and import or export CSV and Excel files. Turn the data into charts and PDF reports, with Thai text supported. The interface is available in English and Thai.

### Your server, your data

Run Formalys on your own Linux server, with or without Docker. There is no separate database server to look after. Back up from the browser, install signed updates and roll back when you need to. Records stay on your server unless you export them, connect an outside service or turn on an AI provider.

## What you can build

Formalys fits work that has records, rules and people with different rights, for example:

- Purchase requests and internal request forms
- Inventory, asset and equipment registers
- Customer, supplier and contract records
- Job, service and maintenance tracking
- Internal tools that replace shared spreadsheets

These are ideas to build, not ready-made templates.

## Who it is for

- **Organizations** that want internal business software on their own server
- **Developers and IT teams** that want to skip rebuilding sign-in, permissions and audit for every project
- **Software partners** that adapt one app for several customers and keep each customer's changes in a separate layer
- **Individuals** who have outgrown a spreadsheet

## Find what you need

| I want to | Go to |
|---|---|
| Install Formalys and check the requirements | [Installation](docs/install.md) |
| Look up a command | [Commands](docs/commands.md) |
| Change an app by describing it | [AI chat in the Designer](docs/ai-chat.md) |
| Ask questions about records | [AI assistant](docs/ai-assistant.md) |
| Connect Claude Code, Codex or another AI tool | [AI tools](docs/ai-tools.md) |
| Protect and restore my data | [Backups and restore](docs/backups.md) |
| Put Formalys on my own domain | [Public access](docs/public-access.md) |
| Move to a newer version | [Upgrades](docs/upgrades.md) |
| See what changed and what is next | [Changelog](CHANGELOG.md) and [roadmap](ROADMAP.md) |
| Browse everything | [Documentation index](docs/README.md) |

## Frequently asked questions

### Is Formalys free to use?

Yes. Formalys is open source under the [MIT License](LICENSE), which allows commercial use. The included Inter and IBM Plex Sans Thai fonts use the [SIL Open Font License](web/assets/fonts/SOURCES.txt). If you connect an AI provider, that provider may charge you.

### Do I need to know how to code?

Not to get started. You build tables, forms and permissions in the browser. Rules the Designer does not cover are written in JavaScript, and you can ask AI to draft them for you to review.

### Can I host it myself?

Yes. Formalys is made to run on your own Linux server. [Installation](docs/install.md) lists what the server needs.

### Do I have to use AI?

No. Every AI feature is off until you connect a provider or create an AI token, and Formalys works without it.

### Can I upgrade from version 0.x?

No. The 1.x line needs a fresh installation and does not read 0.x data. Updates between 1.x releases keep your records and settings. See [Upgrades](docs/upgrades.md).

## Take part

Found a problem or have an idea? [Open an issue](https://github.com/emu479p01/formalys/issues). If Formalys is useful to you, a star on GitHub helps other people find it.
