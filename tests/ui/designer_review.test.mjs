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

// A review whose draft differs from the server in one field, with a workspace that can be made unreadable.
function staleReview({ staleAt }) {
  const state = { broken: null, revision: 'r2', validated: [] };
  return {
    state,
    open: async (ApiError) => {
      const stale = () => new ApiError(409, 'stale_revision', 'Workspace changed');
      void openChangeReviewModal({
        store: {
          revision: 'r1',
          validateChangeSet: async (set) => {
            state.validated.push(set.baseRevision);
            if (staleAt === 'check' && set.baseRevision !== state.revision) throw stale();
            return { valid: true, previewId: 'p1', diff: [{ op: 'update', kind: 'table', name: 'T' }] };
          },
          applyChangeSet: async () => { throw stale(); },
          snapshot: async () => {
            if (state.broken) throw state.broken;
            return { revision: state.revision, artifacts: [{ name: 'T', kind: 'table', label: 'theirs' }] };
          },
          rememberOrphansFromEffects: () => {},
        },
        operations: [{ op: 'upsert', kind: 'table', name: 'T', artifact: { name: 'T', kind: 'table', label: 'mine' } }],
      });
      await flush();
      const card = modalRoot.children.at(-1);
      return {
        card,
        find: (id) => card.findAll((n) => n.getAttribute?.('data-testid') === id)[0],
      };
    },
  };
}

test('a first stale answer whose workspace cannot be read offers to try again', async () => {
  const { ApiError } = await import('../../web/core/api.js');
  for (const staleAt of ['check', 'confirm']) {
    const review = staleReview({ staleAt });
    if (staleAt === 'confirm') review.state.revision = 'r1';
    review.state.broken = new TypeError('no connection');
    const { card, find } = await review.open(ApiError);
    if (staleAt === 'confirm') {
      find('btn-confirm-apply').click();
      await flush();
    }
    assert.match(card.textContent, /no connection/, staleAt);
    assert.equal(find('btn-confirm-apply'), undefined, staleAt);
    assert.equal(find('stale-revision-compare'), undefined, staleAt);
    review.state.broken = new ApiError(500, 'internal', 'server broke');
    find('btn-stale-retry').click();
    await flush();
    assert.match(card.textContent, /server broke/, staleAt);
    review.state.broken = null;
    find('btn-stale-retry').click();
    await flush();
    assert.ok(find('stale-diff-row-label'), staleAt);
    assert.doesNotMatch(card.textContent, /server broke/, staleAt);
    modalRoot.replaceChildren();
  }
});

test('a stale answer that cannot be compared again keeps the earlier comparison and choices', async () => {
  const { ApiError } = await import('../../web/core/api.js');
  const review = staleReview({ staleAt: 'check' });
  const { card, find } = await review.open(ApiError);
  find('stale-choice-mine-label').click();
  review.state.revision = 'r3';
  review.state.broken = new ApiError(500, 'internal', 'server broke');
  find('btn-stale-merge').click();
  await flush();
  assert.match(card.textContent, /server broke/);
  assert.ok(find('stale-diff-row-label'));
  assert.equal(find('stale-choice-mine-label').getAttribute('aria-pressed'), 'true');
  assert.equal(find('btn-confirm-apply'), undefined);
  // The action is still there; the server judges the revision again.
  review.state.broken = null;
  find('btn-stale-merge').click();
  await flush();
  assert.deepEqual(review.state.validated, ['r1', 'r2', 'r2']);
  assert.equal(find('btn-confirm-apply'), undefined);
  assert.ok(find('stale-diff-row-label'));
  assert.doesNotMatch(card.textContent, /server broke/);
  modalRoot.replaceChildren();
});

test('the comparison matches an artifact by application and model, too', async () => {
  const { ApiError } = await import('../../web/core/api.js');
  const stored = [
    { name: 'T', kind: 'table', app: 'sales', model: 'core', label: 'base' },
    { name: 'T', kind: 'table', app: 'sales', model: 'custom', label: 'layer' },
  ];
  for (const [placement, expected] of [
    [{ app: 'sales', model: 'custom' }, 'layer'],
    [{ app: 'sales' }, null],
    [{ app: 'other', model: 'custom' }, null],
  ]) {
    const sent = [];
    void openChangeReviewModal({
      store: {
        revision: 'r1',
        validateChangeSet: async (set) => {
          sent.push(set);
          if (set.baseRevision === 'r1') throw new ApiError(409, 'stale_revision', 'Workspace changed');
          return { valid: true, previewId: 'p1', diff: [] };
        },
        snapshot: async () => ({ revision: 'r2', artifacts: stored }),
      },
      operations: [{ op: 'upsert', kind: 'table', name: 'T', artifact: { name: 'T', kind: 'table', ...placement, label: 'mine' } }],
    });
    await flush();
    const card = modalRoot.children.at(-1);
    const find = (id) => card.findAll((n) => n.getAttribute?.('data-testid') === id)[0];
    if (expected) {
      assert.match(find('stale-diff-row-label').textContent, /minelayer/);
      find('btn-stale-merge').click();
      await flush();
      assert.equal(sent.at(-1).operations[0].artifact.label, 'layer');
    } else {
      assert.equal(find('stale-diff-row-label'), undefined, JSON.stringify(placement));
      assert.equal(find('btn-stale-merge'), undefined);
    }
    modalRoot.replaceChildren();
  }
});

test('a second stale answer keeps the choices whose values did not change', async () => {
  const { ApiError } = await import('../../web/core/api.js');
  let server = { label: 'theirs', icon: 'theirs', note: 'theirs' };
  let revision = 'r2';
  const sent = [];
  void openChangeReviewModal({
    store: {
      revision: 'r1',
      validateChangeSet: async (set) => {
        sent.push(set);
        if (set.baseRevision !== revision) throw new ApiError(409, 'stale_revision', 'Workspace changed');
        return { valid: true, previewId: 'p1', diff: [] };
      },
      snapshot: async () => ({ revision, artifacts: [{ name: 'T', kind: 'table', ...server }] }),
    },
    operations: [{ op: 'upsert', kind: 'table', name: 'T', artifact: { name: 'T', kind: 'table', label: 'mine', icon: 'mine', note: 'mine' } }],
  });
  await flush();
  const card = modalRoot.children.at(-1);
  const find = (id) => card.findAll((n) => n.getAttribute?.('data-testid') === id)[0];
  const pressed = (key) => find(`stale-choice-mine-${key}`).getAttribute('aria-pressed');
  find('stale-choice-mine-label').click();
  find('stale-choice-mine-icon').click();
  // Published again before the merge: one chosen field changed once more.
  revision = 'r3';
  server = { label: 'theirs', icon: 'newer', note: 'theirs' };
  find('btn-stale-merge').click();
  await flush();
  assert.equal(pressed('label'), 'true');
  assert.equal(pressed('icon'), 'false');
  assert.ok(find('stale-choose-again-icon'));
  assert.equal(find('stale-choose-again-label'), undefined);
  assert.equal(find('stale-choose-again-note'), undefined);
  find('stale-choice-server-icon').click();
  assert.equal(find('stale-choose-again-icon'), undefined);
  find('btn-stale-merge').click();
  await flush();
  assert.deepEqual(sent.at(-1).operations[0].artifact, { name: 'T', kind: 'table', label: 'mine', icon: 'newer', note: 'theirs' });
  modalRoot.replaceChildren();
});
