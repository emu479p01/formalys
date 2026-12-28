import test from 'node:test';
import assert from 'node:assert/strict';
import { installDom, settle } from './dom_shim.mjs';

const { body, modalRoot } = installDom();
const { mountUsersSection, masterAccountState } = await import('../../web/settings/users.js');

const json = (value, status = 200) => ({
  ok: status < 400,
  status,
  headers: { get: () => 'application/json' },
  text: async () => JSON.stringify(value),
});

const account = (id, extra = {}) => ({
  id, email: `u${id}@example.test`, enabled: true, roles: [], appAccess: [], isMasterAdmin: false, isPrimaryOwner: false, ...extra,
});

/** Serves `users`, keeps every change sent, and mounts the section for `viewer`. */
async function mount({ users, viewer }) {
  const sent = [];
  globalThis.fetch = async (url, options) => {
    if (options.method === 'GET') {
      if (url === '/api/system/security/users') return json({ data: users });
      return json({
        roles: [{ name: 'sales:admin', app: 'sales', builtIn: true }],
        apps: [{ name: 'sales', label: 'Sales' }],
      });
    }
    sent.push({ method: options.method, url, body: options.body ? JSON.parse(options.body) : undefined });
    return json({ ok: true });
  };
  const host = document.createElement('div');
  body.appendChild(host);
  mountUsersSection(host, { state: { user: viewer, meta: {} }, notify() {} });
  await settle();
  await settle();
  const edit = () => host.findAll((n) => n.tagName === 'BUTTON' && n.textContent === 'Edit');
  return { host, sent, edit };
}

const PRIMARY = account(1, { isMasterAdmin: true, isPrimaryOwner: true });
const SECOND = account(2, { isMasterAdmin: true });
const PERSON = account(3);

test('only the primary owner gives or takes Master Admin, never on the primary account', () => {
  assert.deepEqual(
    [PRIMARY, SECOND, PERSON].map((u) => {
      const s = masterAccountState(u, PRIMARY);
      return [s.kind, s.editable, s.canMake, s.canRemove, s.canUnlock, s.signInMethods];
    }),
    [['primary', false, false, false, false, true], ['master', false, false, true, true, true], ['person', true, true, false, false, true]],
  );
  // Another Master Admin changes no one else's sign-in methods, only their own.
  const third = { id: 4, isMasterAdmin: true };
  assert.equal(masterAccountState(PRIMARY, third).signInMethods, false);
  assert.equal(masterAccountState(SECOND, third).signInMethods, false);
  assert.equal(masterAccountState(SECOND, SECOND).signInMethods, true);
  // A second Master Admin, or a server that says nothing about the primary owner.
  for (const viewer of [SECOND, { id: 1, isMasterAdmin: true }]) {
    for (const u of [PRIMARY, SECOND, PERSON]) {
      const s = masterAccountState(u, viewer);
      assert.ok(!s.canMake && !s.canRemove);
    }
  }
  assert.equal(masterAccountState(account(4, { enabled: false }), PRIMARY).canMake, false);
});

test('the list shows who is who and locks Master Admin accounts with the reason', async () => {
  const { host, edit } = await mount({ users: [PRIMARY, SECOND, PERSON], viewer: SECOND });
  assert.equal(host.byTestId('user-master-badge-1').textContent, 'Primary owner');
  assert.equal(host.byTestId('user-master-badge-2').textContent, 'Master Admin');
  assert.equal(host.byTestId('user-master-badge-3'), null);
  assert.equal(edit().length, 1, 'only the ordinary account can be edited');
  assert.match(host.byTestId('user-locked-reason-2').textContent, /primary owner has to remove/);
  assert.equal(host.byTestId('btn-make-master-3'), null);
  assert.equal(host.byTestId('btn-allow-sso-1'), null);
  assert.ok(host.byTestId('btn-allow-sso-2') && host.byTestId('btn-allow-sso-3'));
  assert.equal(host.byTestId('btn-unlock-1'), null);
  host.remove();
});

