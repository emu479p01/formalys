import test, { mock } from 'node:test';
import assert from 'node:assert/strict';

import {
  UPDATE_POLL,
  errorKey,
  followUpdateJob,
  imageCommands,
  isActiveJob,
  latestState,
  normalizeUpdateStatus,
  phaseKey,
  pollDelay,
  statusKey,
} from '../../web/settings/updates.js';
import { ApiError } from '../../web/core/api.js';
import { t, setLocale } from '../../web/core/i18n.js';

// The runner's ERROR_CODES (deploy/home/formalys-runner.py). Every code needs a message in both locales.
const RUNNER_ERROR_CODES = [
  'forbidden', 'not_found', 'too_large', 'unsupported_media', 'bad_request',
  'id_expired', 'busy', 'id_conflict', 'stale_selection', 'timeout',
  'unavailable', 'unsupported_protocol', 'storage', 'network', 'verification',
  'incompatible', 'downgrade', 'legacy_target', 'no_space', 'interrupted',
  'snapshot_failed', 'trial_failed', 'recovery_failed', 'certificates', 'rate_limited', 'in_use',
];

const ID = '1700000000-0123456789abcdef0123456789abcdef';

const job = (state, extra = {}) => ({ id: ID, op: 'apply', state, phase: 'done', error: null, ...extra });
const statusWith = (jobValue, current = '1.1.1') => ({ current, job: jobValue, staged: [], latest: null });

async function flush() {
  for (let i = 0; i < 20; i++) await new Promise((resolve) => setImmediate(resolve));
}

async function advance(ms) {
  mock.timers.tick(ms);
  await flush();
}

function startFollow(overrides = {}) {
  const calls = [];
  const get = mock.fn(async (url) => {
    calls.push({ url, at: Date.now() });
    return overrides.responses.shift();
  });
  const seen = [];
  const restarts = { count: 0 };
  const done = followUpdateJob({
    id: ID,
    get,
    isStopped: overrides.isStopped ?? (() => false),
    onStatus: (data) => seen.push(data),
    onRestarting: () => { restarts.count++; },
  });
  return { done, get, calls, seen, restarts };
}

test('follows a job until it succeeds, polling every 1.5 s', async () => {
  mock.timers.enable({ apis: ['setTimeout', 'Date'] });
  try {
    const start = Date.now();
    const run = startFollow({
      responses: [statusWith(job('queued')), statusWith(job('running')), statusWith(job('succeeded'))],
    });
    await advance(1500);
    await advance(1500);
    await advance(1500);
    assert.equal(await run.done, 'ended');
    assert.equal(run.get.mock.callCount(), 3);
    assert.deepEqual(run.calls.map((c) => c.at - start), [1500, 3000, 4500]);
    assert.equal(run.calls[0].url, `/api/updates?id=${ID}`);
    assert.deepEqual(run.seen.map((s) => s.job.state), ['queued', 'running', 'succeeded']);
  } finally {
    mock.timers.reset();
  }
});

test('a failed job keeps its error code for the page', async () => {
  mock.timers.enable({ apis: ['setTimeout', 'Date'] });
  try {
    const run = startFollow({ responses: [statusWith(job('failed', { error: 'network' }))] });
    await advance(1500);
    assert.equal(await run.done, 'ended');
    const last = run.seen.at(-1).job;
    assert.equal(last.state, 'failed');
    assert.equal(last.error, 'network');
    assert.equal(errorKey(last.error), 'ui.settings.updates.err.network');
  } finally {
    mock.timers.reset();
  }
});

test('an unknown error code maps to the generic message, so the code can still be shown', () => {
  assert.equal(errorKey('mystery_code'), 'ui.settings.updates.err.unknown');
  assert.equal(errorKey(null), 'ui.settings.updates.err.unknown');
});

test('restart: connection errors and 5xx answers keep the follow going until the job ends', async () => {
  mock.timers.enable({ apis: ['setTimeout', 'Date'] });
  try {
    const failures = [new TypeError('fetch failed'), new ApiError(503, 'unavailable', 'down')];
    const get = mock.fn(async () => {
      if (failures.length) throw failures.shift();
      return statusWith(job('succeeded'), '1.2.0');
    });
    const restarts = { count: 0 };
    const done = followUpdateJob({
      id: ID,
      get,
      onRestarting: () => { restarts.count++; },
    });
    await advance(1500);
    await advance(1500);
    await advance(1500);
    assert.equal(await done, 'ended');
    assert.equal(restarts.count, 2);
    assert.equal(get.mock.callCount(), 3);
  } finally {
    mock.timers.reset();
  }
});

test('a 4xx answer stops the follow with the error', async () => {
  mock.timers.enable({ apis: ['setTimeout', 'Date'] });
  try {
    const get = mock.fn(async () => { throw new ApiError(404, 'not_found', 'Unknown'); });
    const done = followUpdateJob({ id: ID, get }).then(() => null, (err) => err);
    await advance(1500);
    const err = await done;
    assert.ok(err instanceof ApiError);
    assert.equal(err.code, 'not_found');
    assert.equal(get.mock.callCount(), 1);
  } finally {
    mock.timers.reset();
  }
});

test('leaving the page stops the follow: no request is sent after that', async () => {
  mock.timers.enable({ apis: ['setTimeout', 'Date'] });
  try {
    let stopped = false;
    const run = startFollow({
      isStopped: () => stopped,
      responses: [statusWith(job('running'))],
    });
    run.get.mock.mockImplementation(async () => { stopped = true; return statusWith(job('running')); });
    await advance(1500);
    assert.equal(await run.done, 'stopped');
    await advance(60000);
    assert.equal(run.get.mock.callCount(), 1);
  } finally {
    mock.timers.reset();
  }
});

