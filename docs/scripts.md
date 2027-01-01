# Scripts and functions

[Documentation index](README.md)

Business code of an app runs in an isolated runtime. It works with records through the objects Formalys gives it and reaches nothing else: no network, files, processes or server objects. This page lists what differs from a browser or Node.js, for people who write scripts or move them from another system.

## Contents

- [When code is checked](#when-code-is-checked)
- [How much code](#how-much-code)
- [Not available](#not-available)
- [Function parameters and query](#function-parameters-and-query)
- [Events and hooks](#events-and-hooks)
- [Read-only fields](#read-only-fields)
- [Check an address with URL](#check-an-address-with-url)

## When code is checked

The preview of a change or a package import loads the code before anyone can confirm. Code that does not load is a blocking error with the name of the script or function, the line and the reason. The check loads the code; it does not run your functions. If the check itself cannot run, the message says so and nothing is changed: try again.

The check does not make other people's saves wait. If the application or your rights changed meanwhile, nothing is stored: open the preview again.

## How much code

| | Limit |
|---|---|
| Script code of one instance, all apps together | 100 MiB |
| One package file | 50 MiB |
| Processor time of one save or function call | 2 s |

Code above the limit is refused in the preview, with its present size.

The code of a function loads when the function is first used in a call, so many functions cost a save nothing. Scripts register events and hooks, so a worker loads all of them. From 1 MiB of scripts, Formalys keeps two loaded workers ready. Each serves one call and is then replaced. From that size it also remembers what the scripts listen to, and a save that no script listens to loads no worker.

Register events and hooks unconditionally. A registration that depends on the time or on other data is seen only when a worker loads.

Measured on a server with 4 cores:

| Scripts, without functions | A worker loads in | Memory of one worker |
|---|---|---|
| 1 MiB | 0.1 s | 8 MiB |
| 10 MiB | 0.8 s | 43 MiB |
| 50 MiB | 4 s | 202 MiB |
| 100 MiB | 8 s | 398 MiB |

- **Saves** in an instance with 95 MiB of scripts took under 0.1 s with a ready worker. Without one, a save that a script listens to waits for the load, and such saves queue one at a time. Other requests do not wait for that load.
- **After a start or a publication** that changes scripts, functions, tables or applications, every save waits until Formalys knows again what the scripts listen to. A save made during a publication can wait for two loads: about 11 seconds with 48 MiB.
- **Memory:** plan for up to seven workers at once: three for asynchronous functions, one for events and other functions, one for the check of a preview and two kept ready. With 100 MiB of scripts that is about 2.8 GiB. Around a publication it can briefly be more.
- **Importing** a package of about 48 MiB into an instance that already held as much took about 45 seconds for the preview and 35 for the confirmation. The server prepares both without blocking the database, one large change at a time. Import large packages at a quiet time.

Put business code into functions where you can, and keep scripts small.

## Not available

`require`, `process`, `module`, `exports`, `import`, `fetch`, `XMLHttpRequest`, `WebSocket`, `fs`, `Buffer`, `setTimeout`, `setInterval`, `Intl`, `TextEncoder`, `TextDecoder`, `structuredClone`, `crypto`, `eval`, `Function` and `globalThis`.

The same words are allowed where they only name something: after a dot, as in `row.process`, as a key or method in `{ module: 1, process() {} }`, in quoted text and in regular expressions.

Text functions that depend on a language, such as `toLocaleString` and `localeCompare`, stop with an error.

## Function parameters and query

A function can say what it needs. The form button, the function page and programs then all follow the same definition, and the server checks every call before the function starts. All three settings are optional.

| Setting | Meaning |
|---|---|
| `parameters` | Values the caller gives: `name`, `label`, `help`, `type`, `required`, `default`. Types: `string`, `text`, `int`, `real`, `boolean`, `date`, `datetime`, `enum` (with `enumName`) and `reference` (with `table`) |
| `recordTable` | The function works on one record of this table. `recordId` is then required |
| `query` | A `table` and `filters` (`field`, `op`, `value`) that choose records. People can change the filters before they run the function, except those with `locked: true`. A filter without a value only offers its field |

```json
{
  "kind": "function",
  "name": "SALES_Reject",
  "recordTable": "SALES_Order",
  "parameters": [
    { "name": "reason", "label": "Reason", "type": "text", "required": true }
  ],
  "code": "const order = ctx.find('SALES_Order', args.recordId);\norder.set('status', 3).set('reason', args.reason).update();\nreturn { message: 'Rejected' };"
}
```

**On a form:** a function button asks for the parameters, or only for a confirmation, and runs the function with the open record. The function gets its id as `args.recordId` and `args.id`. A new or changed record must be saved first. Afterwards the form shows the record as it is now.

**With a query:** `args.query` holds the filters that apply. Use it like any other query:

```js
for (const order of ctx.selectQuery(args.query).orderBy('id')) {
  order.set('status', 2).update();
}
```

Operators are `=`, `!=`, `>`, `>=`, `<`, `<=`, `LIKE` and `IN`. A locked filter always applies; filters of the caller come on top of it and can only narrow the result. Table rights and row scope apply as in `ctx.select`.

**What the server refuses:** a missing required value, a wrong type, an unknown enum value, a record the caller cannot read and, as soon as a function declares one of the three settings, any argument it does not know. A function that declares none gets its arguments unchecked, as before.

A value that passed these checks is still input from a person or program. Whether this order may be rejected now is a rule your function must check.

Programs call the same functions with a [function token](api-access.md#run-a-function).

## Events and hooks

Register them in a script. They then apply to every save: forms, drafts, imports, functions and programs.

```js
kernel.events.on('SALES_Line', 'onInserted', (e) => {
  const order = e.ctx.find('SALES_Order', e.record.get('orderId'));
  order.set('total', order.get('total') + e.record.get('amount')).update();
});
```

| Event | When | `e.cancel(reason)` |
|---|---|---|
| `onValidating` | before a record is checked, on create and change | yes |
| `onInserting`, `onInserted` | before and after a record is created | only before |
| `onUpdating`, `onUpdated` | before and after a record is changed | only before |
| `onDeleting`, `onDeleted` | before and after a record is deleted | only before |

A handler gets `e.table`, `e.event`, `e.record`, `e.ctx` and `e.cancel`. Values it sets on `e.record` in a before event are saved.

`kernel.hooks.register(table, { initValue, validateWrite, validateDelete })` adds three hooks: `initValue(record, ctx)` fills a new record, and the other two refuse a save or a deletion when they return `false`.

- Handlers and hooks must be synchronous.
- A save, or a call of a transactional function, is one transaction together with everything it causes. An async function commits each `ctx.tts` on its own: what it committed stays when it fails later.
- Everything a save or function call causes shares one `ctx`. A value you set on it, such as `ctx.skipCheck = true`, is seen by the handlers of that call and is gone in the next.
- A function may go on with a record that a handler of the same call changed: `update()` writes only the fields the function set. A change made by somebody else is still refused as a conflict.
- `kernel.events.on` inside a function lasts for the rest of that call. A rule that must always apply belongs in a script.

## Read-only fields

These settings close a field to people. A value sent by a form, the API, a draft, an import or an AI proposal is then refused:

| Setting | Closed when |
|---|---|
| `readOnly: true` | creating and changing a record |
| `allowEditOnCreate: false` | creating a record |
| `allowEdit: false` | changing a record |

A script or function may set it with `insert()` and `update()`, for example to fill a document number or a status.

Table rights, row scope, encrypted-field rules, type checks and event handlers still apply to what a script writes.

A function that writes a value it got from its caller must check that value itself. Formalys cannot tell that the value came from a person.

## Check an address with URL

`URL` and `URLSearchParams` take an address apart in memory. They never open it, and an address that parses is not permission to call it: requests to other services keep their own rules.

```js
function isWebAddress(value) {
  if (!URL.canParse(value)) return false;
  return ['http:', 'https:'].includes(new URL(value).protocol);
}
```

| | Available |
|---|---|
| `URL` | `new URL(input, base)`, `URL.canParse(input, base)`, `href`, `origin`, `protocol`, `username`, `password`, `host`, `hostname`, `port`, `pathname`, `search`, `hash`, `searchParams`, `toString()`, `toJSON()` |
| `URLSearchParams` | `new URLSearchParams(text)`, `get`, `getAll`, `has`, `size`, `keys`, `values`, `entries`, `forEach`, `for...of`, `toString()` |

Differences from the web standard:

- Text that is no address throws `TypeError`, as in the standard. So does text of more than 8192 characters.
- Both objects are read-only. Setting a part, or calling `append`, `set`, `delete` or `sort`, stops with an error. Build a new address instead.
- `URLSearchParams` takes a text, not an object or a list.

**Moving older code:** code that only reads the parts of an address works as it is. Replace code that changes them by code that builds the new text.
