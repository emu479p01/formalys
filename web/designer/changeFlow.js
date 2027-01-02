/**
 * Unified Change-Set Review & Apply modal for the Designer (P12 #1, #9, #14 + C1).
 *
 * Every mutation (wizard, artifact create/edit/delete, model create/edit, package import)
 * runs through: validate -> readable diff + schema effects + expiry + risk warnings -> confirm -> apply.
 *
 * Stale revision handling (P12 #1):
 *  - NEVER overwrites another person's concurrent edit automatically!
 *  - Computes field-by-field differences between the user's draft and the current server copy.
 *  - Defaults conflicting fields to "Keep server" so concurrent work is preserved unless
 *    the user explicitly chooses "Keep mine" per field OR explicitly confirms "Replace server version".
 */

import { el, clearNode, renderBanner, openModal, confirmDialog } from '../core/dom.js';
import { t } from '../core/i18n.js';
import { ApiError } from '../core/api.js';
import { isExecutableKind, kindLabel } from './model.js';

function isStaleRevisionError(err) {
  if (!(err instanceof ApiError)) return false;
  if (err.status === 409 && err.code === 'stale_revision') return true;
  const diags = err.payload?.diagnostics;
  return Array.isArray(diags) && diags.some((d) => d?.code === 'stale_revision');
}

function isExpiredPreviewError(err) {
  return err instanceof ApiError && (err.status === 410 || err.code === 'preview_expired');
}

function formatExpiry(expiresAt) {
  if (!expiresAt) return '10m';
  const ms = typeof expiresAt === 'number'
    ? (expiresAt > 1e12 ? expiresAt : expiresAt * 1000)
    : Date.parse(expiresAt);
  if (Number.isNaN(ms)) return String(expiresAt);
  return new Date(ms).toLocaleTimeString([], { hour: '2-digit', minute: '2-digit', second: '2-digit' });
}

function opLabel(op) {
  if (op === 'create') return t('ui.designer.review.opCreate');
  if (op === 'delete') return t('ui.designer.review.opDelete');
  return t('ui.designer.review.opUpdate');
}

function stableJson(val) {
  if (val === undefined) return 'undefined';
  return JSON.stringify(val);
}

function summarizeVal(val) {
  if (val === undefined) return t('ui.common.none');
  if (typeof val === 'string') return val;
  if (typeof val === 'number' || typeof val === 'boolean' || val === null) return String(val);
  const text = JSON.stringify(val, null, 2);
  return text.length > 180 ? `${text.slice(0, 177)}…` : text;
}

function isPlainObject(val) {
  return Boolean(val && typeof val === 'object' && !Array.isArray(val));
}

function itemIdentityKey(item) {
  if (!isPlainObject(item)) return null;
  if (typeof item.id === 'string' && item.id) return `id:${item.id}`;
  if (typeof item.name === 'string' && item.name) return `name:${item.name}`;
  return null;
}

function isKeyedObjectArray(arr) {
  return Array.isArray(arr) && arr.length > 0 && arr.every((x) => itemIdentityKey(x) !== null);
}

/**
 * Pure helper: computes differing fields between user draft and server artifact.
 * P12 #1: compares inside plain objects by key (e.g. `resources.label_a`) and inside
 * arrays of objects carrying `id` or `name` by item identity (e.g. `fields[name=code]`).
 */
export function diffArtifactFields(draftArt, serverArt) {
  const skip = new Set(['kind', 'name', 'app', 'model', 'layer']);
  const diffs = [];
  const keys = new Set([
    ...Object.keys(draftArt || {}),
    ...Object.keys(serverArt || {}),
  ]);
  for (const k of keys) {
    if (skip.has(k)) continue;
    const mine = draftArt?.[k];
    const server = serverArt?.[k];
    if (stableJson(mine) === stableJson(server)) continue;

    if (isPlainObject(mine) && isPlainObject(server)) {
      const subKeys = new Set([...Object.keys(mine), ...Object.keys(server)]);
      for (const sk of subKeys) {
        if (stableJson(mine[sk]) !== stableJson(server[sk])) {
          diffs.push({
            key: `${k}.${sk}`,
            mine: mine[sk],
            server: server[sk],
          });
        }
      }
      continue;
    }

    if (
      (Array.isArray(mine) || Array.isArray(server)) &&
      (isKeyedObjectArray(mine) || isKeyedObjectArray(server)) &&
      (Array.isArray(mine) ? mine.every((x) => itemIdentityKey(x) !== null) : mine === undefined) &&
      (Array.isArray(server) ? server.every((x) => itemIdentityKey(x) !== null) : server === undefined)
    ) {
      const mMap = new Map((mine || []).map((x) => [itemIdentityKey(x), x]));
      const sMap = new Map((server || []).map((x) => [itemIdentityKey(x), x]));
      const idKeys = new Set([...mMap.keys(), ...sMap.keys()]);
      for (const ik of idKeys) {
        const mv = mMap.get(ik);
        const sv = sMap.get(ik);
        if (stableJson(mv) !== stableJson(sv)) {
          diffs.push({
            key: `${k}[${ik}]`,
            mine: mv,
            server: sv,
          });
        }
      }
      continue;
    }

    diffs.push({ key: k, mine, server });
  }
  return diffs;
}

