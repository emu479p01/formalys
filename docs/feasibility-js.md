# Feasibility: isolated JavaScript for scripts and functions

P0 spike for decision D7 of the 1.0.0 plan. Code: `crates/formalys-js/`.
Reference: EmuFramework 1.4.8, commit `767906e`.

## Verdict

**D7 is feasible on Linux x86_64.** An embedded QuickJS engine (`rquickjs` 0.15)
in a sandboxed child process reproduced Emu's script and function contracts in
every scenario tried, and builds as a static musl binary. Node is not needed at
run time. No finding forces a change to D7.

This proves the runtime, not the feature. The data layer in the tests is an
in-memory stand-in, and the product does not call the crate yet.

## Shape

| Part | Role |
|---|---|
| Parent (`Worker`) | Owns data, transactions, limits and the caller's policy (through the `Host` trait) |
| Child (`worker_main`) | One QuickJS runtime. Sends requests over stdin/stdout and can do nothing else |
| `prelude.js` | `kernel`, `ctx`, records, queries, hooks, events, `next`, inside the engine |

A write made by a script goes to the parent, and the parent calls back into the
same worker to run hooks and events, up to a nesting limit. The script's record
object stays the same object throughout, as in Emu.

The product starts its own binary with a hidden argument that calls
`formalys_js::worker_main()` before any thread exists.

## Evidence

### Same answers as Emu

`tests/fixtures/scenarios.json` holds 26 scenarios. `tests/oracle/emu.mts` ran
them on the real Emu `Kernel` and recorded its answers in
`emu-expected.json`; `tests/emu_contract.rs` requires the same results and error
messages from the worker. Load errors are compared by artifact kind and name.
Some scripts are taken verbatim from Emu's tests and designer templates (the
oracle checks this); one has its table renamed, and the others were written to
cover a contract.

Covered:

- `next`: exactly once, twice, never, default arguments, three extensions in
  layer order, whole-chain rollback, synchronous and async.
- A higher layer replaces a function; a function replaces a script action.
- Three hooks and seven events in order, cancellable pre-events, refusal to
  cancel post-events, `false` validators, rollback after a post-event failure.
- Async or promise-returning lifecycle handlers are refused.
- Script order: layer, then name as `localeCompare` sorts it, each extension
  after its base. Name order is also checked against Node on 600 names.
- `newRecord`, defaults, record proxy, queries, nested `tts`, audit aliases,
  script-only bindings such as `ValidationError`.
- A `Date`, `NaN` or object in a field is refused with Emu's message instead of
  being converted on the way to the parent.

Emu's own test suite (593 cases) was not run or mapped here; that is P13.

### Isolation and limits

`tests/sandbox.rs` (27 tests):

| Attempt | Result |
|---|---|
| Open or create a file, TCP or Unix socket, exec, fork, thread, signal another process, ptrace, executable memory | Kernel kills the process (`SIGSYS`), tried from native code inside the sandbox |
| Inherited descriptors, environment | Closed; only `TZ` is passed |
| Seccomp cannot be installed | Worker refuses to start |
| Endless loop, loop inside `catch`, promise loops, catastrophic regular expression | CPU limit; cannot be caught |
| Native loop that never checks the limit | Parent kills it at the elapsed-time limit |
| Memory, recursion, nesting, host-call flood, oversized output, log flood | Bounded |
| Writes after a transactional function returned | Refused and rolled back |
| HTTP or e-mail inside a transaction or hook | Refused |
| Permission refusal from the host | `SecurityError`, request rolled back |

A failed request leaves no open transaction. A worker that broke a limit, or
whose async function never settled, is discarded.

### Builds run

All 30 tests passed in each of: glibc debug, glibc release, and static musl
release (`x86_64-unknown-linux-musl`, `file` reports "statically linked",
worker binary 1.76 MB). Debug and release glibc were then repeated 8 times each
without a failure. Formatting is clean and Clippy with `-D warnings` passes. In a
copy of the repository with the crate added to the workspace,
`cargo test -p formalys-js` and `cargo clippy --workspace --all-targets` passed.

Measured once on the 4-core development machine, static musl release:

| Measure | Value |
|---|---|
| Start a worker and load a small program | 3.3 ms |
| Function call that returns its arguments | 64 µs |
| Function with one insert through 4 handlers | 0.57 ms |
| Worker resident memory after 1,000 calls | 2.1 MB |

The insert figure excludes real database work.

## Behaviour that differs from Emu

Loud (an error at run time):

- Not present: `require`, `process`, `fs`, `Buffer`, `fetch`, `setTimeout`,
  `setInterval`, `Intl`, `URL`, `TextEncoder`, `structuredClone`, `crypto`;
  `import()` loads nothing.
- Raise `ScriptUnsupportedError`: `toLocaleString` and its date forms,
  `localeCompare`, a locale argument to `toLocale*Case`, `ctx.policy`,
  `ctx.registry`, and any `kernel` member other than `actions`, `events`,
  `hooks`.
- HTTP and e-mail work only in async functions, outside `ctx.tts` and hooks.
  Emu also lets transactional code start them.

Quiet, so P6 and the import check must account for them:

- HTTP and e-mail calls run one after another, even under `Promise.all`.
- A failed HTTP or e-mail promise that nothing awaits is dropped.
- Global variables live in one worker. A pool will not share them.
- Parsing of non-ISO date strings, `Date.toString()` text and built-in error
  messages come from QuickJS, not V8.
- Without `/usr/share/zoneinfo` in the image, local time is UTC.

## Not done

- Import-time scan that reports unsupported calls by artifact and line.
- ISV licence write guard per owning app (Emu's `guardWrite`).
- Real HTTP (address pinning, redirects, size limits) and SMTP.
- Worker pool: one worker serves one request at a time.
- Route behaviour: 404 for an unknown action (`Worker::actions`), `{ ok: true }`
  for an empty result, image checks.
- Real SQLite pipeline, policy object and encrypted fields end to end.

## Limits of this evidence

- x86_64 only. aarch64 was not built.
- The musl build used Zig as C compiler and linker, with
  `-C link-self-contained=no`. CI uses `musl-gcc`, which is **not tested**.
- Not run in a container, as root, or on an older kernel. `close_range` needs
  Linux 5.9; on older kernels the worker refuses to start.
- The system call list matches these engine and C library versions. A version
  bump can add a call, which kills the worker; run the tests on both targets.
- Debug builds of the engine use much more stack: about 18 nesting levels
  against about 600 in release, with the default 4 MiB.

## Integration notes

- The root `Cargo.toml` needs `members = ["crates/formalys-js"]`, and
  `Cargo.lock` then gains `rquickjs` and `seccompiler`. Until then the crate
  cannot build in place.
- CI needs `--workspace` (or `-p formalys-js`); plain `cargo test` at the root
  runs only the root package.
- The crate builds C code (QuickJS), so the musl job needs its C compiler set,
  as it already does for SQLite.

## Reproduce

```sh
cargo test -p formalys-js
cargo test -p formalys-js --release --target x86_64-unknown-linux-musl

# Development only: refresh the reference answers (Node 24, Emu checkout).
cd crates/formalys-js
EMU=/path/to/emu-framework "$EMU/node_modules/.bin/tsx" tests/oracle/emu.mts
node tests/oracle/names.mjs
```
