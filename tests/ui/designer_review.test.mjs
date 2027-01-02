import test from 'node:test';
import assert from 'node:assert/strict';
import { installDom, settle } from './dom_shim.mjs';

const { modalRoot } = installDom();
const { openChangeReviewModal, openPackagePreviewModal } = await import('../../web/designer/changeFlow.js');

const flush = async () => {
  for (let i = 0; i < 6; i += 1) await settle();
};

test('the review dialog stays until the saved item is loaded', async () => {
  let loaded;
  const reload = new Promise((resolve) => { loaded = resolve; });
  let closed = false;
  void openChangeReviewModal({
    store: {
      revision: 'r1',
      validateChangeSet: async () => ({ valid: true, previewId: 'p1', diff: [{ op: 'update', kind: 'table', name: 'T' }] }),
      applyChangeSet: async () => ({}),
      rememberOrphansFromEffects: () => {},
    },
    operations: [{ op: 'upsert', kind: 'table', name: 'T', artifact: {} }],
    onApplied: () => reload,
    onClosed: () => { closed = true; },
  });
  await flush();
  const card = modalRoot.children[0];
  modalRoot.byTestId('btn-confirm-apply').click();
  await flush();
  assert.equal(card.parentNode, modalRoot, 'open while the reload runs');
  // The close button does nothing while the change is being saved.
  card.findAll((n) => n.tagName === 'BUTTON' && n.textContent === '×')[0].click();
  assert.equal(card.parentNode, modalRoot);
  assert.equal(closed, false);
  loaded();
  await flush();
  assert.equal(card.parentNode, null);
  assert.equal(closed, true);
});

test('a failed save does not stand under a success banner', async () => {
  void openChangeReviewModal({
    store: {
      revision: 'r1',
      validateChangeSet: async () => ({ valid: true, previewId: 'p1', diff: [{ op: 'update', kind: 'table', name: 'T' }] }),
      applyChangeSet: async () => { throw new Error('line 2 does not load'); },
    },
    operations: [{ op: 'upsert', kind: 'table', name: 'T', artifact: {} }],
  });
  await flush();
  const card = modalRoot.children.at(-1);
  const banners = (kind) => card.findAll((n) => String(n.className).split(' ').includes(`banner-${kind}`));
  assert.equal(banners('success').length, 1);
  card.findAll((n) => n.getAttribute?.('data-testid') === 'btn-confirm-apply')[0].click();
  await flush();
  assert.equal(banners('error').length, 1);
  assert.equal(banners('success').length, 0);
});

test('Check again in a package preview waits for the answer it asked for', async () => {
  const { ApiError } = await import('../../web/core/api.js');
  const preview = { valid: true, previewId: 'p1', diff: [{ op: 'update', kind: 'table', name: 'T' }] };
  const expired = async () => { throw new ApiError(410, 'preview_expired', 'Preview expired'); };
  const asked = [];
  openPackagePreviewModal({
    store: { applyChangeSet: expired, rememberOrphansFromEffects: () => {} },
    preview,
    onRevalidate: () => new Promise((resolve, reject) => { asked.push({ resolve, reject }); }),
  });
  const card = modalRoot.children.at(-1);
  const find = (id) => card.findAll((n) => n.getAttribute?.('data-testid') === id)[0];
  find('pkg-confirm-apply').click();
  await flush();
  const idle = find('pkg-revalidate-btn').textContent;
  find('pkg-revalidate-btn').click();
  const pending = find('pkg-revalidate-btn');
  assert.equal(pending.disabled, true);
  assert.notEqual(pending.textContent, idle);
  pending.click();
  assert.equal(asked.length, 1);

  asked[0].reject(new Error('no connection'));
  await flush();
  assert.equal(find('pkg-revalidate-btn').disabled, false);
  assert.equal(find('pkg-revalidate-btn').textContent, idle);

  find('pkg-revalidate-btn').click();
  asked[1].resolve(preview);
  await flush();
  assert.equal(find('pkg-revalidate-btn'), undefined);
  assert.equal(find('pkg-confirm-apply').disabled, false);

  // Closed while the answer is on its way: the dialog stays closed.
  find('pkg-confirm-apply').click();
  await flush();
  find('pkg-revalidate-btn').click();
  card.findAll((n) => n.tagName === 'BUTTON' && n.textContent === '×')[0].click();
  asked[2].resolve(preview);
  await flush();
  assert.equal(card.parentNode, null);
});

test('a failed revalidation keeps the expired or stale state and offers it again', async () => {
  const { ApiError } = await import('../../web/core/api.js');
  for (const [name, refusal, button] of [
    ['expired', new ApiError(410, 'preview_expired', 'Preview expired'), 'btn-revalidate-expired'],
    ['stale', new ApiError(409, 'stale_revision', 'Workspace changed'), 'btn-stale-merge'],
  ]) {
    const failures = [new TypeError('no connection'), new ApiError(500, 'internal', 'server broke')];
    let first = true;
    void openChangeReviewModal({
      store: {
        revision: 'r1',
        validateChangeSet: async () => {
          if (!first && failures.length) throw failures.shift();
          first = false;
          return { valid: true, previewId: 'p1', diff: [{ op: 'update', kind: 'table', name: 'T' }] };
        },
        applyChangeSet: async () => { throw refusal; },
        snapshot: async () => ({ revision: 'r2', artifacts: [{ name: 'T', kind: 'table', label: 'theirs' }] }),
        rememberOrphansFromEffects: () => {},
      },
      operations: [{ op: 'upsert', kind: 'table', name: 'T', artifact: { name: 'T', kind: 'table', label: 'mine' } }],
    });
    await flush();
    const card = modalRoot.children.at(-1);
    const find = (id) => card.findAll((n) => n.getAttribute?.('data-testid') === id)[0];
    find('btn-confirm-apply').click();
    await flush();
    for (const message of ['no connection', 'server broke']) {
      find(button).click();
      await flush();
      assert.ok(find(button), `${name}: offered again after ${message}`);
      assert.match(card.textContent, new RegExp(message), name);
    }
    find(button).click();
    await flush();
    assert.ok(find('btn-confirm-apply'), name);
    assert.doesNotMatch(card.textContent, /server broke/);
    modalRoot.replaceChildren();
  }
});
