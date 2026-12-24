import test from 'node:test';
import assert from 'node:assert/strict';

import {
  backupErrorKey,
  backupPhaseKey,
  formatBytes,
  isRestoreBlocked,
  restoreOutcome,
  restorePhaseKey,
  warningKey,
} from '../../web/settings/backups.js';
import { dbHealth, formatUptime, isDbHealthy } from '../../web/settings/instance.js';
import { normalizeUpdateStatus, updateJobOf } from '../../web/settings/updates.js';
import { ApiError } from '../../web/core/api.js';
import { t, setLocale } from '../../web/core/i18n.js';

const BACKUP_PHASES = ['queued', 'database', 'files', 'verifying', 'done'];
const RESTORE_PHASES = [
  'queued', 'verifying', 'preparing', 'stopping',
  'safety_backup', 'snapshot', 'trial', 'restoring', 'done',
];
const ERROR_CODES = [
  'no_space', 'storage', 'incomplete', 'corrupt', 'wrong_instance',
  'key_mismatch', 'busy', 'ticket_invalid', 'confirm_mismatch',
  'backup_invalid', 'archive_conflict', 'trial_failed', 'interrupted',
  'forbidden', 'unsupported_protocol', 'timeout', 'recovery_failed', 'owner_setup_pending',
];
const WARNING_CODES = [
  'owner_differs', 'archives_missing', 'fonts_missing', 'field_key_mismatch',
  'sessions_end', 'sso_off', 'password_from_backup', 'owner_setup_pending',
];

function assertBothLocales(key) {
  setLocale('en');
  const en = t(key);
  assert.notEqual(en, key, `missing en translation for ${key}`);
  setLocale('th');
  const th = t(key);
  assert.notEqual(th, key, `missing th translation for ${key}`);
}

test('every backup phase, restore phase, warning, and error code has English and Thai text', () => {
  try {
    for (const p of BACKUP_PHASES) assertBothLocales(backupPhaseKey({ phase: p }));
    for (const p of RESTORE_PHASES) assertBothLocales(restorePhaseKey({ phase: p }));
    for (const w of WARNING_CODES) assertBothLocales(warningKey(w));
    for (const e of ERROR_CODES) assertBothLocales(backupErrorKey(e));
    assertBothLocales('ui.settings.tabBackups');
    assertBothLocales('ui.settings.backups.restoreUnavailableTitle');
    assertBothLocales('ui.settings.backups.keysNoteTitle');
    assertBothLocales('ui.settings.instance.dbHealthTitle');
    assertBothLocales('ui.settings.instance.largestTablesTitle');
    assertBothLocales('ui.settings.instance.tryAgain');
    for (const key of ['healthPartial', 'notChecked', 'memoryOfHost']) {
      assertBothLocales(`ui.settings.instance.${key}`);
    }
    for (const key of ['restoreUnknown', 'lastRestore.succeeded', 'lastRestore.restored', 'lastRestore.failed']) {
      assertBothLocales(`ui.settings.backups.${key}`);
    }
  } finally {
    setLocale('en');
  }
});

test('unknown backup/restore phases and error codes fall back cleanly', () => {
  assert.equal(backupPhaseKey({ phase: 'mystery' }), 'ui.settings.backups.phase.unknown');
  assert.equal(restorePhaseKey({ phase: 'mystery' }), 'ui.settings.backups.restorePhase.unknown');
  assert.equal(backupErrorKey('mystery'), 'ui.settings.backups.err.unknown');
  assert.equal(warningKey('mystery'), null);
});

test('field_key_mismatch blocks restore while other warnings do not', () => {
  assert.equal(isRestoreBlocked({ warnings: ['sessions_end', 'sso_off', 'password_from_backup'] }), false);
  assert.equal(isRestoreBlocked({ warnings: ['archives_missing', 'fonts_missing'] }), false);
  assert.equal(isRestoreBlocked({ warnings: ['field_key_mismatch', 'sessions_end'] }), true);
  assert.equal(isRestoreBlocked(null), false);
});

