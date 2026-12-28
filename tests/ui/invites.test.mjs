import test from 'node:test';
import assert from 'node:assert/strict';
import { installDom, settle } from './dom_shim.mjs';

const { body, modalRoot } = installDom();
const { mountInvitesSection } = await import('../../web/settings/invites.js');

const json = (value, status = 200) => ({
  ok: status < 400,
  status,
  headers: { get: () => 'application/json' },
  text: async () => JSON.stringify(value),
});

async function cancel(answer) {
  let rows = [
    { id: 5, email: 'new@example.test', accepted: false, expiresAt: 4102444800 },
    { id: 6, email: 'in@example.test', accepted: true, expiresAt: 4102444800 },
  ];
  const sent = [];
  globalThis.fetch = async (url, options) => {
    if (options.method === 'GET') return json({ data: rows });
    sent.push(`${options.method} ${url}`);
    rows = rows.filter((r) => r.id !== 5);
    return answer;
  };
  const host = document.createElement('div');
  body.appendChild(host);
  mountInvitesSection(host, { state: { user: { email: 'o@example.test' } }, notify() {} });
  await settle();
  await settle();
  assert.equal(host.byTestId('btn-cancel-invite-6'), null, 'an accepted invite has no cancel');
  host.byTestId('btn-cancel-invite-5').click();
  assert.equal(sent.length, 0, 'asks first');
  modalRoot.byTestId('modal-confirm').click();
  for (let i = 0; i < 4; i += 1) await settle();
  const text = host.byTestId('invite-cancel-result').textContent;
  assert.equal(host.byTestId('btn-cancel-invite-5'), null, 'the list is read again');
  assert.deepEqual(sent, ['DELETE /api/invites/5']);
  host.remove();
  return text;
}

test('cancelling an invite confirms, sends and reads the list again', async () => {
  assert.match(await cancel(json({ ok: true })), /is cancelled/);
});

test('an invite that is gone or accepted is said in plain words', async () => {
  assert.match(await cancel(json({ error: 'nope', code: 'not_found' }, 404)), /no longer exists/);
  assert.match(await cancel(json({ error: 'nope', code: 'invite_accepted' }, 409)), /already accepted/);
});