test('a job that is already running when the page opens is followed to its end', async () => {
  mock.timers.enable({ apis: ['setTimeout', 'Date'] });
  try {
    const running = job('running', { phase: 'downloading' });
    assert.equal(isActiveJob(running), true);
    assert.equal(statusKey(running), 'ui.settings.updates.phase.downloading');
    const run = startFollow({
      responses: [statusWith(running), statusWith(job('failed', { error: 'verification' }))],
    });
    await advance(1500);
    await advance(1500);
    assert.equal(await run.done, 'ended');
    assert.equal(run.seen.at(-1).job.error, 'verification');
  } finally {
    mock.timers.reset();
  }
});

test('polling slows down after 30 s and stops after 10 minutes with a timeout', async () => {
  assert.equal(pollDelay(0), UPDATE_POLL.fastMs);
  assert.equal(pollDelay(29999), 1500);
  assert.equal(pollDelay(30000), 5000);
  mock.timers.enable({ apis: ['setTimeout', 'Date'] });
  try {
    const get = mock.fn(async () => statusWith(job('running')));
    let outcome;
    followUpdateJob({ id: ID, get }).then((value) => { outcome = value; });
    for (let i = 0; i < 300 && outcome === undefined; i++) await advance(5000);
    assert.equal(outcome, 'timeout');
    assert.ok(get.mock.callCount() < 200, `too many polls: ${get.mock.callCount()}`);
  } finally {
    mock.timers.reset();
  }
});

test('every runner error code has a message in English and Thai', () => {
  try {
    for (const code of RUNNER_ERROR_CODES) {
      const key = errorKey(code);
      assert.equal(key, `ui.settings.updates.err.${code}`);
      setLocale('en');
      assert.notEqual(t(key), key, `en message missing for ${code}`);
      setLocale('th');
      assert.notEqual(t(key), key, `th message missing for ${code}`);
    }
  } finally {
    setLocale('en');
  }
});

test('the Latest available row: not checked, up to date, newer, and plain', () => {
  assert.equal(latestState('1.1.1', ''), 'notChecked');
  assert.equal(latestState('1.1.1', null), 'notChecked');
  assert.equal(latestState('1.1.1', '1.1.1'), 'current');
  assert.equal(latestState('1.1.1', '1.2.0'), 'newer');
  assert.equal(latestState('1.10.0', '1.9.0'), 'plain');
  assert.equal(latestState('', '1.2.0'), 'plain');
});

test('job phases and states map to words; unknown phases use the generic word', () => {
  assert.equal(phaseKey({ phase: 'verifying' }), 'ui.settings.updates.phase.verifying');
  assert.equal(phaseKey({ phase: 'something-new' }), 'ui.settings.updates.phase.unknown');
  assert.equal(statusKey(job('succeeded')), 'ui.settings.updates.state.succeeded');
  assert.equal(statusKey(job('restored')), 'ui.settings.updates.state.restored');
  assert.equal(statusKey(null), 'ui.settings.updates.state.idle');
  assert.equal(statusKey(statusWith(null).job), 'ui.settings.updates.state.idle');
});

test('the image commands use the running version and never remove the volume', () => {
  const [setting, commands] = imageCommands('1.2.1');
  assert.equal(setting, 'FORMALYS_IMAGE=ghcr.io/emu479p01/formalys:v1.2.1');
  assert.match(commands, /^docker compose pull formalys\n/);
  assert.doesNotMatch(commands, /down|-v\b/);
});

test('a lost connection or an HTTP timeout is retried, not final', async () => {
  mock.timers.enable({ apis: ['setTimeout', 'Date'] });
  try {
    const failures = [new ApiError(0, 'network', 'x'), new ApiError(408, 'timeout', 'x')];
    const get = mock.fn(async () => {
      if (failures.length) throw failures.shift();
      return statusWith(job('succeeded'));
    });
    const done = followUpdateJob({ id: ID, get });
    await advance(1500);
    await advance(1500);
    await advance(1500);
    assert.equal(await done, 'ended');
    assert.equal(get.mock.callCount(), 3);
  } finally {
    mock.timers.reset();
  }
});

test('a release can be deleted only when the runner has the feature and says it is removable', () => {
  const staged = [
    { version: '1.0.2', source: 'signed', eligible: true, removable: true },
    { version: '1.0.1', source: 'bundled', eligible: false },
  ];
  const now = normalizeUpdateStatus({ features: ['restore', 'delete_staged'], staged });
  assert.equal(now.canDelete, true);
  assert.deepEqual(now.staged.map((s) => Boolean(s.removable)), [true, false]);
  // An older runner sends neither.
  assert.equal(normalizeUpdateStatus({ features: ['restore'], staged }).canDelete, false);
  assert.equal(normalizeUpdateStatus({ staged }).canDelete, false);
});

test('a deletion that finds nothing speaks of the release, in both languages', () => {
  assert.equal(errorKey('not_found', 'delete'), 'ui.settings.updates.err.release_not_found');
  assert.equal(errorKey('not_found', 'fetch'), 'ui.settings.updates.err.not_found');
  assert.equal(phaseKey({ phase: 'deleting' }), 'ui.settings.updates.phase.deleting');
  const keys = ['deleteBtn', 'deleteConfirm', 'err.release_not_found', 'phase.deleting'];
  for (const locale of ['en', 'th']) {
    setLocale(locale);
    for (const key of keys.map((k) => `ui.settings.updates.${k}`)) assert.notEqual(t(key), key, `${locale} ${key}`);
  }
  setLocale('en');
});
