import test from 'node:test';
import assert from 'node:assert/strict';
import { installDom, settle } from './dom_shim.mjs';

const { modalRoot } = installDom();
const { openChangeReviewModal } = await import('../../web/designer/changeFlow.js');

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
