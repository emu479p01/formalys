import test from 'node:test';
import assert from 'node:assert/strict';
import { installDom, settle } from './dom_shim.mjs';

const { body, modalRoot } = installDom();
const { runAppRemoval, mountApplicationsSection } = await import('../../web/settings/applications.js');

const json = (value, status = 200) => ({
  ok: status < 400,
  status,
  headers: { get: () => 'application/json' },
  text: async () => JSON.stringify(value),
});
const refuse = (status, code) => json({ error: `server says ${code}`, code }, status);
const offline = () => { throw new TypeError('offline'); };

const job = (state, extra = {}) => ({ job: { id: 'j1', op: 'create', name: 'b-1', state, phase: 'database', ...extra } });

/** Answers each request with the next entry of its "METHOD url" queue; the last one stays. */
function serve(routes) {
  const sent = [];
  globalThis.fetch = async (url, options) => {
    const key = `${options.method} ${url}`;
    sent.push({ key, body: options.body ? JSON.parse(options.body) : undefined });
    const queue = routes[key];
    assert.ok(queue, `unexpected ${key}`);
    const next = queue.length > 1 ? queue.shift() : queue[0];
    return typeof next === 'function' ? next() : next;
  };
  return sent;
}

const BACKUPS = '/api/system/backups';
const DELETE = 'DELETE /api/system/apps/sales';

function run(routes, extra = {}) {
  const sent = serve({
    [`POST ${BACKUPS}`]: [json(job('running'), 202)],
    [`GET ${BACKUPS}`]: [json(job('running')), json(job('succeeded'))],
    [DELETE]: [json({ ok: true, app: 'sales', tables: [] })],
    ...routes,
  });
  return runAppRemoval({ app: 'sales', confirmation: 'sales', email: '', wait: async () => {}, ...extra })
    .then((outcome) => ({ outcome, sent, removals: sent.filter((r) => r.key === DELETE) }));
}

test('the backup is made and followed before the removal, which names it', async () => {
  const { outcome, sent, removals } = await run({});
  assert.deepEqual(outcome, { kind: 'removed', backup: 'b-1', tables: [] });
  assert.deepEqual(sent.map((r) => r.key), [`POST ${BACKUPS}`, `GET ${BACKUPS}`, `GET ${BACKUPS}`, DELETE]);
  assert.deepEqual(removals[0].body, { confirmation: 'sales', backup: 'b-1' });
});

test('a backup that fails or is lost from sight removes nothing', async () => {
  const cases = {
    'refused to start': { [`POST ${BACKUPS}`]: [refuse(409, 'busy')] },
    'job failed': { [`GET ${BACKUPS}`]: [json(job('failed', { error: 'storage' }))] },
    'another job': { [`GET ${BACKUPS}`]: [json({ job: { id: 'j2', state: 'succeeded' } })] },
    'no job after a restart': { [`GET ${BACKUPS}`]: [json({ job: null })] },
    'no answer': { [`GET ${BACKUPS}`]: [offline] },
    'session ended': { [`GET ${BACKUPS}`]: [refuse(401, 'unauthenticated')] },
  };
  for (const [name, routes] of Object.entries(cases)) {
    const { outcome, removals } = await run(routes);
    assert.equal(outcome.kind, 'backupFailed', name);
    assert.equal(removals.length, 0, name);
  }
  const stopped = await run({}, { isStopped: () => true });
  assert.equal(stopped.outcome.kind, 'backupFailed');
  assert.equal(stopped.removals.length, 0);
});

test('a short break while following the backup is waited out', async () => {
  const { outcome } = await run({ [`GET ${BACKUPS}`]: [offline, offline, json(job('succeeded'))] });
  assert.equal(outcome.kind, 'removed');
});

test('a refusal says not removed; anything unclear says unknown and never removed', async () => {
  for (const [status, code] of [[400, 'confirmation'], [409, 'backup_required'], [409, 'blocked'], [409, 'busy'], [403, 'reauth_required']]) {
    const { outcome } = await run({ [DELETE]: [refuse(status, code)] });
    assert.deepEqual(outcome, { kind: 'refused', code, message: `server says ${code}`, backup: 'b-1' });
  }
  for (const answer of [offline, refuse(401, 'unauthenticated'), refuse(500, 'internal'), refuse(502, 'x'), json({})]) {
    const { outcome } = await run({ [DELETE]: [answer] });
    assert.deepEqual(outcome, { kind: 'unknown', backup: 'b-1' });
  }
});