/**
 * The stored artifact an operation is about: one name may be in two models of an app.
 * What the operation does not say is accepted only when exactly one artifact fits.
 */
function serverArtifactFor(op, serverList) {
  const named = serverList.filter((a) => a.kind === op.kind && a.name === op.name);
  const app = op.artifact?.app ?? op.app;
  const model = op.artifact?.model ?? op.model;
  const fits = named.filter((a) => (!app || a.app === app) && (!model || a.model === model));
  return fits.length === 1 ? fits[0] : null;
}

export function buildMergedArtifact(draftArt, serverArt, choices) {
  const base = JSON.parse(JSON.stringify(serverArt || {}));
  for (const [key, choice] of Object.entries(choices || {})) {
    if (choice !== 'mine') continue;

    // Nested plain object field: `parent.child`
    const dotIdx = key.indexOf('.');
    const bracketIdx = key.indexOf('[');
    if (dotIdx > 0 && (bracketIdx === -1 || dotIdx < bracketIdx)) {
      const parentKey = key.slice(0, dotIdx);
      const childKey = key.slice(dotIdx + 1);
      const mineParent = draftArt?.[parentKey];
      if (!isPlainObject(base[parentKey])) base[parentKey] = {};
      if (isPlainObject(mineParent) && Object.prototype.hasOwnProperty.call(mineParent, childKey) && mineParent[childKey] !== undefined) {
        base[parentKey][childKey] = JSON.parse(JSON.stringify(mineParent[childKey]));
      } else {
        delete base[parentKey][childKey];
      }
      continue;
    }

    // Keyed array item: `arr[id:foo]` or `arr[name:bar]`
    const arrMatch = /^([^[]+)\[((?:id|name):[^\]]+)\]$/.exec(key);
    if (arrMatch) {
      const arrKey = arrMatch[1];
      const ik = arrMatch[2];
      const mineArr = Array.isArray(draftArt?.[arrKey]) ? draftArt[arrKey] : [];
      const mineItem = mineArr.find((x) => itemIdentityKey(x) === ik);
      if (!Array.isArray(base[arrKey])) base[arrKey] = [];
      const existingIdx = base[arrKey].findIndex((x) => itemIdentityKey(x) === ik);
      if (mineItem !== undefined) {
        const cloned = JSON.parse(JSON.stringify(mineItem));
        if (existingIdx >= 0) base[arrKey][existingIdx] = cloned;
        else base[arrKey].push(cloned);
      } else if (existingIdx >= 0) {
        base[arrKey].splice(existingIdx, 1);
      }
      continue;
    }

    if (draftArt && Object.prototype.hasOwnProperty.call(draftArt, key) && draftArt[key] !== undefined) {
      base[key] = JSON.parse(JSON.stringify(draftArt[key]));
    } else {
      delete base[key];
    }
  }
  return base;
}

function renderDiffTable(diff = []) {
  if (!diff.length) {
    return el('p', { className: 'muted-text', text: t('ui.designer.review.noChanges') });
  }
  return el('div', { className: 'table-scroll' }, [
    el('table', { className: 'data-table responsive-table', 'data-testid': 'changeset-diff-table' }, [
      el('thead', null, el('tr', null, [
        el('th', { text: t('ui.designer.review.colOp') }),
        el('th', { text: t('ui.designer.review.colKind') }),
        el('th', { text: t('ui.designer.review.colName') }),
        el('th', { text: t('ui.designer.review.colRisk') }),
      ])),
      el('tbody', null, diff.map((item) => {
        const opClass = item.op === 'delete'
          ? 'badge badge-danger'
          : item.op === 'create'
            ? 'badge badge-success'
            : 'badge badge-owner';
        return el('tr', { 'data-op': item.op, 'data-kind': item.kind }, [
          el('td', { 'data-label': t('ui.designer.review.colOp') }, el('span', { className: opClass, text: opLabel(item.op) })),
          el('td', { 'data-label': t('ui.designer.review.colKind'), text: kindLabel(item.kind, t) }),
          el('td', { 'data-label': t('ui.designer.review.colName'), className: 'mono', text: item.name }),
          el('td', { 'data-label': t('ui.designer.review.colRisk') }, item.highRisk
            ? el('span', { className: 'badge badge-warning', text: t('ui.designer.review.riskHigh') })
            : el('span', { className: 'badge badge-neutral', text: t('ui.designer.review.riskStandard') })),
        ]);
      })),
    ]),
  ]);
}

function renderEffects(effects = []) {
  if (!effects.length) return null;
  return el('div', { className: 'review-section' }, [
    el('h3', { className: 'review-subheading', text: t('ui.designer.review.effectsHeading') }),
    el('ul', { className: 'review-list', 'data-testid': 'changeset-effects-list' }, effects.map((eff) => {
      const badgeClass = eff.type === 'orphan-table'
        ? 'badge badge-danger'
        : eff.type === 'create-table' || eff.type === 'add-field'
          ? 'badge badge-owner'
          : 'badge badge-neutral';
      return el('li', { className: 'review-list-row' }, [
        el('span', { className: badgeClass, text: eff.type }),
        el('span', { className: 'mono', text: eff.target }),
      ]);
    })),
  ]);
}

