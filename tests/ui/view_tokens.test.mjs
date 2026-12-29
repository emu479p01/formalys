process.env.TZ = 'Asia/Bangkok';

import test from 'node:test';
import assert from 'node:assert/strict';
import { installDom, settle } from './dom_shim.mjs';

const { body, modalRoot } = installDom();
const { mountViewTokensSection, tokenStatus, expiryValue } = await import('../../web/settings/viewTokens.js');
const { matchRoute } = await import('../../web/core/router.js');
const { buildBreadcrumbs } = await import('../../web/core/nav.js');
const { setLocale } = await import('../../web/core/i18n.js');

const SECRET = 'emu_view_made-up-secret-value';
const NOW = Date.parse('2027-01-10T12:00:00Z');

const json = (value, status = 200) => ({
  ok: status < 400,
  status,
  headers: { get: () => 'application/json' },
  text: async () => JSON.stringify(value),
});

const token = (extra) => ({
  id: 1, name: 'Stock feed', views: ['StockView'], createdBy: 'owner@example.test',
  createdAt: '2027-01-01T00:00:00Z', lastUsedAt: null, expiresAt: null, revokedAt: null,
  enabled: true, ...extra,
});

const META = {
  views: [
    { name: 'StockView', label: 'Stock levels', app: 'shop' },
    { name: 'OrderView', label: 'Open orders', app: 'shop' },
  ],
  apps: [{ name: 'shop', label: 'Shop' }],
};

const flush = async () => {
  for (let i = 0; i < 6; i += 1) await settle();
};

/** Mounts the section against a scripted server; `answer(method, url, body)` may override. */
async function mount({ rows = [token()], answer = () => null, master = true, meta = META } = {}) {
  const sent = [];
  const server = { rows };
  globalThis.fetch = async (url, options) => {
    const payload = options.body ? JSON.parse(options.body) : null;
    sent.push({ method: options.method, url, body: payload });
    const own = await answer(options.method, url, payload, server);
    if (own) return own;
    if (options.method === 'GET') return json({ data: server.rows });
    if (url === '/api/system/view-tokens') {
      server.rows = [token({ id: 2, name: payload.name, views: payload.views }), ...server.rows];
      return json({ id: 2, name: payload.name, views: payload.views, expiresAt: null, token: SECRET }, 201);
    }
    return json({ ok: true });
  };
  modalRoot.replaceChildren();
  const host = document.createElement('div');
  body.appendChild(host);
  const notices = [];
  const cleanup = mountViewTokensSection(host, {
    state: { user: { email: 'owner@example.test', isMasterAdmin: master }, meta },
    notify: (type, text) => notices.push({ type, text }),
  });
  await flush();
  const done = () => {
    cleanup();
    host.remove();
  };
  return { host, sent, server, notices, cleanup, done };
}

const inModal = (id) => modalRoot.byTestId(id);
const posts = (sent) => sent.filter((r) => r.method === 'POST');

async function fillCreate(view, { name = 'Feed', expiry, date } = {}) {
  view.host.byTestId('btn-token-create').click();
  inModal('token-name').value = name;
  const box = inModal('token-view-StockView');
  box.checked = true;
  box.dispatch('change');
  if (expiry) {
    inModal('token-expiry').value = expiry;
    inModal('token-expiry').dispatch('change');
  }
  if (date !== undefined) inModal('token-date').value = date;
}

async function submit() {
  inModal('btn-token-submit').click();
  await flush();
}

test('a token is active, expired or revoked', () => {
  assert.equal(tokenStatus(token(), NOW), 'active');
  assert.equal(tokenStatus(token({ expiresAt: '2027-02-01T00:00:00Z' }), NOW), 'active');
  assert.equal(tokenStatus(token({ expiresAt: '2027-01-10T12:00:00Z' }), NOW), 'expired');
  assert.equal(tokenStatus(token({ enabled: false }), NOW), 'expired');
  assert.equal(tokenStatus(token({ enabled: false, revokedAt: '2027-01-02T00:00:00Z' }), NOW), 'revoked');
});

test('expiry choices become ISO UTC, and a date means the end of that day here', () => {
  assert.equal(expiryValue('30', '', NOW), '2027-02-09T12:00:00Z');
  assert.equal(expiryValue('90', '', NOW), '2027-04-10T12:00:00Z');
  assert.equal(expiryValue('365', '', NOW), '2028-01-10T12:00:00Z');
  assert.equal(expiryValue('none', '', NOW), null);
  assert.equal(expiryValue('date', '2027-03-01', NOW), '2027-03-01T16:59:59Z');
  assert.equal(expiryValue('date', '2027-01-10', NOW), '2027-01-10T16:59:59Z');
  for (const bad of ['', '2027-01-09', '2027-02-30', 'soon']) {
    assert.equal(expiryValue('date', bad, NOW), undefined, bad);
  }
});