test('the dialog shows what goes, lists blockers, and asks for the name and password', async () => {
  const info = {
    app: 'sales', label: 'Sales', tables: [{ name: 'SALES_Order', records: 12 }], attachments: 3, accounts: 2, blockers: [],
  };
  const open = async (blockers) => {
    const sent = serve({
      'GET /api/system/apps-models': [json({ apps: [{ name: 'sales', label: 'Sales' }, { name: 'system' }] })],
      'GET /api/system/apps/sales/removal': [json({ ...info, blockers })],
      'POST /api/login': [json({ ok: true })],
      [`POST ${BACKUPS}`]: [json(job('succeeded'), 202)],
      [DELETE]: [json({ ok: true, app: 'sales', tables: [] })],
    });
    const host = document.createElement('div');
    body.appendChild(host);
    let reloads = 0;
    mountApplicationsSection(host, {
      state: { user: { id: 1, email: 'o@example.test', isMasterAdmin: true }, meta: {}, context: { env: 'PROD' } },
      reloadMetadata: async () => { reloads += 1; },
    });
    for (let i = 0; i < 3; i += 1) await settle();
    assert.equal(host.byTestId('btn-remove-app-system'), null);
    host.byTestId('btn-remove-app-sales').click();
    for (let i = 0; i < 3; i += 1) await settle();
    return { host, sent, reloads: () => reloads };
  };

  const blocked = await open(['HR uses SALES_Order.']);
  assert.match(modalRoot.byTestId('app-removal-blockers').textContent, /HR uses SALES_Order/);
  assert.equal(modalRoot.byTestId('app-removal-name'), null);
  assert.equal(modalRoot.byTestId('app-removal-confirm').hidden, true);
  modalRoot.replaceChildren();
  blocked.host.remove();

  const { host, sent, reloads } = await open([]);
  assert.match(modalRoot.byTestId('app-removal-tables').textContent, /SALES_Order12/);
  const name = modalRoot.byTestId('app-removal-name');
  const confirm = modalRoot.byTestId('app-removal-confirm');
  name.value = 'sale';
  name.dispatch('input');
  assert.equal(confirm.disabled, true);
  name.value = 'sales';
  name.dispatch('input');
  assert.equal(confirm.disabled, false);
  modalRoot.findAll((n) => n.id === 'app-removal-form')[0].dispatch('submit');
  assert.equal(sent.filter((r) => r.key === `POST ${BACKUPS}`).length, 0, 'the password comes first');
  document.getElementById('reauth-password').value = 'secret';
  modalRoot.byTestId('reauth-submit').click();
  for (let i = 0; i < 8; i += 1) await settle();
  assert.deepEqual(
    sent.filter((r) => r.key.startsWith('POST') || r.key.startsWith('DELETE')).map((r) => r.key),
    ['POST /api/login', `POST ${BACKUPS}`, DELETE],
  );
  assert.match(host.byTestId('app-removal-removed').textContent, /Sales is removed\..*Backup: b-1/);
  assert.equal(reloads(), 1);
  host.remove();
});

test('columns added to other applications and code that mentions the tables are shown', async () => {
  const open = async (extra) => {
    serve({
      'GET /api/system/apps-models': [json({ apps: [{ name: 'sales', label: 'Sales' }] })],
      'GET /api/system/apps/sales/removal': [json({ app: 'sales', tables: [], attachments: 0, accounts: 0, blockers: [], ...extra })],
    });
    const host = document.createElement('div');
    body.appendChild(host);
    mountApplicationsSection(host, { state: { user: { id: 7, isMasterAdmin: true }, meta: {}, context: {} } });
    for (let i = 0; i < 3; i += 1) await settle();
    host.byTestId('btn-remove-app-sales').click();
    for (let i = 0; i < 3; i += 1) await settle();
    host.remove();
  };
  await open({
    fields: [{ table: 'HR_Employee', field: 'salesRegion', records: 4 }],
    code: [{ app: 'hr', kind: 'function', name: 'HR_Report' }],
  });
  assert.match(modalRoot.byTestId('app-removal-fields').textContent, /HR_Employee\.salesRegion.*4 records/);
  assert.match(modalRoot.byTestId('app-removal-code').textContent, /hr: function HR_Report/);
  assert.ok(modalRoot.byTestId('app-removal-name'), 'code is a warning only');
  modalRoot.replaceChildren();
  await open({});
  assert.equal(modalRoot.byTestId('app-removal-fields'), null);
  assert.equal(modalRoot.byTestId('app-removal-code'), null);
  modalRoot.replaceChildren();
});

test('deleted records that go and what stays are listed before the name is asked', async () => {
  const open = async (extra) => {
    serve({
      'GET /api/system/apps-models': [json({ apps: [{ name: 'sales', label: 'Sales' }] })],
      'GET /api/system/apps/sales/removal': [json({ app: 'sales', tables: [], attachments: 0, accounts: 0, blockers: [], ...extra })],
    });
    const host = document.createElement('div');
    body.appendChild(host);
    mountApplicationsSection(host, { state: { user: { id: 11, isMasterAdmin: true }, meta: {}, context: {} } });
    for (let i = 0; i < 3; i += 1) await settle();
    host.byTestId('btn-remove-app-sales').click();
    for (let i = 0; i < 3; i += 1) await settle();
    host.remove();
  };
  await open({
    deletedEntities: [{ entity: 'SALES_Quote', documents: 2 }],
    staying: {
      fields: [{ table: 'HR_Employee', field: 'salesCode', records: 5 }],
      documents: [{ entity: 'SALES_Lead', records: 7 }],
    },
  });
  assert.match(modalRoot.byTestId('app-removal-deleted').textContent, /archive rules and jobs.*SALES_Quote · 2 archived documents/);
  const staying = modalRoot.byTestId('app-removal-staying').textContent;
  assert.match(staying, /could not be proved.*same field.*still names them/);
  assert.match(staying, /HR_Employee\.salesCode · 5 records with a value/);
  assert.match(staying, /SALES_Lead · 7 archived documents/);
  modalRoot.replaceChildren();
  await open({ deletedEntities: [], staying: { fields: [], documents: [] } });
  assert.equal(modalRoot.byTestId('app-removal-deleted'), null);
  assert.equal(modalRoot.byTestId('app-removal-staying'), null);
  modalRoot.replaceChildren();
});

