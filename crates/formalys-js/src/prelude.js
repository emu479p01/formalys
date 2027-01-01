// Runs once inside the sandboxed worker. `io` and every helper stay in this
// closure: script code cannot see the pipes. The parent trusts nothing sent
// from here; it applies the caller's policy to each request itself.
(function (io, programJson) {
  const { parse, stringify } = JSON;
  const AsyncFunction = Object.getPrototypeOf(async function () {}).constructor;
  const PlainFunction = Function;
  const { apply, setPrototypeOf } = Reflect;
  const program = parse(programJson);
  const tables = new Map(program.tables.map((t) => [t.name, t]));
  const LOG_LINES = 100;
  const LOG_CHARS = 1000;

  // ---- errors ----
  class ValidationError extends Error {}
  class SecurityError extends Error {}
  class ScriptUnsupportedError extends Error {}
  class DataEventCancelled extends Error {
    constructor(table, event, reason) {
      super(`${table}.${event} cancelled: ${reason}`);
      this.table = table;
      this.event = event;
    }
  }
  const classes = { ValidationError, SecurityError, ScriptUnsupportedError, TypeError, RangeError, SyntaxError, ReferenceError };
  for (const c of [ValidationError, SecurityError, ScriptUnsupportedError, DataEventCancelled]) c.prototype.name = c.name;

  const thrown = new Map();
  let tokens = 0;
  function encodeError(error) {
    const token = ++tokens;
    thrown.set(token, error);
    let name = 'Error';
    let message;
    // The engine throws a bare null when no memory is left for an error object.
    if (error === null) return { name: 'InternalError', message: 'out of memory, or the script threw null', token };
    try {
      name = String((error && error.constructor && error.constructor.name) || 'Error');
      message = String(error && error.message !== undefined ? error.message : error);
    } catch (_) {
      message = 'unprintable error';
    }
    return { name, message: message.slice(0, 4000), token };
  }
  function decodeError(error) {
    if (error.token !== undefined && thrown.has(error.token)) return thrown.get(error.token);
    if (error.name === 'DataEventCancelled') return Object.assign(new Error(error.message), { name: error.name });
    const Class = classes[error.name] || Error;
    return new Class(error.message);
  }

  // ---- behaviour that differs from Node must fail loudly ----
  const unsupported = (what) => () => {
    throw new ScriptUnsupportedError(`${what} is not available in the isolated script runtime`);
  };
  for (const [object, names] of [
    [Object.prototype, ['toLocaleString']],
    [Array.prototype, ['toLocaleString']],
    [Number.prototype, ['toLocaleString']],
    [BigInt.prototype, ['toLocaleString']],
    [Date.prototype, ['toLocaleString', 'toLocaleDateString', 'toLocaleTimeString']],
    [String.prototype, ['localeCompare']],
  ]) {
    for (const name of names) {
      Object.defineProperty(object, name, { value: unsupported(name), writable: true, configurable: true });
    }
  }

  // Without a locale these match Node; with one the engine would ignore it.
  for (const name of ['toLocaleUpperCase', 'toLocaleLowerCase']) {
    const plain = String.prototype[name];
    const refuse = unsupported(`${name} with a locale`);
    Object.defineProperty(String.prototype, name, {
      value(...locale) { return locale.length ? refuse() : plain.call(this); },
      writable: true,
      configurable: true,
    });
  }

  let logs = [];
  const log = (...parts) => {
    if (logs.length >= LOG_LINES) return;
    logs.push(parts.map((p) => {
      try { return typeof p === 'string' ? p : stringify(p) ?? String(p); } catch (_) { return '[unprintable]'; }
    }).join(' ').slice(0, LOG_CHARS));
  };
  globalThis.console = Object.freeze({ log, info: log, warn: log, error: log, debug: log });

  // ---- URL: parsing only, done in memory by the worker ----
  // Scripts share one global, so what one of them could replace is taken here.
  const URL_CHARS = 8192;
  const Str = String;
  const wellFormed = String.prototype.toWellFormed;
  function urlText(value) {
    const text = apply(wellFormed, Str(value), []);
    if (text.length > URL_CHARS) throw new TypeError(`URL is longer than ${URL_CHARS} characters`);
    return text;
  }
  const readOnly = (what) => {
    throw new ScriptUnsupportedError(`${what} cannot be changed in the isolated script runtime; build a new URL`);
  };

  // Marks the query of a parsed URL, which the script did not write: encoding may
  // have made it longer than the limit for text a script supplies.
  const PARSED = Symbol('parsed');
  class URLSearchParams {
    #pairs;
    #text;
    constructor(init = '', origin) {
      if (typeof init !== 'string') {
        throw new ScriptUnsupportedError('URLSearchParams takes a query string in the isolated script runtime');
      }
      const { pairs, text } = parse(io.query(origin === PARSED ? init : urlText(init)));
      this.#pairs = pairs;
      this.#text = text;
    }
    get size() { return this.#pairs.length; }
    get(name) {
      const key = Str(name);
      for (const pair of this.#pairs) if (pair[0] === key) return pair[1];
      return null;
    }
    getAll(name) {
      const key = Str(name);
      const out = [];
      for (const pair of this.#pairs) if (pair[0] === key) out[out.length] = pair[1];
      return out;
    }
    has(name, value) {
      if (value === undefined) return this.get(name) !== null;
      const key = Str(name);
      const wanted = Str(value);
      for (const pair of this.#pairs) if (pair[0] === key && pair[1] === wanted) return true;
      return false;
    }
    *entries() { for (const [name, value] of this.#pairs) yield [name, value]; }
    *keys() { for (const [name] of this.#pairs) yield name; }
    *values() { for (const [, value] of this.#pairs) yield value; }
    [Symbol.iterator]() { return this.entries(); }
    forEach(callback, self) { for (const [name, value] of this.#pairs) apply(callback, self, [value, name, this]); }
    toString() { return this.#text; }
    append() { readOnly('URLSearchParams'); }
    set() { readOnly('URLSearchParams'); }
    delete() { readOnly('URLSearchParams'); }
    sort() { readOnly('URLSearchParams'); }
  }

  class URL {
    #parts;
    #query = null;
    constructor(input, base) {
      const json = io.url(urlText(input), base === undefined ? null : urlText(base));
      if (!json) throw new TypeError('Invalid URL');
      this.#parts = parse(json);
    }
    static canParse(input, base) {
      try { new URL(input, base); return true; } catch (error) {
        if (error instanceof TypeError) return false;
        throw error;
      }
    }
    get href() { return this.#parts.href; }
    get origin() { return this.#parts.origin; }
    get protocol() { return this.#parts.protocol; }
    get username() { return this.#parts.username; }
    get password() { return this.#parts.password; }
    get host() { return this.#parts.host; }
    get hostname() { return this.#parts.hostname; }
    get port() { return this.#parts.port; }
    get pathname() { return this.#parts.pathname; }
    get search() { return this.#parts.search; }
    get hash() { return this.#parts.hash; }
    get searchParams() { return this.#query ??= new URLSearchParams(this.#parts.search, PARSED); }
    set href(_) { readOnly('URL.href'); }
    set origin(_) { readOnly('URL.origin'); }
    set protocol(_) { readOnly('URL.protocol'); }
    set username(_) { readOnly('URL.username'); }
    set password(_) { readOnly('URL.password'); }
    set host(_) { readOnly('URL.host'); }
    set hostname(_) { readOnly('URL.hostname'); }
    set port(_) { readOnly('URL.port'); }
    set pathname(_) { readOnly('URL.pathname'); }
    set search(_) { readOnly('URL.search'); }
    set hash(_) { readOnly('URL.hash'); }
    set searchParams(_) { readOnly('URL.searchParams'); }
    toString() { return this.#parts.href; }
    toJSON() { return this.#parts.href; }
  }

  for (const Class of [URL, URLSearchParams]) {
    Object.freeze(Class.prototype);
    Object.defineProperty(globalThis, Class.name, { value: Object.freeze(Class) });
  }

  // ---- parent calls ----
  let request = null; // the running request
  function host(op, params) {
    if (!request) throw new ScriptUnsupportedError('Data and services are only available while a request is running');
    if (request.closed) {
      request.late = op;
      throw new ValidationError(`'${op}' was called after the transactional function returned`);
    }
    io.send(stringify({ t: 'host', op, params }));
    for (;;) {
      const frame = parse(io.recv());
      if (frame.t === 'reply') {
        if (frame.ok) return frame.value;
        throw decodeError(frame.error);
      }
      dispatchAndReply(frame);
    }
  }

  // ---- contracts shared with Emu ----
  function assertSynchronous(result, label) {
    if (result && typeof result.then === 'function') {
      void Promise.resolve(result).catch(() => undefined);
      throw new ValidationError(label + ': async lifecycle handlers are not supported');
    }
  }
  // The async actions, kept where a script cannot change the answer: it may
  // freeze or change an action's function, and replace the methods of WeakSet.
  const asyncActions = new WeakSet();
  const { add: addAsync, has: isAsync } = WeakSet.prototype;
  function rejectAsync(fn, label) {
    if (apply(isAsync, asyncActions, [fn]) || fn.constructor.name === 'AsyncFunction') throw new ValidationError(label + ': async lifecycle handlers are not supported');
  }

  const PRE_EVENTS = ['onValidating', 'onInserting', 'onUpdating', 'onDeleting'];
  const handlers = new Map();
  // Told to the parent after loading. A list of its own, so that it does not
  // depend on methods a script may replace.
  const listened = { events: [], hooks: [] };
  const events = Object.freeze({
    on(table, event, handler) {
      rejectAsync(handler, table + '.' + event);
      const key = `${table}.${event}`;
      if (!handlers.has(key)) handlers.set(key, []);
      handlers.get(key).push(handler);
      listened.events[listened.events.length] = key;
    },
  });
  const hookSets = new Map();
  const hooks = Object.freeze({
    register(table, set) {
      for (const [name, fn] of Object.entries(set)) if (fn) rejectAsync(fn, table + '.' + name);
      if (!hookSets.has(table)) hookSets.set(table, []);
      hookSets.get(table).push(set);
      listened.hooks[listened.hooks.length] = `${table}`;
    },
  });
  // A function whose code was not sent with the program is fetched and compiled
  // when it is first called or asked for by name. The map always holds the one
  // function object that does that, so every way of reading it gives the same
  // one, the methods of Map work and listing loads none.
  const unloaded = new WeakMap();
  function later(name) {
    let compiled;
    const load = () => (compiled ??= fetchFunction(name));
    const handler = (ctx, args, s) => load()(ctx, args, s);
    unloaded.set(handler, load);
    return handler;
  }
  // Records the mode of an action before a script can read its function.
  function register(name, handler, mode) {
    if (mode === 'async') {
      apply(addAsync, asyncActions, [handler]);
      setPrototypeOf(handler, AsyncFunction.prototype);
    }
    actions.set(name, handler);
    modes.set(name, mode);
  }
  class Actions extends Map {
    get(name) {
      const value = super.get(name);
      unloaded.get(value)?.();
      return value;
    }
  }
  const actions = new Actions();

  // ---- records and queries ----
  const ALIASES = { sys_createdBy: 'createdBy', sys_createdAt: 'createdAt', sys_modifiedBy: 'modifiedBy', sys_modifiedAt: 'modifiedAt' };
  const SYSTEM_FIELDS = ['id', 'createdAt', 'createdBy', 'modifiedAt', 'modifiedBy', ...Object.keys(ALIASES)];
  const storageField = (name) => (Object.prototype.hasOwnProperty.call(ALIASES, name) ? ALIASES[name] : name);
  function tableNamed(name) {
    const table = tables.get(name);
    if (!table) throw new ValidationError(`Unknown table '${name}'`);
    return table;
  }
  function assertField(table, name) {
    if (!SYSTEM_FIELDS.includes(name) && !table.fields.some((f) => f.name === name)) {
      throw new ValidationError(`Table '${table.name}' has no field '${name}'`);
    }
  }

  // JSON would silently turn a Date into text and NaN into null, so refuse
  // what the data layer could no longer recognise. Messages follow Emu.
  function assertStorable(table, name, value) {
    const kind = typeof value;
    if (value === null || value === undefined || kind === 'string' || kind === 'boolean' || Number.isFinite(value)) return;
    const type = table.fields.find((f) => f.name === name)?.type;
    const label = `${table.name}.${name}`;
    if (['int', 'real', 'enum', 'reference'].includes(type)) {
      if (kind !== 'number') {
        throw new ValidationError(`${label} expects ${type === 'reference' ? 'a numeric record id' : 'a number'}; received '${String(value)}'`);
      }
      throw new ValidationError(`${label} expects a valid ${type}`);
    }
    if (['string', 'date', 'datetime'].includes(type)) throw new ValidationError(`${label} expects text; received ${kind}`);
    throw new ValidationError(`${label} cannot store this ${kind}`);
  }
  function assertBindable(value) {
    if (value === null || ['string', 'boolean', 'bigint'].includes(typeof value) || Number.isFinite(value) || Number.isNaN(value)) return;
    throw new TypeError('SQLite3 can only bind numbers, strings, bigints, buffers, and null');
  }

  // One `ctx` for a function call or save and everything it causes. A worker
  // serves one request, so nothing on it reaches another.
  let shared = null;
  const context = (user) => (shared ??= new DataContext(user));

  let records = new Map(); // handle -> record of the running request
  let handles = 0;

  // ---- what a rollback takes back ----
  // A script's object outlives the transaction level it was used in. It must not
  // write to another row that got its id, or on top of a version that was rolled back.
  // (A rolled back insert frees its id for the next one.)
  const GONE = 'This record was rolled back. Load it again before changing it.';
  let clock = 0; // orders loads against rollbacks and deletes
  let levels = []; // open `tts` and write levels
  const stale = new Map(); // row -> [after, upTo] pairs of load times that no longer fit it
  const rowKey = (table, id) => `${table.name}:${id}`;
  const openLevel = () => levels.push({ start: clock, saved: new Map(), wrote: new Set() });
  function spoil(key, after) {
    if (!stale.has(key)) stale.set(key, []);
    stale.get(key).push([after, ++clock]);
  }
  function closeLevel(failed) {
    const level = levels.pop();
    const parent = levels[levels.length - 1];
    if (failed) {
      for (const key of level.wrote) spoil(key, level.start);
      for (const [record, state] of level.saved) record.restore(state);
    } else if (parent) {
      for (const [record, state] of level.saved) if (!parent.saved.has(record)) parent.saved.set(record, state);
      for (const key of level.wrote) parent.wrote.add(key);
    }
  }

  class Record {
    #ctx;
    #loaded = 0;
    #dead = false; // inserted in a level that was rolled back
    #values = new Map();
    #changed = new Set(); // fields set by script since the last load or save
    #handle = null;
    constructor(ctx, table) {
      this.#ctx = ctx;
      this.table = table;
      const self = this;
      this.f = new Proxy({}, {
        get: (_t, prop) => self.get(prop),
        set: (_t, prop, value) => { self.set(prop, value); return true; },
        has: (_t, prop) => SYSTEM_FIELDS.includes(prop) || table.fields.some((f) => f.name === prop),
        ownKeys: () => [...SYSTEM_FIELDS, ...table.fields.map((f) => f.name)],
        getOwnPropertyDescriptor: () => ({ enumerable: true, configurable: true }),
      });
    }
    get id() { return this.#values.get('id') ?? null; }
    // The host decides which encrypted values exist here: only fields the
    // Master Admin named for this function. Any other encrypted field reads as null.
    get(field) {
      assertField(this.table, field);
      return this.#values.get(storageField(field)) ?? null;
    }
    // The host refuses a non-null write to an encrypted field that is not named.
    set(field, value) {
      assertField(this.table, field);
      this.#values.set(storageField(field), value);
      this.#changed.add(storageField(field));
      return this;
    }
    setMany(data) { for (const [k, v] of Object.entries(data)) this.set(k, v); return this; }
    toObject() {
      const out = {};
      for (const name of SYSTEM_FIELDS) out[name] = this.get(name);
      for (const f of this.table.fields) out[f.name] = this.get(f.name);
      return out;
    }
    insert() { return this.#write('insert'); }
    update() { return this.#write('update'); }
    delete() { this.#write('delete'); }
    #write(op) {
      if (this.#handle === null || records.get(this.#handle) !== this) {
        this.#handle = ++handles;
        records.set(this.#handle, this);
      }
      const id = this.id;
      if (op !== 'insert' && (this.#dead || (id !== null
          && stale.get(rowKey(this.table, id))?.some(([after, upTo]) => this.#loaded > after && this.#loaded <= upTo)))) {
        throw new ValidationError(GONE);
      }
      const request = { table: this.table.name, handle: this.#handle, values: this.dump() };
      if (op === 'update') request.changed = [...this.#changed];
      openLevel();
      levels[levels.length - 1].saved.set(this, {
        values: new Map(this.#values),
        changed: new Set(this.#changed),
        loaded: this.#loaded,
        dead: this.#dead || op === 'insert',
      });
      let done = false;
      try {
        const reply = host(op, request);
        if (op !== 'delete') {
          this.load(reply.values);
          this.#changed.clear();
          this.#dead = false;
          levels[levels.length - 1].wrote.add(rowKey(this.table, this.id));
        }
        done = true;
      } finally {
        closeLevel(!done);
      }
      return this;
    }
    // Internal: back to the state before the first write of a rolled back level.
    // What the script set after its last write stays.
    restore(state) {
      const later = [...this.#changed].map((name) => [name, this.#values.get(name)]);
      this.#values = new Map(state.values);
      this.#changed = new Set(state.changed);
      for (const [name, value] of later) {
        this.#values.set(name, value);
        this.#changed.add(name);
      }
      this.#loaded = state.loaded;
      this.#dead = state.dead;
    }
    // Internal: exchange stored values with the parent.
    dump() {
      for (const [name, value] of this.#values) assertStorable(this.table, name, value);
      return Object.fromEntries(this.#values);
    }
    load(values) {
      for (const [k, v] of Object.entries(values)) this.#values.set(k, v);
      this.#loaded = ++clock;
      return this;
    }
    adopt(handle) { this.#handle = handle; records.set(handle, this); }
  }

  class Query {
    #ctx;
    #spec;
    constructor(ctx, table) {
      this.#ctx = ctx;
      this.table = table;
      this.#spec = { table: table.name, conditions: [], order: [] };
    }
    #queryable(name) {
      assertField(this.table, name);
      if (this.table.fields.find((f) => f.name === name)?.encrypted) {
        throw new ValidationError(`${this.table.name}.${name}: encrypted fields cannot be filtered, searched, or sorted`);
      }
    }
    where(field, op, value) {
      this.#queryable(field);
      if (!['=', '!=', '>', '>=', '<', '<=', 'LIKE', 'IN'].includes(op)) throw new ValidationError(`Unsupported operator '${op}'`);
      for (const item of op === 'IN' && Array.isArray(value) ? value : [value]) assertBindable(item);
      this.#spec.conditions.push({ field: storageField(field), op, value });
      return this;
    }
    whereEq(fields) { for (const [f, v] of Object.entries(fields)) this.where(f, '=', v); return this; }
    search(fields, value) {
      for (const f of fields) this.#queryable(f);
      if (fields.length > 0 && value.trim()) this.#spec.search = { fields: fields.map(storageField), value: value.trim() };
      return this;
    }
    orderBy(field, dir = 'asc') {
      this.#queryable(field);
      this.#spec.order.push({ field: storageField(field), dir: dir === 'desc' ? 'desc' : 'asc' });
      return this;
    }
    limit(n, offset = 0) {
      const whole = (v) => (Number.isFinite(v) ? Math.max(0, Math.floor(v)) : 0);
      this.#spec.limit = whole(n);
      this.#spec.offset = whole(offset);
      return this;
    }
    #rows(spec) {
      return host('query', spec).map((values) => new Record(this.#ctx, this.table).load(values));
    }
    toArray() { return this.#rows(this.#spec); }
    [Symbol.iterator]() { return this.toArray()[Symbol.iterator](); }
    firstOnly() { return this.#rows({ ...this.#spec, limit: 1 })[0] ?? null; }
    count() { return host('count', this.#spec); }
    existsBeyond(cap) { return host('existsBeyond', { ...this.#spec, cap: Number.isFinite(cap) ? Math.max(0, Math.floor(cap)) : 0 }); }
  }

  class DataContext {
    constructor(user) {
      this.session = Object.freeze({ user });
      this.events = events;
      this.hooks = hooks;
    }
    newRecord(name, initial = {}) {
      if (program.authorizeCreate) host('authorizeCreate', { table: name });
      const table = tableNamed(name);
      return initRecord(this, table, initial, false);
    }
    get registry() { return unsupported('ctx.registry')(); }
    get policy() { return unsupported('ctx.policy')(); }
    select(name) {
      if (program.authorizeCreate) host('authorizeRead', { table: name });
      return new Query(this, tableNamed(name));
    }
    find(name, id) { return this.select(name).where('id', '=', id).firstOnly(); }
    // The query of a function, as the server hands it over in args.query.
    selectQuery(spec) {
      if (!spec || typeof spec.table !== 'string' || !Array.isArray(spec.filters)) {
        throw new ValidationError('selectQuery takes the query of the function, args.query');
      }
      const query = this.select(spec.table);
      for (const filter of spec.filters) query.where(filter.field, filter.op, filter.value);
      return query;
    }
    tts(fn) {
      host('tts.begin', {});
      openLevel();
      let result;
      let done = false;
      try {
        try {
          result = fn();
          assertSynchronous(result, 'Transaction');
        } catch (error) {
          host('tts.rollback', {});
          throw error;
        }
        host('tts.commit', {});
        done = true;
      } finally {
        closeLevel(!done);
      }
      return result;
    }
  }

  function initRecord(ctx, table, initial, fromHost) {
      const record = new Record(ctx, table);
      for (const field of table.fields) {
        if (field.default !== undefined && !(program.authorizeCreate && field.encrypted)) record.set(field.name, field.default);
      }
      if (fromHost) record.load(initial);
      else record.setMany(initial);
      for (const set of hookSets.get(table.name) ?? []) {
        assertSynchronous(set.initValue?.(record, ctx), table.name + '.initValue');
      }
      return record;
  }

  const kernel = new Proxy(Object.freeze({ actions, events, hooks }), {
    get(target, prop) {
      if (prop in target || typeof prop === 'symbol') return target[prop];
      throw new ScriptUnsupportedError(`kernel.${prop} is not available in the isolated script runtime`);
    },
  });

  const services = Object.freeze({
    http: Object.freeze({ request: (input) => service('http', input) }),
    email: Object.freeze({ send: (input) => service('email', input) }),
  });
  // The parent performs the call while this process waits, so the promise is
  // already settled. Concurrent calls therefore run one after another.
  function service(op, input) {
    try {
      return Promise.resolve(host(op, input));
    } catch (error) {
      // A refusal must not vanish into a promise nobody awaits.
      if (error instanceof ScriptUnsupportedError) throw error;
      return Promise.reject(error);
    }
  }

  // ---- load ----
  const loadErrors = [];
  const fail = (kind, unit, label, error) => {
    let message = error instanceof Error ? error.message : String(error);
    if (program.authorizeCreate && !/^line \d+:/.test(message)) {
      const match = error?.stack?.match(/<input>:(\d+)/);
      const line = match ? Math.max(1, Number(match[1]) - 2) : 1;
      message = `line ${line}: ${error instanceof SyntaxError ? 'Invalid JavaScript syntax' : 'Script initialization failed'}`;
    }
    loadErrors.push({ kind, name: unit.name, error: `${label} '${unit.name}': ${message}` });
  };

  // Product programs reject unsupported integrations at publication. What is
  // stored passed it, so a worker that serves requests does not look again.
  function checkSource(unit) {
    if (!program.checkWords) return;
    const found = io.check(unit.code);
    if (found) throw new ScriptUnsupportedError(`${found} is not available in the isolated script runtime`);
  }

  for (const script of program.scripts) {
    if (!script.code) continue;
    try {
      checkSource(script);
      new Function('kernel', 'ValidationError', 'DataEventCancelled', script.code)(kernel, ValidationError, DataEventCancelled);
    } catch (error) {
      fail('script', script, 'Script', error);
    }
  }
  const modes = new Map();
  function compile(f) {
    const mode = f.mode;
    const Constructor = mode === 'async' ? AsyncFunction : PlainFunction;
    checkSource(f);
    const fn = new Constructor('ctx', 'args', 'kernel', 'services', f.code);
    let handler = (ctx, args, s) => fn(ctx, args, kernel, s);
    for (const extension of f.extensions) {
      if (!extension.code) continue;
      let extensionFn;
      try {
        checkSource(extension);
        extensionFn = new Constructor('ctx', 'args', 'next', 'kernel', 'services', extension.code);
      } catch (error) {
        if (program.authorizeCreate) {
          fail('functionExtension', extension, 'Function extension', error);
          throw new ScriptUnsupportedError('Function extension did not compile');
        }
        throw error;
      }
      const nextHandler = handler;
      const twice = () => new ValidationError(`Function extension '${extension.name}' called next() more than once`);
      const once = () => new ValidationError(`Function extension '${extension.name}' must call next() exactly once`);
      if (mode === 'async') {
        handler = async (ctx, args, s) => {
          let calls = 0;
          const next = async (nextArgs = args) => {
            if (++calls > 1) throw twice();
            return await nextHandler(ctx, nextArgs, s);
          };
          const result = await extensionFn(ctx, args, next, kernel, s);
          if (calls !== 1) throw once();
          return result;
        };
      } else {
        handler = (ctx, args, s) => {
          let calls = 0;
          const next = (nextArgs = args) => {
            if (++calls > 1) throw twice();
            return nextHandler(ctx, nextArgs, s);
          };
          const result = extensionFn(ctx, args, next, kernel, s);
          if (calls !== 1) throw once();
          return result;
        };
      }
    }
    return handler;
  }

  class ScriptLoadError extends Error {}
  // Asks the parent past `host`: loading code is not a call of the script.
  function fetchFunction(name) {
    io.send(stringify({ t: 'code', name }));
    const f = parse(io.recv());
    try {
      return compile(f);
    } catch (error) {
      throw new ScriptLoadError(`Function '${name}': ${error && error.message}`);
    }
  }

  for (const f of program.functions) {
    if (f.lazy) {
      register(f.name, later(f.name), f.mode);
      continue;
    }
    if (!f.code) continue;
    try {
      register(f.name, compile(f), f.mode);
    } catch (error) {
      fail('function', f, 'Function', error);
    }
  }

  // ---- requests ----
  function runHandlers(frame) {
    const table = tableNamed(frame.table);
    const ctx = context(request.user);
    let record = frame.handle != null ? records.get(frame.handle) : undefined;
    if (!record || record.table !== table) {
      if (frame.kind === 'init') record = initRecord(ctx, table, frame.values, true);
      else record = new Record(ctx, table).load(frame.values);
      if (frame.handle != null) record.adopt(frame.handle);
    } else {
      record.load(frame.values);
    }
    if (frame.kind === 'validateWrite' || frame.kind === 'validateDelete') {
      for (const set of hookSets.get(table.name) ?? []) {
        const result = set[frame.kind]?.(record, ctx);
        assertSynchronous(result, table.name + '.' + frame.kind);
        if (result === false) throw new ValidationError(`${table.name}: ${frame.kind} failed`);
      }
    } else if (frame.kind === 'event') {
      const { event } = frame;
      const cancellable = PRE_EVENTS.includes(event);
      // A handler can load the row before the write that made it is finished, so
      // a rollback has to know the row even if that write never succeeds.
      if ((event === 'onInserted' || event === 'onUpdated') && levels.length) {
        levels[levels.length - 1].wrote.add(rowKey(table, frame.values.id));
      }
      const args = {
        table: table.name,
        event,
        record,
        ctx,
        cancel(reason) {
          if (!cancellable) throw new Error(`Cannot cancel post-event ${table.name}.${event}`);
          throw new DataEventCancelled(table.name, event, reason);
        },
      };
      for (const handler of handlers.get(`${table.name}.${event}`) ?? []) {
        assertSynchronous(handler(args), table.name + '.' + event);
      }
    }
    return record.dump();
  }

  function done(payload) {
    payload.logs = logs;
    logs = [];
    let frame;
    try {
      frame = stringify(payload);
      io.send(frame);
    } catch (error) {
      io.send(stringify({ t: 'done', ok: false, error: encodeError(error), logs: [] }));
    }
  }

  // A dispatch nested inside a host call: answer it and keep waiting.
  function dispatchAndReply(frame) {
    try {
      done({ t: 'done', ok: true, value: runHandlers(frame) });
    } catch (error) {
      done({ t: 'done', ok: false, error: encodeError(error) });
    }
  }

  let outcome = null;
  function handle(json) {
    const frame = parse(json);
    request = { user: frame.user, closed: false, late: null };
    outcome = null;
    records = new Map();
    levels = [];
    stale.clear();
    thrown.clear();
    const ok = (value) => { outcome = { t: 'done', ok: true, value }; };
    const no = (error) => { outcome = { t: 'done', ok: false, error: encodeError(error) }; };
    try {
      if (frame.t === 'dispatch') return ok(runHandlers(frame));
      const action = actions.get(frame.name);
      if (!action) throw Object.assign(new ValidationError(`Unknown action '${frame.name}'`), { statusCode: 404 });
      const ctx = context(frame.user);
      if (modes.get(frame.name) === 'async') {
        Promise.resolve(action(ctx, frame.args, services)).then(ok, no);
      } else {
        const result = action(ctx, frame.args, services);
        assertSynchronous(result, 'Transaction');
        request.closed = true;
        ok(result);
      }
    } catch (error) {
      request.closed = true;
      no(error);
    }
  }

  function finish() {
    if (request.late) {
      outcome = { t: 'done', ok: false, error: encodeError(new ValidationError(`'${request.late}' was called after the transactional function returned`)) };
    }
    // Its continuations could otherwise run inside a later request, so the
    // parent discards this worker.
    if (!outcome) outcome = { t: 'fatal', error: encodeError(new ValidationError('Function promise never settled')) };
    done(outcome);
    request = null;
    records = new Map();
  }

  const registered = [...actions.keys()].map((name) => ({ name, mode: modes.get(name) ?? 'transactional' }));
  // With a promise still waiting, a script may yet register more: say nothing.
  function loaded(pending) {
    io.send(stringify({ t: 'loaded', errors: loadErrors, actions: registered, listens: pending ? null : listened, logs }));
    logs = [];
  }
  return { handle, finish, loaded };
})