test('the list shows loading, then the tokens with their status and no secret', async () => {
  let release;
  const gate = new Promise((resolve) => { release = resolve; });
  const view = await mount({
    rows: [
      token({ token: SECRET }),
      token({ id: 3, name: 'Old', revokedAt: '2027-01-02T00:00:00Z', enabled: false }),
      token({ id: 4, name: 'Theirs', canRevoke: false }),
    ],
    answer: async (method) => { if (method === 'GET') await gate; return null; },
  });
  assert.ok(view.host.byTestId('tokens-loading'));
  release();
  await flush();
  assert.equal(view.host.byTestId('tokens-loading'), null);
  const row = view.host.byTestId('token-row-1').textContent;
  for (const part of ['Stock feed', 'Stock levels', 'owner@example.test', 'Never', 'No expiry', 'Active']) {
    assert.ok(row.includes(part), part);
  }
  assert.match(view.host.byTestId('token-row-3').textContent, /Revoked/);
  assert.equal(view.host.byTestId('btn-token-revoke-3'), null);
  assert.ok(view.host.byTestId('btn-token-revoke-1'));
  assert.equal(view.host.byTestId('btn-token-revoke-4'), null);
  assert.ok(!view.host.textContent.includes(SECRET));
  view.done();
});

test('an empty list says so, and a failed list offers to try again', async () => {
  const empty = await mount({ rows: [] });
  assert.ok(empty.host.byTestId('tokens-empty'));
  empty.done();

  let failing = true;
  const broken = await mount({
    answer: (method) => (method === 'GET' && failing ? json({ error: 'The database is busy' }, 503) : null),
  });
  assert.match(broken.host.byTestId('tokens-error').textContent, /database is busy/);
  failing = false;
  broken.host.byTestId('btn-tokens-retry').click();
  await flush();
  assert.ok(broken.host.byTestId('token-row-1'));
  broken.done();
});

test('create sends the name, the views and a 90 day expiry, one request at a time', async () => {
  let release;
  const gate = new Promise((resolve) => { release = resolve; });
  const view = await mount({ answer: async (method) => { if (method === 'POST') await gate; return null; } });
  const before = Date.now();
  await fillCreate(view);
  assert.equal(inModal('token-expiry').value, '90');
  assert.match(modalRoot.textContent, /rights of the account that creates it/);
  inModal('btn-token-submit').click();
  inModal('btn-token-submit').click();
  await flush();
  assert.equal(posts(view.sent).length, 1);
  const sent = posts(view.sent)[0].body;
  assert.equal(sent.name, 'Feed');
  assert.deepEqual(sent.views, ['StockView']);
  const days = (Date.parse(sent.expiresAt) - before) / 86400000;
  assert.ok(Math.abs(days - 90) < 0.01, String(days));
  release();
  await flush();
  assert.equal(inModal('token-secret').value, SECRET);
  view.done();
});

test('the view list can be searched and keeps what was chosen', async () => {
  const view = await mount();
  await fillCreate(view);
  const search = inModal('token-view-search');
  search.value = 'orders';
  search.dispatch('input');
  assert.equal(inModal('token-view-StockView'), null);
  assert.ok(inModal('token-view-OrderView'));
  await submit();
  assert.deepEqual(posts(view.sent)[0].body.views, ['StockView']);
  view.done();
});

test('no expiry is sent as none after a warning, and a missing date sends nothing', async () => {
  const view = await mount();
  await fillCreate(view, { expiry: 'date', date: '' });
  await submit();
  assert.equal(posts(view.sent).length, 0);
  assert.match(inModal('token-create-error').textContent, /date/i);
  assert.equal(inModal('token-no-expiry-warning').hidden, true);
  inModal('token-expiry').value = 'none';
  inModal('token-expiry').dispatch('change');
  assert.equal(inModal('token-no-expiry-warning').hidden, false);
  await submit();
  assert.equal(posts(view.sent)[0].body.expiresAt, null);
  view.done();
});

test('a validation message from the server is shown and the form stays', async () => {
  const view = await mount({
    answer: (method) => (method === 'POST' ? json({ error: "Unknown view 'StockView'" }, 422) : null),
  });
  await fillCreate(view);
  await submit();
  assert.match(inModal('token-create-error').textContent, /Unknown view/);
  assert.equal(inModal('token-name').value, 'Feed');
  assert.equal(inModal('btn-token-submit').disabled, false);
  view.done();
});