test('blocked and a refused backup at the last step are explained, with nothing removed', async () => {
  const last = async (code, message) => {
    serve({
      'GET /api/system/apps-models': [json({ apps: [{ name: 'sales', label: 'Sales' }] })],
      'GET /api/system/apps/sales/removal': [json({ app: 'sales', tables: [], attachments: 0, accounts: 0, blockers: [] })],
      'POST /api/login': [json({ ok: true })],
      [`POST ${BACKUPS}`]: [json(job('succeeded'), 202)],
      [DELETE]: [json({ error: message, code }, 409)],
    });
    const host = document.createElement('div');
    body.appendChild(host);
    let reloads = 0;
    mountApplicationsSection(host, {
      state: { user: { id: 9, email: 'o@example.test', isMasterAdmin: true }, meta: {}, context: {} },
      reloadMetadata: async () => { reloads += 1; },
    });
    for (let i = 0; i < 3; i += 1) await settle();
    host.byTestId('btn-remove-app-sales').click();
    for (let i = 0; i < 3; i += 1) await settle();
    const name = modalRoot.byTestId('app-removal-name');
    name.value = 'sales';
    modalRoot.findAll((n) => n.id === 'app-removal-form')[0].dispatch('submit');
    document.getElementById('reauth-password').value = 'secret';
    modalRoot.byTestId('reauth-submit').click();
    for (let i = 0; i < 8; i += 1) await settle();
    const text = host.byTestId('app-removal-refused').textContent;
    assert.equal(host.byTestId('app-removal-removed'), null);
    assert.equal(reloads, 0);
    host.remove();
    modalRoot.replaceChildren();
    return text;
  };
  const blocked = await last('blocked', 'HR uses SALES_Order; An import is running');
  assert.match(blocked, /Sales was not removed\.This application cannot be removed yet:HR uses SALES_OrderAn import is running/);
  const stale = await last('backup_required', 'Make a new backup first.');
  assert.match(stale, /Sales was not removed\..*did not accept the backup.*15 minutes/);
});

test('an application that changed after the dialog opened is shown again, without a backup', async () => {
  const look = (revision, records) => json({
    app: 'sales', revision, tables: [{ name: 'SALES_Order', records }], attachments: 0, accounts: 0, blockers: [],
  });
  const open = async (routes) => {
    const sent = serve({
      'GET /api/system/apps-models': [json({ apps: [{ name: 'sales', label: 'Sales' }] })],
      'POST /api/login': [json({ ok: true })],
      [`POST ${BACKUPS}`]: [json(job('succeeded'), 202)],
      ...routes,
    });
    const host = document.createElement('div');
    body.appendChild(host);
    mountApplicationsSection(host, { state: { user: { id: 13, email: 'o@example.test', isMasterAdmin: true }, meta: {}, context: {} } });
    for (let i = 0; i < 3; i += 1) await settle();
    host.byTestId('btn-remove-app-sales').click();
    for (let i = 0; i < 3; i += 1) await settle();
    const name = modalRoot.byTestId('app-removal-name');
    name.value = 'sales';
    modalRoot.findAll((n) => n.id === 'app-removal-form')[0].dispatch('submit');
    document.getElementById('reauth-password').value = 'secret';
    modalRoot.byTestId('reauth-submit').click();
    for (let i = 0; i < 8; i += 1) await settle();
    return { host, sent };
  };
  const check = ({ host }) => {
    assert.match(modalRoot.byTestId('app-removal-changed').textContent, /changed after you opened/);
    assert.match(modalRoot.byTestId('app-removal-tables').textContent, /SALES_Order5/);
    assert.equal(modalRoot.byTestId('app-removal-name').value || '', '');
    assert.equal(modalRoot.byTestId('app-removal-confirm').disabled, true);
    assert.match(host.byTestId('app-removal-refused').textContent, /Sales was not removed\..*changed after you opened/);
    host.remove();
    modalRoot.replaceChildren();
  };
  const removal = 'GET /api/system/apps/sales/removal';

  const early = await open({ [removal]: [look(4, 1), look(5, 5)] });
  assert.equal(early.sent.filter((r) => r.key === `POST ${BACKUPS}` || r.key === DELETE).length, 0);
  check(early);

  const late = await open({
    [removal]: [look(4, 1), look(4, 1), look(5, 5)],
    [DELETE]: [refuse(409, 'stale_revision')],
  });
  assert.deepEqual(late.sent.find((r) => r.key === DELETE).body, { confirmation: 'sales', backup: 'b-1', revision: 4 });
  check(late);
});
