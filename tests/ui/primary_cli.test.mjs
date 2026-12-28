/** The server's CLI connection is for the primary owner; other Master Admins may turn it off. */
import test from 'node:test';
import assert from 'node:assert/strict';
import { installDom, settle } from './dom_shim.mjs';

const { body, modalRoot } = installDom();
const { mountAiSettingsSection } = await import('../../web/settings/ai.js');
const { createAiChatPanel } = await import('../../web/designer/aiChat.js');

const json = (value, status = 200) => ({
  ok: status < 400,
  status,
  headers: { get: () => 'application/json' },
  text: async () => JSON.stringify(value),
});

const CLI = {
  id: 1, scope: 'organization', provider: 'claude_cli', name: 'Claude Code', model: 'opus',
  enabled: true, usable: false, unusableReason: 'cli_not_ready', consented: true,
};
const API = {
  id: 2, scope: 'organization', provider: 'anthropic', name: 'Org key', model: 'opus',
  enabled: true, usable: true, hasSecret: true, consented: true,
};

function serve(connections) {
  const sent = [];
  globalThis.fetch = async (url, options) => {
    sent.push(`${options.method} ${url}`);
    if (url === '/api/ai/connections') return json({ data: connections });
    if (url === '/api/ai/settings') return json({ retentionDays: 30, canManage: true });
    if (url === '/api/ai/cli-status') return json({ claude: { ready: true, checks: [] }, codex: {} });
    return json({ data: [] });
  };
  return sent;
}

async function settings(isPrimaryOwner, connections = [CLI, API]) {
  const sent = serve(connections);
  const host = document.createElement('div');
  body.appendChild(host);
  mountAiSettingsSection(host, { state: { user: { id: 1, isMasterAdmin: true, isPrimaryOwner } }, notify() {} });
  for (let i = 0; i < 4; i += 1) await settle();
  return { host, sent };
}

const providersOffered = (host) => {
  host.byTestId('btn-add-ai-connection').click();
  const values = modalRoot.byTestId('ai-conn-provider').children.map((o) => o.value);
  modalRoot.replaceChildren();
  return values;
};

test('another Master Admin gets one plain line and may only turn the CLI connection off', async () => {
  const { host, sent } = await settings(false);
  assert.match(host.byTestId('ai-conn-primary-only-1').textContent, /Only the primary owner can use and turn on/);
  assert.ok(host.byTestId('ai-cli-primary-only'));
  assert.ok(!sent.some((r) => r.includes('cli-status')), 'no check that would be refused');
  assert.ok(host.byTestId('ai-conn-toggle-1'));
  for (const name of ['test', 'edit', 'delete']) assert.equal(host.byTestId(`ai-conn-${name}-1`), null, name);
  assert.ok(host.byTestId('ai-conn-test-2'), 'the key connection keeps its actions');
  assert.ok(!providersOffered(host).includes('claude_cli'));
  host.remove();

  const off = await settings(false, [{ ...CLI, enabled: false }]);
  assert.equal(off.host.byTestId('ai-conn-toggle-1'), null, 'turning it on is not offered');
  off.host.remove();
});

test('the primary owner keeps the CLI status and every action', async () => {
  const { host, sent } = await settings(true);
  assert.equal(host.byTestId('ai-conn-primary-only-1'), null);
  assert.ok(sent.some((r) => r.includes('cli-status')));
  assert.ok(host.byTestId('ai-cli-claude-status'));
  assert.ok(host.byTestId('ai-conn-edit-1'));
  assert.ok(providersOffered(host).includes('claude_cli'));
  host.remove();
});

test('the chat picker does not offer another Master Admin the CLI connection', async () => {
  const run = async (isPrimaryOwner, connections) => {
    serve(connections);
    const panel = createAiChatPanel({
      state: { user: { id: 1, isMasterAdmin: true, isPrimaryOwner }, meta: {} },
      store: {}, appName: 'sales', appLabel: 'Sales', notify() {}, announce() {},
    });
    body.appendChild(panel.element);
    for (let i = 0; i < 6; i += 1) await settle();
    return panel;
  };
  const usableCli = { ...CLI, usable: true, unusableReason: null };
  const alone = await run(false, [usableCli]);
  assert.ok(alone.element.byTestId('ai-chat-primary-only'));
  alone.destroy();
  alone.element.remove();

  const both = await run(false, [usableCli, API]);
  assert.equal(both.element.byTestId('ai-chat-primary-only'), null);
  assert.deepEqual(
    both.element.byTestId('ai-chat-connection-select').children.map((o) => o.textContent),
    ['Org key (opus)'],
  );
  both.destroy();
  both.element.remove();

  const primary = await run(true, [usableCli]);
  assert.equal(primary.element.byTestId('ai-chat-primary-only'), null);
  primary.destroy();
  primary.element.remove();
});