test('create asks for a fresh sign-in when the server does, then tries again', async () => {
  let asked = false;
  const view = await mount({
    answer: (method, url) => {
      if (url === '/api/system/view-tokens' && method === 'POST' && !asked) {
        asked = true;
        return json({ error: 'Sign in again', code: 'reauth_required' }, 403);
      }
      return null;
    },
  });
  await fillCreate(view);
  await submit();
  inModal('reauth-password').value = 'made-up password';
  inModal('reauth-submit').click();
  await flush();
  assert.deepEqual(posts(view.sent).map((r) => r.url), [
    '/api/system/view-tokens', '/api/login', '/api/system/view-tokens',
  ]);
  assert.equal(inModal('token-secret').value, SECRET);
  view.done();
});

async function createOne(view) {
  await fillCreate(view);
  await submit();
}

test('closing without copying asks first, and the secret is then gone', async () => {
  const seen = [];
  const store = { getItem: () => null, setItem: (k, v) => seen.push(v), removeItem() {} };
  globalThis.localStorage = store;
  globalThis.sessionStorage = store;
  const real = { log: console.log, error: console.error, warn: console.warn };
  for (const key of Object.keys(real)) console[key] = (...args) => seen.push(args.join(' '));
  try {
    const view = await mount();
    await createOne(view);
    const field = inModal('token-secret');
    inModal('btn-token-secret-done').click();
    assert.ok(inModal('token-discard-confirm'), 'asks first');
    inModal('btn-token-discard-back').click();
    assert.equal(inModal('token-discard-confirm'), null);
    assert.equal(inModal('token-secret'), field, 'the secret is still there');
    inModal('btn-token-secret-done').click();
    inModal('btn-token-discard').click();
    assert.equal(inModal('token-secret'), null);
    assert.equal(field.value, '');
    view.host.byTestId('btn-tokens-refresh').click();
    await flush();
    assert.ok(!view.host.textContent.includes(SECRET));
    assert.ok(!JSON.stringify(view.sent).includes(SECRET));
    assert.ok(!seen.join(' ').includes(SECRET));
    view.done();
  } finally {
    Object.assign(console, real);
    delete globalThis.localStorage;
    delete globalThis.sessionStorage;
  }
});

function setClipboard(writeText) {
  Object.defineProperty(globalThis, 'navigator', {
    configurable: true,
    value: writeText ? { clipboard: { writeText } } : {},
  });
}

test('after Copy the dialog closes without asking', async () => {
  const copied = [];
  setClipboard(async (text) => copied.push(text));
  const view = await mount();
  await createOne(view);
  inModal('btn-token-copy').click();
  await flush();
  assert.deepEqual(copied, [SECRET]);
  inModal('btn-token-secret-done').click();
  assert.equal(inModal('token-discard-confirm'), null);
  assert.equal(inModal('token-secret'), null);
  view.done();
});

test('a refused clipboard says how to copy by hand and still asks on close', async () => {
  setClipboard(async () => { throw new Error('refused'); });
  const view = await mount();
  await createOne(view);
  inModal('btn-token-copy').click();
  await flush();
  assert.match(inModal('token-copy-status').textContent, /copy it yourself/i);
  inModal('btn-token-secret-done').click();
  assert.ok(inModal('token-discard-confirm'));
  inModal('btn-token-discard-back').click();
  inModal('token-secret').dispatch('copy');
  inModal('btn-token-secret-done').click();
  assert.equal(inModal('token-secret'), null, 'copied by hand');
  view.done();
});

test('leaving the page closes the secret, also while it asks about closing', async () => {
  const view = await mount();
  await createOne(view);
  const field = inModal('token-secret');
  inModal('btn-token-secret-done').click();
  view.cleanup();
  assert.equal(modalRoot.children.length, 0);
  assert.equal(field.value, '');
  view.host.remove();
});

test('a secret that arrives after the page was left is never shown', async () => {
  let release;
  const gate = new Promise((resolve) => { release = resolve; });
  const view = await mount({ answer: async (method) => { if (method === 'POST') await gate; return null; } });
  await createOne(view);
  view.cleanup();
  release();
  await flush();
  assert.equal(modalRoot.children.length, 0);
  view.host.remove();
});

test('revoke names the token, sends once and reads the list again', async () => {
  const view = await mount({
    answer: (method, url, payload, server) => {
      if (method === 'POST') server.rows = [token({ revokedAt: '2027-01-02T00:00:00Z', enabled: false })];
      return null;
    },
  });
  view.host.byTestId('btn-token-revoke-1').click();
  assert.match(modalRoot.textContent, /Stock feed/);
  assert.equal(posts(view.sent).length, 0);
  inModal('modal-confirm').click();
  await flush();
  assert.deepEqual(posts(view.sent).map((r) => r.url), ['/api/system/view-tokens/1/revoke']);
  assert.match(view.host.byTestId('token-row-1').textContent, /Revoked/);
  view.done();
});