function renderErrorsList(diagnostics = [], registryErrors = []) {
  const items = [
    ...diagnostics.map((d) => `${d.path || '/'}: ${d.message || d.code}`),
    ...registryErrors.map((e) => `${e.kind ? `${kindLabel(e.kind, t)} ` : ''}${e.name || ''}: ${e.error}`),
  ];
  if (!items.length) return null;
  return el('ul', { className: 'review-error-list', 'data-testid': 'changeset-errors-list' }, items.map((line) =>
    el('li', { className: 'mono', text: line }),
  ));
}

function renderWarningsList(warnings = []) {
  if (!warnings.length) return null;
  return el('div', { className: 'review-section' }, [
    el('h3', { className: 'review-subheading', text: t('ui.designer.review.warningsHeading') }),
    el('ul', { className: 'review-list' }, warnings.map((w) =>
      el('li', { className: 'muted-text', text: `${w.path || ''}: ${w.message || w.code}` }),
    )),
  ]);
}

/** Installed and incoming version of each model in a package; null without any. */
export function renderPackageVersions(preview) {
  const versions = Array.isArray(preview?.package?.versions) ? preview.package.versions : [];
  if (!versions.length) return null;
  const heads = [
    t('ui.designer.modelPlacement'),
    t('ui.designer.layer'),
    t('ui.designer.packages.versionInstalled'),
    t('ui.designer.packages.versionIncoming'),
  ];
  const notSet = t('ui.designer.versionNotSet');
  return el('div', { className: 'review-section' }, [
    el('h3', { className: 'review-subheading', text: t('ui.designer.packages.versionsHeading') }),
    goesBackToOlderVersion(preview)
      ? el('div', { 'data-testid': 'pkg-older-warning' }, [
          renderBanner({ type: 'warning', text: t('ui.designer.packages.olderWarning') }),
        ])
      : null,
    el('div', { className: 'table-scroll' }, [
      el('table', { className: 'data-table responsive-table', 'data-testid': 'pkg-versions' }, [
        el('thead', null, el('tr', null, heads.map((text) => el('th', { text })))),
        el('tbody', null, versions.map((v) => el('tr', null, [
          v.model, v.layer, v.installed || notSet, v.incoming || notSet,
        ].map((text, i) => el('td', { 'data-label': heads[i], className: 'mono', text }))))),
      ]),
    ]),
  ]);
}

export function goesBackToOlderVersion(preview) {
  return Boolean(preview?.package?.versions?.some((v) => v.older));
}

/** The confirmation of its own that going back to an older version needs. */
export function renderOlderVersionCheck(checked, onChange) {
  const cb = el('input', {
    type: 'checkbox',
    checked,
    'data-testid': 'pkg-confirm-older',
    onChange: () => onChange(cb.checked),
  });
  return el('label', { className: 'checkbox-row high-risk-confirm-box' }, [
    cb,
    t('ui.designer.packages.olderCheck'),
  ]);
}

/**
 * Normalizes a server response from /api/designer/change-sets/validate (or package import preview).
 * Guarantees that every screen either renders a real diff, a real error list, or an explicit
 * plain-language error with a next step — never a blank modal or fake "No changes".
 */
export function normalizePreviewResponse(raw, fallbackMessage) {
  if (!isPlainObject(raw)) {
    return { ok: false, message: fallbackMessage };
  }
  if (raw.valid === false) {
    const diagnostics = Array.isArray(raw.diagnostics) ? raw.diagnostics : [];
    const registryErrors = Array.isArray(raw.registryErrors) ? raw.registryErrors : [];
    if (diagnostics.length > 0 || registryErrors.length > 0) {
      return { ok: true, preview: raw };
    }
    const detail = (typeof raw.error === 'string' && raw.error.trim())
      || (typeof raw.message === 'string' && raw.message.trim())
      || '';
    if (detail) {
      return {
        ok: true,
        preview: {
          ...raw,
          diagnostics: [{ path: '/', code: raw.code || 'invalid', message: detail }],
          registryErrors: [],
        },
      };
    }
    return { ok: false, message: fallbackMessage };
  }
  const hasDiff = Array.isArray(raw.diff);
  const hasPreviewId = typeof raw.previewId === 'string' && raw.previewId.length > 0;
  if (!hasDiff || !hasPreviewId) {
    return { ok: false, message: fallbackMessage };
  }
  return { ok: true, preview: raw };
}

/**
 * Opens the unified Validate -> Diff -> Confirm -> Apply workflow modal.
 */
