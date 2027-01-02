import test from 'node:test';
import assert from 'node:assert/strict';
import { installDom, settle } from './dom_shim.mjs';

const { body, modalRoot } = installDom();
const { openPackagePreviewModal } = await import('../../web/designer/changeFlow.js');
const { renderAppEditor } = await import('../../web/designer/editorsCore.js');
const { buildModelManifestUpdate, buildWizardArtifacts, prepareArtifactForSave } = await import('../../web/designer/model.js');
const { renderHomeView } = await import('../../web/home/home.js');
const { mountApplicationsSection } = await import('../../web/settings/applications.js');

const flush = async () => {
  for (let i = 0; i < 6; i += 1) await settle();
};
const json = (value, status = 200) => ({
  ok: status < 400,
  status,
  headers: { get: () => 'application/json' },
  text: async () => JSON.stringify(value),
});
const byId = (node, id) => node.findAll((n) => n.getAttribute?.('data-testid') === id)[0];

const versions = (older) => [
  { model: 'core', layer: 'DEV', installed: '1.2.0', incoming: older ? '1.0.0' : '1.3.0', older },
  { model: 'custom', layer: 'CUS', installed: null, incoming: null, older: false },
];
const previewOf = (older, highRisk) => ({
  valid: true,
  previewId: 'p1',
  diff: [{ op: 'update', kind: highRisk ? 'role' : 'app', name: 'sales', highRisk }],
  package: { versions: versions(older) },
});

function tick(box) {
  box.checked = true;
  box.dispatch('change');
}

test('the package dialog shows both versions and asks before going back', async () => {
  const applied = [];
  openPackagePreviewModal({
    store: {
      applyChangeSet: async (id, options) => { applied.push(options); },
      rememberOrphansFromEffects: () => {},
    },
    preview: previewOf(true, true),
  });
  const card = modalRoot.children.at(-1);
  const table = byId(card, 'pkg-versions').textContent;
  assert.match(table, /core.*1\.2\.0.*1\.0\.0/);
  assert.match(table, /custom.*Not set.*Not set/);
  assert.ok(byId(card, 'pkg-older-warning'));
  const apply = byId(card, 'pkg-confirm-apply');
  tick(byId(card, 'pkg-confirm-high-risk'));
  assert.equal(apply.disabled, true, 'the high-risk box is not this one');
  tick(byId(card, 'pkg-confirm-older'));
  assert.equal(apply.disabled, false);
  apply.click();
  await flush();
  assert.deepEqual(applied, [{ confirmHighRisk: true, confirmOlderVersion: true }]);
  modalRoot.replaceChildren();
});

test('a package that is not older asks for nothing more', async () => {
  openPackagePreviewModal({ store: {}, preview: previewOf(false, false) });
  const card = modalRoot.children.at(-1);
  assert.match(byId(card, 'pkg-versions').textContent, /1\.2\.0.*1\.3\.0/);
  assert.equal(byId(card, 'pkg-older-warning'), undefined);
  assert.equal(byId(card, 'pkg-confirm-older'), undefined);
  assert.equal(byId(card, 'pkg-confirm-apply').disabled, false);
  modalRoot.replaceChildren();
});

test('the import dialog of Home asks before going back', async () => {
  const sent = [];
  globalThis.fetch = async (url, options) => {
    if (url.endsWith('/preview')) return json(previewOf(true, false));
    sent.push(JSON.parse(options.body));
    return json({ ok: true });
  };
  globalThis.FormData = class { append() {} };
  const view = renderHomeView({
    state: { user: { isMasterAdmin: true }, context: { env: 'PROD' }, meta: { apps: [{ name: 'sales' }] } },
    notify: () => {},
    onReloadMetadata: async () => {},
  });
  byId(view, 'btn-import-package').click();
  const card = modalRoot.children.at(-1);
  byId(card, 'import-pkg-file').files = [{}];
  byId(card, 'import-pkg-preview').click();
  await flush();
  assert.match(byId(card, 'pkg-versions').textContent, /1\.2\.0.*1\.0\.0/);
  const apply = byId(card, 'import-pkg-apply');
  assert.equal(apply.disabled, true);
  tick(byId(card, 'pkg-confirm-older'));
  assert.equal(apply.disabled, false);
  apply.click();
  await flush();
  assert.deepEqual(sent, [{ previewId: 'p1', confirmation: true, confirmHighRisk: false, confirmOlderVersion: true }]);
  modalRoot.replaceChildren();
});

test('the app editor edits the version of each model, and empty removes it', () => {
  const draft = { kind: 'app', name: 'sales', models: [{ name: 'core', layer: 'DEV', version: '1.0.0' }] };
  const root = renderAppEditor({ draft, store: { apps: [] }, readOnly: false, onChange: () => {} });
  const input = byId(root, 'app-model-version-0');
  assert.equal(input.value, '1.0.0');
  input.value = ' 1.1.0 ';
  input.dispatch('input');
  assert.equal(draft.models[0].version, '1.1.0');
  assert.equal(prepareArtifactForSave(draft).models[0].version, '1.1.0');
  input.value = '';
  input.dispatch('input');
  assert.equal('version' in draft.models[0], false);
});

test('a model change keeps the version unless it gives another', () => {
  const manifest = { kind: 'app', name: 'sales', models: [{ name: 'core', layer: 'DEV', version: '1.0.0' }] };
  const update = (body) => buildModelManifestUpdate(manifest, 'core', { label: 'Core', layer: 'DEV', ...body }).models[0];
  assert.equal(update({}).version, '1.0.0');
  assert.equal(update({ version: '2.0.0' }).version, '2.0.0');
  assert.equal('version' in update({ version: '' }), false);
  const added = buildModelManifestUpdate(manifest, 'custom', { label: 'C', layer: 'CUS', version: '0.1.0' });
  assert.deepEqual(added.models.map((m) => m.version), ['1.0.0', '0.1.0']);
  const odd = { kind: 'app', name: 'sales', models: [{ name: 'core', layer: 'DEV', version: 7 }] };
  assert.equal(buildModelManifestUpdate(odd, 'core', { label: 'Core', layer: 'DEV', version: '7' }).models[0].version, 7);
  const wizard = { appName: 'shop', emptyApp: true, modelVersion: ' 1.0.0 ' };
  assert.equal(buildWizardArtifacts(wizard)[0].models[0].version, '1.0.0');
  assert.equal('version' in buildWizardArtifacts({ ...wizard, modelVersion: '' })[0].models[0], false);
});

test('Settings shows the base version on the application and each layer its own', async () => {
  globalThis.fetch = async () => json({
    apps: [
      { name: 'sales', label: 'Sales', version: '1.4.0', models: [{ name: 'core', layer: 'DEV', version: '1.4.0' }, { name: 'custom', layer: 'CUS', version: '0.3.0' }] },
      { name: 'stock', label: 'Stock', version: null, models: [{ name: 'core', layer: 'DEV', version: null }] },
    ],
  });
  const host = document.createElement('div');
  body.appendChild(host);
  mountApplicationsSection(host, { state: { user: { id: 1, isMasterAdmin: true }, meta: {}, context: { env: 'PROD' } } });
  await flush();
  assert.match(byId(host, 'app-version-sales').textContent, /1\.4\.0/);
  assert.match(byId(host, 'app-version-stock').textContent, /Not set/);
  assert.match(byId(host, 'settings-app-sales').textContent, /0\.3\.0/);
  host.remove();
});
