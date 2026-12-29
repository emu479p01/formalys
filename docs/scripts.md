# Scripts and functions

[Documentation index](README.md)

Business code of an app runs in an isolated runtime. It works with records through the objects Formalys gives it and reaches nothing else: no network, files, processes or server objects. This page lists what differs from a browser or Node.js, for people who write scripts or move them from another system.

## Contents

- [When code is checked](#when-code-is-checked)
- [Not available](#not-available)
- [Read-only fields](#read-only-fields)
- [Check an address with URL](#check-an-address-with-url)

## When code is checked

The preview of a change or a package import loads the code before anyone can confirm. Code that does not load is a blocking error with the name of the script or function, the line and the reason. The check loads the code; it does not run your functions. If the check itself cannot run, the message says so and nothing is changed: try again.

## Not available

`require`, `process`, `module`, `exports`, `import`, `fetch`, `XMLHttpRequest`, `WebSocket`, `fs`, `Buffer`, `setTimeout`, `setInterval`, `Intl`, `TextEncoder`, `TextDecoder`, `structuredClone`, `crypto`, `eval`, `Function` and `globalThis`.

The same words are allowed after a dot, as in `row.process`, as the key in `{ module: 1 }`, and in quoted text. Elsewhere the check refuses the word itself, also where JavaScript would allow it: a method written as `{ process() {} }` or a regular expression such as `/process/`. Write `{ process: function () {} }` or `new RegExp('process')` instead.

Text functions that depend on a language, such as `toLocaleString` and `localeCompare`, stop with an error.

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