export async function openChangeReviewModal({
  store,
  baseRevision,
  description,
  operations,
  onApplied,
  onReloadServer = null,
  onClosed = null,
}) {
  const originalBaseRevision = baseRevision || store.revision;
  let currentBaseRevision = originalBaseRevision;
  let activeOperations = JSON.parse(JSON.stringify(operations));
  let preview = null;
  let validationErr = null;
  let staleServerArtifacts = null;
  let mergeChoicesByOp = new Map(); // opIdx -> { [fieldKey]: 'mine' | 'server' }
  let comparedByOp = new Map(); // opIdx -> { [fieldKey]: both values as compared }
  let lapsedByOp = new Map(); // opIdx -> fields whose "keep mine" no longer holds
  let expiredError = false;
  // Why a new check of an expired or stale preview did not get an answer.
  let recheckError = null;
  // The server answered stale and there is no comparison to show yet.
  let staleUnread = false;
  let highRiskConfirmed = false;
  let busy = false;
  // From the confirm button until the saved item is loaded.
  let saving = false;
  let closeModal = () => {};

  const bodyHost = el('div', { className: 'form-stack', 'data-testid': 'change-review-modal' });
  const footerHost = el('div', { className: 'modal-footer-inline' });

  // A choice holds while both values it was made on are unchanged.
  function initMergeChoices(snap) {
    const [earlier, compared, lapsed] = [mergeChoicesByOp, comparedByOp, lapsedByOp];
    mergeChoicesByOp = new Map();
    comparedByOp = new Map();
    lapsedByOp = new Map();
    const serverList = snap?.artifacts || [];
    activeOperations.forEach((op, idx) => {
      if (op.op !== 'upsert') return;
      const serverArt = serverArtifactFor(op, serverList);
      if (!serverArt) return;
      const diffs = diffArtifactFields(op.artifact, serverArt);
      const map = {};
      const values = {};
      const again = new Set();
      for (const d of diffs) {
        values[d.key] = stableJson([d.mine, d.server]);
        const mine = earlier.get(idx)?.[d.key] === 'mine';
        const same = compared.get(idx)?.[d.key] === values[d.key];
        // Default to 'server' so another person's concurrent edit is NEVER overwritten by default (P12 #1)
        map[d.key] = mine && same ? 'mine' : 'server';
        if ((mine && !same) || (lapsed.get(idx)?.has(d.key) && same)) again.add(d.key);
      }
      mergeChoicesByOp.set(idx, map);
      comparedByOp.set(idx, values);
      lapsedByOp.set(idx, again);
    });
  }

  // Reads the present workspace to compare the draft with.
  async function readStaleComparison() {
    const snap = await store.snapshot();
    staleServerArtifacts = snap;
    staleUnread = false;
    initMergeChoices(snap);
  }

  async function retryStaleComparison() {
    busy = true;
    recheckError = null;
    renderBody();
    try {
      await readStaleComparison();
    } catch (err) {
      recheckError = err;
    } finally {
      busy = false;
      renderBody();
    }
  }

  async function runValidate(overrideRevision = null, overrideOperations = null) {
    // Restored when the new check fails, so that it can be asked for again.
    const before = expiredError || staleServerArtifacts
      ? { expiredError, staleServerArtifacts, currentBaseRevision, activeOperations }
      : null;
    recheckError = null;
    busy = true;
    validationErr = null;
    staleServerArtifacts = null;
    expiredError = false;
    preview = null;
    highRiskConfirmed = false;
    if (overrideRevision) currentBaseRevision = overrideRevision;
    if (overrideOperations) activeOperations = overrideOperations;
    renderBody();

    try {
      const payload = {
        version: 1,
        baseRevision: currentBaseRevision,
        source: 'designer',
        description: description || t('ui.designer.review.title'),
        operations: activeOperations,
      };
      const rawPreview = await store.validateChangeSet(payload);
      const norm = normalizePreviewResponse(rawPreview, t('ui.designer.review.unexpectedResponse'));
      if (!norm.ok) {
        validationErr = new Error(norm.message);
      } else {
        preview = norm.preview;
      }
    } catch (err) {
      if (isStaleRevisionError(err)) {
        validationErr = err;
        try {
          await readStaleComparison();
        } catch (readErr) {
          // The earlier comparison stays, with its choices; else reading can be tried again.
          if (before) ({ expiredError, staleServerArtifacts, currentBaseRevision, activeOperations } = before);
          else staleUnread = true;
          recheckError = readErr;
        }
      } else if (err instanceof ApiError && err.status === 422 && err.payload) {
        const norm = normalizePreviewResponse(err.payload, t('ui.designer.review.unexpectedResponse'));
        if (norm.ok) {
          preview = norm.preview;
        } else {
          validationErr = new Error(err.message || norm.message);
        }
      } else if (before) {
        ({ expiredError, staleServerArtifacts, currentBaseRevision, activeOperations } = before);
        recheckError = err;
      } else {
        validationErr = err;
      }
    } finally {
      busy = false;
      renderBody();
    }
  }

  async function runApply() {
    if (!preview?.previewId || busy) return;
    busy = true;
    saving = true;
    recheckError = null;
    validationErr = null;
    expiredError = false;
    renderBody();
    try {
      const needsHighRisk = Boolean(
        preview.destructive ||
        (preview.diff || []).some((d) => d.highRisk === true || isExecutableKind(d.kind)),
      );
      const res = await store.applyChangeSet(preview.previewId, {
        confirmHighRisk: needsHighRisk && highRiskConfirmed,
      });
      store.rememberOrphansFromEffects(preview.schemaEffects || []);
      // The dialog stays over the page while it reloads: what is typed into the editor
      // of before would be lost with it.
      try {
        if (onApplied) await onApplied(res, preview);
      } finally {
        saving = false;
        closeModal('applied');
      }
    } catch (err) {
      saving = false;
      if (isExpiredPreviewError(err)) {
        expiredError = true;
        validationErr = err;
      } else if (isStaleRevisionError(err)) {
        validationErr = err;
        try {
          await readStaleComparison();
        } catch (readErr) {
          staleUnread = true;
          recheckError = readErr;
        }
      } else {
        validationErr = err;
      }
      busy = false;
      renderBody();
    }
  }

  function recheckBanner() {
    const text = recheckError instanceof ApiError ? recheckError.message : String(recheckError);
    return renderBanner({ type: 'error', text });
  }

  function renderStaleComparison() {
    const serverList = staleServerArtifacts?.artifacts || [];

    bodyHost.appendChild(
      renderBanner({
        type: 'warning',
        text: `${t('ui.designer.review.staleTitle')}: ${t('ui.designer.review.staleDesc')}`,
      }),
    );

    if (recheckError) bodyHost.appendChild(recheckBanner());

    let hasMergeableDiffs = false;

    activeOperations.forEach((op, opIdx) => {
      const serverArt = serverArtifactFor(op, serverList);
      const draftText = op.op === 'delete'
        ? `${opLabel('delete')} ${kindLabel(op.kind, t)} ${op.name}`
        : JSON.stringify(op.artifact, null, 2);
      const serverText = serverArt
        ? JSON.stringify(serverArt, null, 2)
        : t('ui.designer.review.notOnServer');

      // Field-by-field conflict resolution table when both draft and server exist
      if (op.op === 'upsert' && serverArt) {
        const diffs = diffArtifactFields(op.artifact, serverArt);
        const choices = mergeChoicesByOp.get(opIdx) || {};
        if (diffs.length > 0) {
          hasMergeableDiffs = true;
          bodyHost.appendChild(
            el('div', { className: 'review-section', 'data-testid': 'stale-merge-table' }, [
              el('h4', { className: 'review-subheading', text: `${t('ui.designer.review.mergeHeading')} — ${op.name}` }),
              el('div', { className: 'table-scroll' }, [
                el('table', { className: 'data-table' }, [
                  el('thead', null, el('tr', null, [
                    el('th', { text: t('ui.designer.review.colField') }),
                    el('th', { text: t('ui.designer.review.colMine') }),
                    el('th', { text: t('ui.designer.review.colServer') }),
                    el('th', { text: t('ui.designer.review.colChoice') }),
                  ])),
                  el('tbody', null, diffs.map((d) => {
                    const currentChoice = choices[d.key] || 'server';
                    const mineBtn = el('button', {
                      type: 'button',
                      className: currentChoice === 'mine' ? 'btn btn-primary btn-sm' : 'btn btn-sm',
                      'aria-pressed': String(currentChoice === 'mine'),
                      'data-testid': `stale-choice-mine-${d.key}`,
                      text: t('ui.designer.review.keepMine'),
                      onClick: () => {
                        choices[d.key] = 'mine';
                        lapsedByOp.get(opIdx)?.delete(d.key);
                        mergeChoicesByOp.set(opIdx, choices);
                        renderBody();
                      },
                    });
                    const serverBtn = el('button', {
                      type: 'button',
                      className: currentChoice === 'server' ? 'btn btn-primary btn-sm' : 'btn btn-sm',
                      'aria-pressed': String(currentChoice === 'server'),
                      'data-testid': `stale-choice-server-${d.key}`,
                      text: t('ui.designer.review.keepServer'),
                      onClick: () => {
                        choices[d.key] = 'server';
                        lapsedByOp.get(opIdx)?.delete(d.key);
                        mergeChoicesByOp.set(opIdx, choices);
                        renderBody();
                      },
                    });
                    return el('tr', { 'data-testid': `stale-diff-row-${d.key}` }, [
                      el('td', { className: 'mono', text: d.key }),
                      el('td', { className: 'mono', text: summarizeVal(d.mine) }),
                      el('td', { className: 'mono', text: summarizeVal(d.server) }),
                      el('td', null, [
                        el('div', { className: 'row-actions' }, [mineBtn, serverBtn]),
                        lapsedByOp.get(opIdx)?.has(d.key)
                          ? el('span', {
                              className: 'badge badge-warning',
                              'data-testid': `stale-choose-again-${d.key}`,
                              text: t('ui.designer.review.chooseAgain'),
                            })
                          : null,
                      ]),
                    ]);
                  })),
                ]),
              ]),
            ]),
          );
        }
      }

      // Full side-by-side comparison disclosure
      bodyHost.appendChild(
        el('div', { className: 'stale-compare-grid', 'data-testid': 'stale-revision-compare' }, [
          el('div', { className: 'stale-col' }, [
            el('h4', { className: 'review-subheading', text: `${t('ui.designer.review.yourDraft')} (${op.name})` }),
            el('pre', { className: 'code-compare', text: draftText }),
          ]),
          el('div', { className: 'stale-col' }, [
            el('h4', { className: 'review-subheading', text: `${t('ui.designer.review.serverCurrent')} (${op.name})` }),
            el('pre', { className: 'code-compare', text: serverText }),
          ]),
        ]),
      );
    });

    footerHost.appendChild(
      el('button', {
        type: 'button',
        className: 'btn',
        text: t('ui.designer.review.keepEditing'),
        onClick: () => closeModal('cancel'),
      }),
    );
    if (onReloadServer) {
      footerHost.appendChild(
        el('button', {
          type: 'button',
          className: 'btn',
          'data-testid': 'btn-stale-reload-server',
          text: t('ui.designer.review.reloadServerBtn'),
          onClick: async () => {
            closeModal('reload');
            await store.load();
            await onReloadServer(staleServerArtifacts);
          },
        }),
      );
    }
    if (staleServerArtifacts?.revision) {
      if (hasMergeableDiffs) {
        footerHost.appendChild(
          el('button', {
            type: 'button',
            className: 'btn btn-primary',
            'data-testid': 'btn-stale-merge',
            text: t('ui.designer.review.applyMergedBtn'),
            onClick: () => {
              const mergedOps = activeOperations.map((op, idx) => {
                if (op.op !== 'upsert') return op;
                const serverArt = serverArtifactFor(op, serverList);
                if (!serverArt) return op;
                const choices = mergeChoicesByOp.get(idx) || {};
                return {
                  ...op,
                  artifact: buildMergedArtifact(op.artifact, serverArt, choices),
                };
              });
              void runValidate(staleServerArtifacts.revision, mergedOps);
            },
          }),
        );
      }

      // Explicit opt-in "Replace server version" button with confirmation (never silent overwrite!)
      footerHost.appendChild(
        el('button', {
          type: 'button',
          className: 'btn btn-danger',
          'data-testid': 'btn-stale-replace',
          text: t('ui.designer.review.replaceServerBtn'),
          onClick: async () => {
            const ok = await confirmDialog({
              title: t('ui.designer.review.replaceServerBtn'),
              message: t('ui.designer.review.replaceServerConfirm'),
              confirmLabel: t('ui.designer.review.replaceServerBtn'),
              cancelLabel: t('ui.common.cancel'),
              danger: true,
            });
            if (!ok) return;
            void runValidate(staleServerArtifacts.revision, activeOperations);
          },
        }),
      );
    }
  }

  function renderBody() {
    clearNode(bodyHost);
    clearNode(footerHost);

    if (busy) {
      bodyHost.appendChild(el('p', { className: 'muted-text', text: t('ui.common.loading') }));
      return;
    }

    if (staleServerArtifacts) {
      renderStaleComparison();
      return;
    }

    if (staleUnread) {
      bodyHost.appendChild(
        renderBanner({
          type: 'warning',
          text: `${t('ui.designer.review.staleTitle')}: ${t('ui.designer.review.staleDesc')}`,
        }),
      );
      if (recheckError) bodyHost.appendChild(recheckBanner());
      footerHost.appendChild(
        el('button', {
          type: 'button',
          className: 'btn',
          text: t('ui.designer.review.keepEditing'),
          onClick: () => closeModal('cancel'),
        }),
      );
      footerHost.appendChild(
        el('button', {
          type: 'button',
          className: 'btn btn-primary',
          'data-testid': 'btn-stale-retry',
          text: t('ui.designer.review.revalidateBtn'),
          onClick: () => void retryStaleComparison(),
        }),
      );
      return;
    }

    if (expiredError) {
      bodyHost.appendChild(
        renderBanner({ type: 'warning', text: t('ui.designer.review.expiredBanner') }),
      );
      if (recheckError) bodyHost.appendChild(recheckBanner());
      footerHost.appendChild(
        el('button', {
          type: 'button',
          className: 'btn',
          text: t('ui.designer.review.keepEditing'),
          onClick: () => closeModal('cancel'),
        }),
      );
      footerHost.appendChild(
        el('button', {
          type: 'button',
          className: 'btn btn-primary',
          'data-testid': 'btn-revalidate-expired',
          text: t('ui.designer.review.revalidateBtn'),
          onClick: async () => {
            await runValidate(originalBaseRevision);
          },
        }),
      );
      return;
    }

    if (validationErr && !preview) {
      bodyHost.appendChild(
        renderBanner({
          type: 'error',
          text: validationErr instanceof ApiError ? validationErr.message : String(validationErr),
        }),
      );
      footerHost.appendChild(
        el('button', {
          type: 'button',
          className: 'btn',
          text: t('ui.common.close'),
          onClick: () => closeModal('error'),
        }),
      );
      return;
    }

    if (!preview) {
      bodyHost.appendChild(
        renderBanner({ type: 'error', text: t('ui.designer.review.unexpectedResponse') }),
      );
      footerHost.appendChild(
        el('button', {
          type: 'button',
          className: 'btn',
          text: t('ui.common.close'),
          onClick: () => closeModal('error'),
        }),
      );
      return;
    }

    const valid = preview.valid !== false;
    const diff = Array.isArray(preview.diff) ? preview.diff : [];
    const effects = Array.isArray(preview.schemaEffects) ? preview.schemaEffects : [];
    const diagnostics = Array.isArray(preview.diagnostics) ? preview.diagnostics : [];
    const registryErrors = Array.isArray(preview.registryErrors) ? preview.registryErrors : [];
    const warnings = Array.isArray(preview.warnings) ? preview.warnings : [];

    // A save that failed does not stand under "All checks passed".
    if (!valid || !validationErr) {
      bodyHost.appendChild(
        renderBanner({
          type: valid ? 'success' : 'error',
          text: valid ? t('ui.designer.review.validBanner') : t('ui.designer.review.invalidBanner'),
        }),
      );
    }

    if (validationErr) {
      bodyHost.appendChild(
        renderBanner({
          type: 'error',
          text: validationErr instanceof ApiError ? validationErr.message : String(validationErr),
        }),
      );
    }

    const errList = renderErrorsList(diagnostics, registryErrors);
    if (errList) bodyHost.appendChild(errList);

    const hasExec = diff.some((d) => isExecutableKind(d.kind));
    const hasDestructive = Boolean(preview.destructive || diff.some((d) => d.op === 'delete' && d.highRisk));
    const needsHighRisk = Boolean(hasDestructive || hasExec || diff.some((d) => d.highRisk === true));

    if (hasDestructive) {
      bodyHost.appendChild(
        renderBanner({ type: 'warning', text: t('ui.designer.review.destructiveBanner') }),
      );
    }
    if (hasExec) {
      bodyHost.appendChild(
        renderBanner({ type: 'warning', text: t('ui.designer.review.execBanner') }),
      );
    }

    bodyHost.appendChild(
      el('div', { className: 'review-section' }, [
        el('h3', { className: 'review-subheading', text: t('ui.designer.review.diffHeading') }),
        renderDiffTable(diff),
      ]),
    );

    const effNode = renderEffects(effects);
    if (effNode) bodyHost.appendChild(effNode);

    const warnNode = renderWarningsList(warnings);
    if (warnNode) bodyHost.appendChild(warnNode);

    if (valid && preview.expiresAt) {
      bodyHost.appendChild(
        el('p', {
          className: 'field-hint',
          'data-testid': 'preview-expiry-notice',
          text: t('ui.designer.review.expiryNotice', { time: formatExpiry(preview.expiresAt) }),
        }),
      );
    }

    const applyBtn = el('button', {
      type: 'button',
      className: hasDestructive ? 'btn btn-danger' : 'btn btn-primary',
      'data-testid': 'btn-confirm-apply',
      disabled: !valid || !preview.previewId || (needsHighRisk && !highRiskConfirmed),
      text: t('ui.designer.review.applyBtn'),
      onClick: () => void runApply(),
    });

    if (valid && needsHighRisk) {
      const cb = el('input', {
        type: 'checkbox',
        id: 'confirm-high-risk-cb',
        checked: highRiskConfirmed,
        'data-testid': 'confirm-high-risk',
        onChange: () => {
          highRiskConfirmed = cb.checked;
          applyBtn.disabled = !valid || !preview.previewId || !highRiskConfirmed;
        },
      });
      bodyHost.appendChild(
        el('label', { className: 'checkbox-row high-risk-confirm-box' }, [
          cb,
          t('ui.designer.review.highRiskCheck'),
        ]),
      );
    }

    footerHost.appendChild(
      el('button', {
        type: 'button',
        className: 'btn',
        text: t('ui.designer.review.keepEditing'),
        onClick: () => closeModal('cancel'),
      }),
    );
    footerHost.appendChild(applyBtn);
  }

  closeModal = openModal({
    title: t('ui.designer.review.title'),
    closeLabel: t('ui.common.close'),
    body: bodyHost,
    footer: [footerHost],
    canClose: () => !saving,
    onClose: () => {
      if (onClosed) onClosed();
    },
  });

  await runValidate();
}