test('Make Master Admin needs the typed email', async () => {
  const { host, sent } = await mount({ users: [PRIMARY, PERSON], viewer: PRIMARY });
  host.byTestId('btn-make-master-3').click();
  const input = modalRoot.byTestId('make-master-email');
  const submit = modalRoot.byTestId('make-master-submit');
  const form = modalRoot.findAll((n) => n.id === 'make-master-form')[0];
  input.value = 'someone@example.test';
  input.dispatch('input');
  assert.equal(submit.disabled, true);
  form.dispatch('submit');
  assert.equal(sent.length, 0);
  input.value = PERSON.email;
  input.dispatch('input');
  assert.equal(submit.disabled, false);
  form.dispatch('submit');
  await settle();
  await settle();
  assert.deepEqual(sent, [{ method: 'PUT', url: '/api/system/master-admins/3', body: { confirmation: PERSON.email } }]);
  host.remove();
});

test('App Admin does not include changing the application; the option is saved and shown again', async () => {
  const first = await mount({ users: [PERSON], viewer: PRIMARY });
  first.edit()[0].click();
  const admin = modalRoot.byTestId('user-grant-admin-sales');
  const change = modalRoot.byTestId('user-grant-customize-sales');
  admin.checked = true;
  admin.dispatch('change');
  assert.equal(change.checked, false);
  modalRoot.byTestId('user-form-save').click();
  await settle();
  await settle();
  assert.deepEqual(first.sent[0].body.roles, ['sales:admin']);
  assert.equal(first.sent[0].body.appAccess, undefined, 'App Admin alone adds no grant');
  first.host.remove();

  const second = await mount({ users: [{ ...PERSON, roles: ['sales:admin'] }], viewer: PRIMARY });
  second.edit()[0].click();
  const again = modalRoot.byTestId('user-grant-customize-sales');
  again.checked = true;
  again.dispatch('change');
  modalRoot.byTestId('user-form-save').click();
  await settle();
  await settle();
  assert.deepEqual(second.sent[0].body.appAccess, [{ appName: 'sales', canOpen: false, canCustomize: true }]);
  second.host.remove();

  const saved = { ...PERSON, roles: ['sales:admin'], appAccess: [{ appName: 'sales', canOpen: false, canCustomize: true }] };
  const third = await mount({ users: [saved], viewer: PRIMARY });
  third.edit()[0].click();
  assert.equal(modalRoot.byTestId('user-grant-admin-sales').checked, true);
  assert.equal(modalRoot.byTestId('user-grant-customize-sales').checked, true);
  third.host.remove();
});

test('unticking App Admin unticks changing the application, and what is shown is saved', async () => {
  const grant = { appName: 'sales', canOpen: false, canCustomize: true };
  const person = { ...PERSON, roles: ['sales:admin'], appAccess: [grant] };
  const save = async (tickAgain) => {
    const { host, sent, edit } = await mount({ users: [person], viewer: PRIMARY });
    edit()[0].click();
    const admin = modalRoot.byTestId('user-grant-admin-sales');
    const change = modalRoot.byTestId('user-grant-customize-sales');
    admin.checked = false;
    admin.dispatch('change');
    assert.equal(change.checked, false);
    if (tickAgain) {
      change.checked = true;
      change.dispatch('change');
    }
    modalRoot.byTestId('user-form-save').click();
    await settle();
    await settle();
    host.remove();
    return sent[0].body;
  };
  const cleared = await save(false);
  assert.deepEqual([cleared.roles, cleared.appAccess], [[], []]);
  // The same grants as before are still sent, because a role that included them went away.
  assert.deepEqual((await save(true)).appAccess, [grant]);
});

test('removing App Admin sends the grants even when none of them changed', async () => {
  const { host, sent, edit } = await mount({ users: [{ ...PERSON, roles: ['sales:admin'] }], viewer: PRIMARY });
  edit()[0].click();
  const admin = modalRoot.byTestId('user-grant-admin-sales');
  admin.checked = false;
  admin.dispatch('change');
  modalRoot.byTestId('user-form-save').click();
  await settle();
  await settle();
  assert.deepEqual([sent[0].body.roles, sent[0].body.appAccess], [[], []]);
  host.remove();
});