test('updates.js ignores runner jobs with op "restore"', () => {
  const restoreJob = { id: '1700000000-0123456789abcdef0123456789abcdef', op: 'restore', state: 'running', phase: 'safety_backup' };
  const applyJob = { id: '1700000000-0123456789abcdef0123456789abcdef', op: 'apply', state: 'running', phase: 'trial' };

  assert.equal(updateJobOf({ job: restoreJob }), null);
  assert.deepEqual(updateJobOf({ job: applyJob }), applyJob);
  assert.equal(updateJobOf({ job: null }), null);

  const normalized = normalizeUpdateStatus({ current: '1.3.0', job: restoreJob, last_switch: null, staged: [] });
  assert.equal(normalized.phase, 'idle');
});

test('instance.js helpers format uptime and evaluate database health', () => {
  assert.equal(formatUptime(42), '42s');
  assert.equal(formatUptime(125), '2m 5s');
  assert.equal(formatUptime(3660), '1h 1m');
  assert.equal(formatUptime(90060), '1d 1h 1m');

  assert.equal(isDbHealthy({ data: { quickCheck: ['ok'], foreignKeyViolations: 0 } }), true);
  assert.equal(isDbHealthy({ data: { quickCheck: ['row 1 missing from index'], foreignKeyViolations: 0 } }), false);
  assert.equal(isDbHealthy({ data: { quickCheck: ['ok'], foreignKeyViolations: 2 } }), false);
  assert.equal(isDbHealthy({ data: { quickCheck: [], foreignKeyViolations: 0 } }), false);
  assert.equal(isDbHealthy(null), false);
});

test('formatBytes formats sizes cleanly', () => {
  assert.equal(formatBytes(0), '0 B');
  assert.equal(formatBytes(512), '512 B');
  assert.equal(formatBytes(2048), '2.0 KB');
  assert.equal(formatBytes(5 * 1024 * 1024), '5.0 MB');
  assert.equal(formatBytes(2 * 1024 * 1024 * 1024), '2.00 GB');
  assert.equal(formatBytes(null), '—');
});

test('a restore that was lost from sight is unknown unless the database was already swapped', () => {
  const signedOut = new ApiError(401, 'unauthenticated', 'x');
  const running = { op: 'restore', state: 'running' };
  for (const phase of [null, 'queued', 'preparing', 'stopping', 'safety_backup', 'snapshot', 'restoring']) {
    assert.equal(restoreOutcome({ error: signedOut, phase, job: running }).kind, 'unknown', phase);
    assert.equal(restoreOutcome({ result: 'timeout', lost: true, phase, job: running }).kind, 'unknown', phase);
    // Gone and back without the session: the restored database is running.
    assert.equal(restoreOutcome({ error: signedOut, lost: true, phase, job: running }).kind, 'session_ended', phase);
  }
  for (const phase of ['trial', 'done']) {
    assert.equal(restoreOutcome({ error: signedOut, phase, job: running }).kind, 'session_ended');
    assert.equal(restoreOutcome({ result: 'timeout', lost: true, phase, job: running }).kind, 'session_ended');
  }
  assert.equal(restoreOutcome({ result: 'timeout', lost: false, phase: 'preparing', job: running }).kind, 'timeout');
  assert.equal(restoreOutcome({ result: 'ended', job: { state: 'restored' } }).kind, 'ended');
  assert.equal(restoreOutcome({ result: 'ended', job: running }).kind, 'unknown');
});

test('owner_setup_pending blocks the restore button', () => {
  assert.equal(isRestoreBlocked({ warnings: ['owner_setup_pending'] }), true);
});

test('a table that was not checked is never reported as healthy', () => {
  const data = { quickCheck: ['ok'], foreignKeyViolations: 0 };
  assert.equal(dbHealth({ data, notChecked: [] }), 'ok');
  assert.equal(dbHealth({ data, notChecked: ['Invoice'] }), 'partial');
  assert.equal(isDbHealthy({ data, notChecked: ['Invoice'] }), false);
});