test('revoking a token that is already revoked says so and reads the list again', async () => {
  const view = await mount({
    answer: (method, url, payload, server) => {
      if (method !== 'POST') return null;
      server.rows = [token({ revokedAt: '2027-01-02T00:00:00Z', enabled: false })];
      return json({ error: 'Not found', code: 'not_found' }, 404);
    },
  });
  view.host.byTestId('btn-token-revoke-1').click();
  inModal('modal-confirm').click();
  await flush();
  assert.match(view.host.byTestId('tokens-notice').textContent, /already revoked/);
  assert.match(view.host.byTestId('token-row-1').textContent, /Revoked/);
  view.done();
});

test('only the Master Admin gets the section', async () => {
  const view = await mount({ master: false });
  assert.equal(view.sent.length, 0);
  assert.equal(view.host.byTestId('btn-token-create'), null);
  view.done();
});

test('Backups and View Tokens have a route and a breadcrumb in both languages', () => {
  const state = { user: { isMasterAdmin: true }, meta: { apps: [] } };
  try {
    for (const locale of ['en', 'th']) {
      setLocale(locale);
      for (const section of ['backups', 'view-tokens']) {
        const route = matchRoute(`/settings/${section}`);
        assert.equal(route.params.section, section);
        const crumbs = buildBreadcrumbs(route, state);
        assert.equal(crumbs.length, 3, `${locale} ${section}: ${JSON.stringify(crumbs)}`);
        assert.ok(!crumbs.at(-1).label.startsWith('ui.'));
      }
    }
  } finally {
    setLocale('en');
  }
});

const answerButton = (testid) => inModal(testid).click();

test('leaving is blocked while a token is being created', async () => {
  let release;
  const gate = new Promise((resolve) => { release = resolve; });
  const view = await mount({
    answer: async (method, url) => {
      if (method === 'POST' && url === '/api/system/view-tokens') await gate;
      return null;
    },
  });
  assert.equal(await view.cleanup.canLeave(), true, 'nothing to lose yet');
  await fillCreate(view);
  await submit();
  assert.equal(await view.cleanup.canLeave(), false);
  release();
  await flush();
  view.done();
});

test('leaving with a secret that was not copied asks first', async () => {
  const view = await mount();
  await fillCreate(view);
  await submit();

  let leaving = view.cleanup.canLeave();
  await flush();
  answerButton('btn-token-discard-back');
  assert.equal(await leaving, false);
  assert.equal(inModal('token-secret').value, SECRET);

  leaving = view.cleanup.canLeave();
  await flush();
  answerButton('btn-token-discard');
  assert.equal(await leaving, true);
  assert.equal(inModal('token-secret'), null);
  view.done();
});

test('a copied secret does not hold the page, and leaving the section closes at once', async () => {
  const view = await mount();
  await fillCreate(view);
  await submit();
  inModal('token-secret').dispatch('copy');
  assert.equal(await view.cleanup.canLeave(), true);
  view.done();
  assert.equal(inModal('token-secret'), null);
});

for (const action of ['create', 'revoke']) {
  test(`the password prompt of a ${action} ends with its section and nothing is sent after`, async () => {
    const view = await mount({
      answer: (method, url) => (method === 'POST' && url.startsWith('/api/system/')
        ? json({ error: 'Sign in again.', code: 'reauth_required' }, 403) : null),
    });
    if (action === 'create') {
      await fillCreate(view);
      await submit();
    } else {
      view.host.byTestId('btn-token-revoke-1').click();
      await flush();
      answerButton('modal-confirm');
      await flush();
    }
    assert.ok(inModal('reauth-password'), 'the prompt is open');
    const before = posts(view.sent).length;
    view.done();
    await flush();
    assert.equal(inModal('reauth-password'), null);
    assert.equal(posts(view.sent).length, before);
  });
}

test('a prompt is not opened for a section that was left while the request ran', async () => {
  let release;
  const gate = new Promise((resolve) => { release = resolve; });
  const view = await mount({
    answer: async (method, url) => {
      if (method !== 'POST' || !url.endsWith('/revoke')) return null;
      await gate;
      return json({ error: 'Sign in again.', code: 'reauth_required' }, 403);
    },
  });
  view.host.byTestId('btn-token-revoke-1').click();
  await flush();
  answerButton('modal-confirm');
  await flush();
  view.done();
  release();
  await flush();
  assert.equal(inModal('reauth-password'), null);
  assert.equal(posts(view.sent).length, 1);
});

test('dates follow the product language', async () => {
  setLocale('th');
  const view = await mount();
  const shown = new Intl.DateTimeFormat('th', { dateStyle: 'medium', timeStyle: 'short' })
    .format(new Date('2027-01-01T00:00:00Z'));
  assert.ok(view.host.byTestId('token-row-1').textContent.includes(shown), view.host.byTestId('token-row-1').textContent);
  view.done();
  setLocale('en');
});