/**
 * Renders a pre-validated package preview (from /api/designer/packages/import/preview)
 * in the exact same Confirm & Apply modal flow, including expiry & stale-revision handling (P12 #14).
 */
export function openPackagePreviewModal({ store, preview, onApplied, onRevalidate = null }) {
  let currentPreview = preview;
  let highRiskConfirmed = false;
  let olderConfirmed = false;
  let busy = false;
  let expiredOrStale = null; // 'expired' | 'stale' | null
  let errorText = '';
  let closeModal = () => {};

  const bodyHost = el('div', { className: 'form-stack', 'data-testid': 'pkg-review-modal' });
  const footerHost = el('div', { className: 'modal-footer-inline' });

  function render() {
    clearNode(bodyHost);
    clearNode(footerHost);

    const diff = Array.isArray(currentPreview?.diff) ? currentPreview.diff : [];
    const effects = Array.isArray(currentPreview?.schemaEffects) ? currentPreview.schemaEffects : [];
    const valid = currentPreview?.valid !== false;
    const hasExec = diff.some((d) => isExecutableKind(d.kind));
    const hasDestructive = Boolean(currentPreview?.destructive || diff.some((d) => d.op === 'delete' && d.highRisk));
    const needsHighRisk = Boolean(hasDestructive || hasExec || diff.some((d) => d.highRisk === true));
    const older = goesBackToOlderVersion(currentPreview);
    const unconfirmed = () => (needsHighRisk && !highRiskConfirmed) || (older && !olderConfirmed);

    if (expiredOrStale) {
      bodyHost.appendChild(
        renderBanner({
          type: 'warning',
          text: expiredOrStale === 'expired'
            ? t('ui.designer.review.expiredBanner')
            : `${t('ui.designer.review.staleTitle')}: ${t('ui.designer.review.staleDesc')}`,
        }),
      );
      if (errorText) {
        bodyHost.appendChild(renderBanner({ type: 'error', text: errorText }));
      }
      footerHost.appendChild(
        el('button', { type: 'button', className: 'btn', text: t('ui.common.cancel'), onClick: () => closeModal('cancel') }),
      );
      if (onRevalidate) {
        footerHost.appendChild(
          el('button', {
            type: 'button',
            className: 'btn btn-primary',
            'data-testid': 'pkg-revalidate-btn',
            disabled: busy,
            text: t(busy ? 'ui.common.loading' : 'ui.designer.review.revalidateBtn'),
            onClick: async () => {
              if (busy) return;
              busy = true;
              render();
              try {
                currentPreview = await onRevalidate();
                expiredOrStale = null;
                errorText = '';
                highRiskConfirmed = false;
                olderConfirmed = false;
              } catch (err) {
                errorText = err instanceof ApiError ? err.message : String(err);
              } finally {
                busy = false;
                render();
              }
            },
          }),
        );
      }
      return;
    }

    if (!valid || !errorText) {
      bodyHost.appendChild(
        renderBanner({
          type: valid ? 'success' : 'error',
          text: valid ? t('ui.designer.review.validBanner') : t('ui.designer.review.invalidBanner'),
        }),
      );
    }
    if (errorText) bodyHost.appendChild(renderBanner({ type: 'error', text: errorText }));

    const errs = renderErrorsList(currentPreview?.diagnostics || [], currentPreview?.registryErrors || []);
    if (errs) bodyHost.appendChild(errs);
    if (hasDestructive) bodyHost.appendChild(renderBanner({ type: 'warning', text: t('ui.designer.review.destructiveBanner') }));
    if (hasExec) bodyHost.appendChild(renderBanner({ type: 'warning', text: t('ui.designer.review.execBanner') }));
    const versions = renderPackageVersions(currentPreview);
    if (versions) bodyHost.appendChild(versions);
    bodyHost.appendChild(renderDiffTable(diff));
    const eff = renderEffects(effects);
    if (eff) bodyHost.appendChild(eff);

    if (valid && currentPreview?.expiresAt) {
      bodyHost.appendChild(
        el('p', {
          className: 'field-hint',
          text: t('ui.designer.review.expiryNotice', { time: formatExpiry(currentPreview.expiresAt) }),
        }),
      );
    }

    const applyBtn = el('button', {
      type: 'button',
      className: hasDestructive ? 'btn btn-danger' : 'btn btn-primary',
      'data-testid': 'pkg-confirm-apply',
      disabled: busy || !valid || !currentPreview?.previewId || unconfirmed(),
      text: t('ui.designer.review.applyBtn'),
      onClick: async () => {
        if (busy) return;
        busy = true;
        errorText = '';
        render();
        try {
          const res = await store.applyChangeSet(currentPreview.previewId, {
            confirmHighRisk: needsHighRisk && highRiskConfirmed,
            ...(older ? { confirmOlderVersion: olderConfirmed } : {}),
          });
          store.rememberOrphansFromEffects(effects);
          closeModal('applied');
          if (onApplied) await onApplied(res);
        } catch (err) {
          if (isExpiredPreviewError(err)) {
            expiredOrStale = 'expired';
          } else if (isStaleRevisionError(err)) {
            expiredOrStale = 'stale';
          } else {
            errorText = err instanceof ApiError ? err.message : String(err);
          }
          busy = false;
          render();
        }
      },
    });

    if (valid && needsHighRisk) {
      const cb = el('input', {
        type: 'checkbox',
        checked: highRiskConfirmed,
        'data-testid': 'pkg-confirm-high-risk',
        onChange: () => {
          highRiskConfirmed = cb.checked;
          applyBtn.disabled = busy || !valid || !currentPreview?.previewId || unconfirmed();
        },
      });
      bodyHost.appendChild(
        el('label', { className: 'checkbox-row high-risk-confirm-box' }, [
          cb,
          t('ui.designer.review.highRiskCheck'),
        ]),
      );
    }

    if (valid && older) {
      bodyHost.appendChild(renderOlderVersionCheck(olderConfirmed, (checked) => {
        olderConfirmed = checked;
        applyBtn.disabled = busy || !valid || !currentPreview?.previewId || unconfirmed();
      }));
    }

    footerHost.appendChild(
      el('button', { type: 'button', className: 'btn', text: t('ui.common.cancel'), onClick: () => closeModal('cancel') }),
    );
    footerHost.appendChild(applyBtn);
  }

  closeModal = openModal({
    title: t('ui.designer.packages.importTitle'),
    closeLabel: t('ui.common.close'),
    body: bodyHost,
    footer: [footerHost],
  });

  render();
}
