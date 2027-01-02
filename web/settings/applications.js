/**
 * System Settings -> Applications.
 * Calls /api/system/apps-models and ISV license endpoints (/api/system/licenses/*), and
 * removes an application after a backup (/api/system/apps/{app}, /api/system/backups).
 */

import { el, clearNode, renderBanner, openModal, announce, actionBar, sectionIntro, panel } from '../core/dom.js';
import { t } from '../core/i18n.js';
import { api, ApiError } from '../core/api.js';
import { canAccessDesigner } from '../core/nav.js';
import { accountIdentityKey } from '../core/state.js';
import { promptFreshSignIn, runWithReauth } from './reauth.js';
import { backupPhaseKey, backupErrorKey } from './backups.js';

const REMOVAL_POLL_MS = 1500;
// Answers that say the server did not do it. Anything else leaves the result open.
const REFUSED_STATUS = [400, 403, 404, 409, 422, 429];
// Unanswered status requests in a row before the backup counts as lost from sight.
const LOST_LIMIT = 5;

function errorText(err) {
  return err instanceof ApiError ? err.message : String(err);
}

/** Why the last step was refused. Nothing was removed in either of the two named cases. */
function refusalLines({ code, message }) {
  if (code === 'backup_required') return [t('ui.settings.apps.removal.backupRequired')];
  // The server joins the blockers with "; ".
  if (code === 'blocked') return [t('ui.settings.apps.removal.blocked'), ...String(message).split('; ')];
  if (code === 'stale_revision') return [t('ui.settings.apps.removal.changed')];
  return [message];
}

/**
 * Makes a backup, follows it, and only then asks for the removal with that backup's name.
 * Resolves to how it ended: `backupFailed` and `refused` removed nothing, `removed` is the
 * server's own word, and `unknown` is everything that leaves it open.
 */
export async function runAppRemoval({
  app,
  confirmation,
  revision,
  email,
  onBackup = () => {},
  onRemoving = () => {},
  isStopped = () => false,
  wait = (ms) => new Promise((resolve) => setTimeout(resolve, ms)),
}) {
  const quiet = { notifyUnauthorized: false };
  const failed = (message) => ({ kind: 'backupFailed', message });
  const url = `/api/system/apps/${encodeURIComponent(app)}`;
  const seen = revision === undefined ? {} : { revision };
  if (revision !== undefined) {
    // A change made since the dialog was opened is told before a backup is made.
    // Without an answer the server decides at the removal.
    const now = await api.get(`${url}/removal`, quiet).catch(() => null);
    if (now?.revision !== undefined && now.revision !== revision) {
      return { kind: 'refused', code: 'stale_revision', message: '', backup: '' };
    }
  }
  let job;
  try {
    const res = await runWithReauth(email, () => api.post('/api/system/backups', {}, quiet));
    job = res?.job;
  } catch (err) {
    return failed(errorText(err));
  }
  if (!job?.id || !job.name) return failed('');
  const { id, name } = job;
  let lost = 0;
  while (job.state !== 'succeeded') {
    if (job.state === 'failed') return failed(job.error ? t(backupErrorKey(job.error)) : '');
    onBackup(job);
    await wait(REMOVAL_POLL_MS);
    if (isStopped()) return failed('');
    try {
      const data = await api.get('/api/system/backups', quiet);
      lost = 0;
      // Another job in its place: how ours ended cannot be told.
      if (data?.job?.id !== id) return failed('');
      job = data.job;
    } catch (err) {
      lost += 1;
      if (err?.status === 401 || err?.status === 403 || lost >= LOST_LIMIT) return failed(errorText(err));
    }
  }
  if (isStopped()) return failed('');
  onRemoving(name);
  try {
    const res = await runWithReauth(email, () => api.delete(
      url,
      { confirmation, backup: name, ...seen },
      quiet,
    ));
    if (res?.ok !== true) return { kind: 'unknown', backup: name };
    return { kind: 'removed', backup: name, tables: res.tables || [] };
  } catch (err) {
    if (err instanceof ApiError && REFUSED_STATUS.includes(err.status)) {
      return { kind: 'refused', code: err.code, message: err.message, backup: name };
    }
    return { kind: 'unknown', backup: name };
  }
}

// The removal in hand, kept here so that a redraw of the page does not lose how it ended.
let removal = null;
let removalView = null;

export function mountApplicationsSection(container, {
  state, reloadMetadata, onSignedOut, endingSession = (work) => work(),
}) {
  let cancelled = false;
  const host = el('div');
  const removalHost = el('div', { 'data-testid': 'app-removal-status' });
  const email = state.user?.email || '';
  const isMasterAdmin = Boolean(state.user?.isMasterAdmin);
  const account = accountIdentityKey(state.user);

  const removeButtons = [];
  const barHost = el('div', { className: 'action-bar-primary' });
  let shownStage = null;
  const mine = () => (removal && removal.account === account ? removal : null);
  const running = () => Boolean(removal && !removal.outcome);

  function renderRemoval() {
    clearNode(removalHost);
    for (const button of removeButtons) button.disabled = running();
    const run = mine();
    if (!run) return;
    const { outcome } = run;
    const label = run.label;
    let type = 'info';
    let lines;
    const actions = [];
    if (!outcome) {
      lines = run.removing
        ? [t('ui.settings.apps.removal.removing', { app: label })]
        : [t('ui.settings.apps.removal.backingUp'), t(backupPhaseKey(run.job))];
    } else if (outcome.kind === 'removed') {
      type = 'success';
      lines = [
        t('ui.settings.apps.removal.removed', { app: label }),
        t('ui.settings.apps.removal.backupName', { name: outcome.backup }),
      ];
    } else if (outcome.kind === 'unknown') {
      type = 'warning';
      lines = [
        t('ui.settings.apps.removal.unknown', { app: label }),
        t('ui.settings.apps.removal.backupName', { name: outcome.backup }),
      ];
      actions.push(el('button', {
        type: 'button',
        className: 'btn btn-primary btn-sm',
        'data-testid': 'btn-app-removal-signin',
        text: t('ui.settings.backups.goToSignIn'),
        onClick: () => {
          removal = null;
          void endingSession(() => onSignedOut());
        },
      }));
    } else {
      type = 'error';
      lines = [
        t(`ui.settings.apps.removal.${outcome.kind}`, { app: label }),
        ...refusalLines(outcome),
        outcome.backup ? t('ui.settings.apps.removal.backupName', { name: outcome.backup }) : '',
      ];
    }
    if (outcome) {
      actions.push(el('button', {
        type: 'button',
        className: 'btn btn-quiet btn-sm',
        'aria-label': t('ui.common.close'),
        text: '×',
        onClick: () => {
          removal = null;
          renderRemoval();
        },
      }));
    }
    removalHost.appendChild(el('section', { className: 'card' }, el('div', {
      className: `banner banner-${type}`,
      role: type === 'error' ? 'alert' : 'status',
      'data-testid': `app-removal-${outcome ? outcome.kind : 'running'}`,
    }, [
      el('div', { className: 'banner-body' }, lines.filter(Boolean).map((text) => el('div', { text }))),
      actions.length ? el('div', { className: 'banner-actions' }, actions) : null,
    ])));
    // The button that started it can be far down the page. Scroll to each new stage only once.
    if (shownStage !== (outcome?.kind ?? 'running')) {
      shownStage = outcome?.kind ?? 'running';
      removalHost.scrollIntoView?.({ block: 'center' });
    }
    announce(lines.filter(Boolean).join(' '));
  }

  async function startRemoval(app, confirmation, revision) {
    const run = {
      account, app: app.name, label: app.label || app.name, job: null, removing: false, outcome: null,
    };
    removal = run;
    const redraw = () => removalView?.();
    redraw();
    run.outcome = await runAppRemoval({
      app: app.name,
      confirmation,
      revision,
      email,
      isStopped: () => accountIdentityKey(state.user) !== account,
      onBackup: (job) => { run.job = job; redraw(); },
      onRemoving: () => { run.removing = true; redraw(); },
    });
    redraw();
    // The app list and the menu come from the metadata. A page left meanwhile is not redrawn.
    if (run.outcome.kind === 'removed' && accountIdentityKey(state.user) === account) {
      await reloadMetadata?.({ render: removalView !== null });
    }
    // The app changed since it was looked at: show what it holds now and ask again.
    if (run.outcome.code === 'stale_revision' && !cancelled && mine() === run) {
      openRemoveDialog(app, { changed: true });
    }
  }

  function openRemoveDialog(app, { changed = false } = {}) {
    const label = app.label || app.name;
    const bodyHost = el('div', { className: 'form-stack', 'data-testid': 'app-removal-dialog' }, [
      el('p', { className: 'muted-text', text: t('ui.common.loading') }),
    ]);
    const nameInput = el('input', {
      id: 'app-removal-name',
      type: 'text',
      className: 'input mono',
      autocomplete: 'off',
      'data-testid': 'app-removal-name',
    });
    const confirmBtn = el('button', {
      type: 'submit',
      className: 'btn btn-danger',
      form: 'app-removal-form',
      disabled: true,
      hidden: true,
      'data-testid': 'app-removal-confirm',
      text: t('ui.settings.apps.removal.confirmBtn'),
    });
    let closeModal = () => {};
    let closed = false;
    let sending = false;
    let revision;
    const matches = () => nameInput.value.trim() === app.name;
    nameInput.addEventListener('input', () => { confirmBtn.disabled = !matches(); });
    const form = el('form', {
      id: 'app-removal-form',
      novalidate: true,
      onSubmit: async (event) => {
        event.preventDefault();
        if (sending || !matches() || running()) return;
        sending = true;
        const confirmation = nameInput.value.trim();
        closeModal('confirm');
        if (await promptFreshSignIn(email)) await startRemoval(app, confirmation, revision);
      },
    }, [bodyHost]);

    closeModal = openModal({
      title: t('ui.settings.apps.removal.title', { app: label }),
      closeLabel: t('ui.common.close'),
      body: form,
      onClose: () => { closed = true; },
      footer: [
        el('button', { type: 'button', className: 'btn', text: t('ui.common.cancel'), onClick: () => closeModal('cancel') }),
        confirmBtn,
      ],
    });

    api.get(`/api/system/apps/${encodeURIComponent(app.name)}/removal`).then((info) => {
      if (closed) return;
      clearNode(bodyHost);
      revision = info?.revision;
      if (changed) {
        bodyHost.appendChild(el('div', {
          className: 'banner banner-warning', role: 'alert', 'data-testid': 'app-removal-changed',
        }, el('div', { className: 'banner-body', text: t('ui.settings.apps.removal.changed') })));
      }
      const tables = Array.isArray(info?.tables) ? info.tables : [];
      const blockers = Array.isArray(info?.blockers) ? info.blockers : [];
      bodyHost.appendChild(el('p', { className: 'card-desc', text: t('ui.settings.apps.removal.intro', { app: label }) }));
      bodyHost.appendChild(el('dl', { className: 'kv-list' }, [
        el('dt', { text: t('ui.settings.apps.removal.attachments') }),
        el('dd', { 'data-testid': 'app-removal-attachments', text: String(info?.attachments ?? 0) }),
        el('dt', { text: t('ui.settings.apps.removal.accounts') }),
        el('dd', { 'data-testid': 'app-removal-accounts', text: String(info?.accounts ?? 0) }),
      ]));
      bodyHost.appendChild(tables.length
        ? el('div', { className: 'table-scroll' }, [
            el('table', { className: 'data-table responsive-table', 'data-testid': 'app-removal-tables' }, [
              el('thead', null, el('tr', null, [
                el('th', { text: t('ui.settings.instance.tableName') }),
                el('th', { text: t('ui.settings.instance.tableRows') }),
              ])),
              el('tbody', null, tables.map((row) => el('tr', null, [
                el('td', { 'data-label': t('ui.settings.instance.tableName'), className: 'mono', text: row.name }),
                el('td', { 'data-label': t('ui.settings.instance.tableRows'), className: 'mono', text: String(row.records ?? 0) }),
              ]))),
            ]),
          ])
        : el('p', { className: 'muted-text', text: t('ui.settings.apps.removal.noTables') }));
      const fields = Array.isArray(info?.fields) ? info.fields : [];
      if (fields.length) {
        bodyHost.appendChild(el('div', { 'data-testid': 'app-removal-fields' }, [
          el('p', { className: 'card-desc', text: t('ui.settings.apps.removal.fields') }),
          el('ul', null, fields.map((f) => el('li', null, [
            el('span', { className: 'mono', text: `${f.table}.${f.field}` }),
            ` · ${t('ui.settings.apps.removal.fieldRecords', { n: f.records ?? 0 })}`,
          ]))),
        ]));
      }
      const list = (value) => (Array.isArray(value) ? value : []);
      const counted = (testId, lead, items) => el('div', { 'data-testid': testId }, [
        el('p', { className: 'card-desc', text: lead }),
        el('ul', null, items.map(([name, count]) => el('li', null, [
          el('span', { className: 'mono', text: name }),
          ` · ${count}`,
        ]))),
      ]);
      const deleted = list(info?.deletedEntities);
      if (deleted.length) {
        bodyHost.appendChild(counted(
          'app-removal-deleted',
          t('ui.settings.apps.removal.deletedEntities'),
          deleted.map((d) => [d.entity, t('ui.settings.apps.removal.entityDocuments', { n: d.documents ?? 0 })]),
        ));
      }
      const staying = [
        ...list(info?.staying?.fields).map((f) => [
          `${f.table}.${f.field}`, t('ui.settings.apps.removal.fieldRecords', { n: f.records ?? 0 }),
        ]),
        ...list(info?.staying?.documents).map((d) => [
          d.entity, t('ui.settings.apps.removal.entityDocuments', { n: d.records ?? 0 }),
        ]),
      ];
      if (staying.length) {
        bodyHost.appendChild(counted('app-removal-staying', t('ui.settings.apps.removal.staying'), staying));
      }
      const code = Array.isArray(info?.code) ? info.code : [];
      if (code.length) {
        bodyHost.appendChild(el('div', {
          className: 'banner banner-warning', 'data-testid': 'app-removal-code',
        }, el('div', { className: 'banner-body' }, [
          el('strong', { text: t('ui.settings.apps.removal.code') }),
          el('ul', null, code.map((c) => el('li', { className: 'mono', text: `${c.app}: ${c.kind} ${c.name}` }))),
        ])));
      }
      if (blockers.length) {
        bodyHost.appendChild(el('div', {
          className: 'banner banner-error', role: 'alert', 'data-testid': 'app-removal-blockers',
        }, el('div', { className: 'banner-body' }, [
          el('strong', { text: t('ui.settings.apps.removal.blocked') }),
          el('ul', null, blockers.map((text) => el('li', { text: String(text) }))),
        ])));
        return;
      }
      bodyHost.appendChild(renderBanner({ type: 'warning', text: t('ui.settings.apps.removal.backupFirst') }));
      bodyHost.appendChild(el('div', { className: 'field' }, [
        el('label', { for: 'app-removal-name', text: t('ui.settings.apps.removal.typeName', { name: app.name }) }),
        nameInput,
      ]));
      confirmBtn.hidden = false;
      nameInput.focus();
    }).catch((err) => {
      if (closed) return;
      clearNode(bodyHost);
      bodyHost.appendChild(renderBanner({ type: 'error', text: errorText(err) }));
    });
  }

  let loads = 0;

  async function load() {
    loads += 1;
    const own = loads;
    removeButtons.length = 0;
    clearNode(host);
    clearNode(barHost);
    host.appendChild(el('p', { className: 'muted-text', text: t('ui.common.loading') }));
    try {
      const data = await api.get('/api/system/apps-models');
      // A later refresh draws the page.
      if (cancelled || own !== loads) return;
      clearNode(host);
      renderOverview(data);
    } catch (err) {
      if (cancelled || own !== loads) return;
      clearNode(host);
      host.appendChild(
        renderBanner({ type: 'error', text: err instanceof ApiError ? err.message : String(err) }),
      );
    }
  }

  function renderOverview(data) {
    const errHost = el('div');
    const setErr = (err) => {
      clearNode(errHost);
      if (err) errHost.appendChild(renderBanner({ type: 'error', text: err instanceof ApiError ? err.message : String(err) }));
    };

    const identity = data?.identity ?? { installationId: '—', customer: '' };
    const vendors = Array.isArray(data?.vendors) ? data.vendors : [];
    const apps = Array.isArray(data?.apps) ? data.apps : [];
    const allowDesigner = canAccessDesigner(state.user, state.meta, state.context?.env);

    // Licensing card
    const customerInput = el('input', {
      id: 'lic-customer',
      type: 'text',
      className: 'input',
      value: identity.customer || '',
      disabled: Boolean(identity.customer),
    });
    const vendorInput = el('input', {
      id: 'lic-vendor',
      type: 'text',
      className: 'input',
      placeholder: t('ui.settings.apps.vendorPlaceholder'),
    });
    const pubKeyInput = el('textarea', {
      id: 'lic-pubkey',
      className: 'textarea mono',
      placeholder: t('ui.settings.apps.pubKeyPlaceholder'),
    });

    const licFileInput = el('input', {
      type: 'file',
      accept: '.json,application/json',
      hidden: true,
      onChange: async () => {
        const file = licFileInput.files?.[0];
        if (!file) return;
        setErr(null);
        try {
          const parsed = JSON.parse(await file.text());
          await api.post('/api/system/licenses/import', parsed);
          notify('success', t('ui.common.save'));
          await load();
        } catch (err) {
          setErr(err);
        } finally {
          licFileInput.value = '';
        }
      },
    });

    barHost.appendChild(el('button', {
      type: 'button',
      className: 'btn btn-sm',
      text: t('ui.settings.apps.importLicense'),
      onClick: () => licFileInput.click(),
    }));
    barHost.appendChild(licFileInput);

    host.appendChild(errHost);
    host.appendChild(
      el('details', { className: 'card panel panel-details' }, [
        el('summary', { className: 'card-title', text: t('ui.settings.apps.licensingTitle') }),
        el('dl', { className: 'kv-list' }, [
          el('dt', { text: t('ui.settings.apps.installId') }),
          el('dd', { className: 'mono', text: identity.installationId || '—' }),
          el('dt', { text: t('ui.settings.apps.trustedVendors') }),
          el('dd', { text: vendors.map((v) => v.vendor).join(', ') || t('ui.common.none') }),
        ]),
        el('div', { className: 'form-stack panel-form' }, [
          el('div', { className: 'field' }, [
            el('label', { for: 'lic-customer', text: t('ui.settings.apps.customerId') }),
            el('div', { className: 'inline-form' }, [
              customerInput,
              !identity.customer
                ? el('button', {
                  type: 'button',
                  className: 'btn btn-sm',
                  text: t('ui.settings.apps.registerCustomer'),
                  onClick: async () => {
                    setErr(null);
                    try {
                      await api.put('/api/system/licenses/customer', { customer: customerInput.value.trim() });
                      notify('success', t('ui.common.save'));
                      await load();
                    } catch (err) {
                      setErr(err);
                    }
                  },
                })
                : null,
            ]),
          ]),
          el('div', { className: 'field' }, [
            el('label', { for: 'lic-vendor', text: t('ui.settings.apps.vendorId') }),
            vendorInput,
          ]),
          el('div', { className: 'field' }, [
            el('label', { for: 'lic-pubkey', text: t('ui.settings.apps.vendorKey') }),
            pubKeyInput,
          ]),
          el('div', { className: 'row-actions' }, [
            el('button', {
              type: 'button',
              className: 'btn btn-sm',
              text: t('ui.settings.apps.trustVendor'),
              onClick: async () => {
                setErr(null);
                try {
                  await api.post('/api/system/licenses/vendors', {
                    vendor: vendorInput.value.trim(),
                    publicKey: pubKeyInput.value.trim(),
                  });
                  notify('success', t('ui.common.save'));
                  await load();
                } catch (err) {
                  setErr(err);
                }
              },
            }),
          ]),
        ]),
      ]),
    );

    if (apps.length === 0) {
      host.appendChild(
        el('section', { className: 'card' }, [
          el('p', { className: 'muted-text', text: t('ui.settings.apps.empty') }),
        ]),
      );
      return;
    }

    for (const app of apps) {
      const models = Array.isArray(app.models) ? app.models : [];
      const links = [
        el('a', {
          href: `/app/${encodeURIComponent(app.name)}`,
          className: 'btn btn-quiet btn-sm btn-xs',
          'data-nav': 'true',
          text: t('ui.home.openWorkspace'),
        }),
      ];
      if (allowDesigner) {
        links.push(
          el('a', {
            href: `/designer/app/${encodeURIComponent(app.name)}`,
            className: 'btn btn-quiet btn-sm btn-xs',
            'data-nav': 'true',
            text: t('ui.home.openDesigner'),
          }),
        );
      }

      if (isMasterAdmin && app.name !== 'system') {
        const removeBtn = el('button', {
          type: 'button',
          className: 'btn btn-danger btn-sm btn-xs btn-split',
          disabled: running(),
          'data-testid': `btn-remove-app-${app.name}`,
          'aria-label': `${t('ui.settings.apps.removal.action')} ${app.label || app.name}`,
          text: t('ui.settings.apps.removal.action'),
          onClick: () => openRemoveDialog(app),
        });
        removeButtons.push(removeBtn);
        links.push(removeBtn);
      }

      host.appendChild(
        el('section', { className: 'card panel', 'data-testid': `settings-app-${app.name}` }, [
          el('div', { className: 'panel-head' }, [
            el('div', null, [
              el('h3', { className: 'card-title', text: `${app.label || app.name} (${app.name})` }),
              el('p', {
                className: 'muted-text',
                'data-testid': `app-version-${app.name}`,
                text: `${t('ui.designer.version')}: ${app.version || t('ui.designer.versionNotSet')}`,
              }),
              el('p', {
                className: 'muted-text',
                text: `${t('ui.settings.apps.dependencies')}: ${(app.dependsOn || []).join(', ') || t('ui.common.none')}`,
              }),
            ]),
            el('div', { className: 'row-actions' }, links),
          ]),
          Array.isArray(app.readOnlyReasons) && app.readOnlyReasons.length > 0
            ? renderBanner({ type: 'warning', text: app.readOnlyReasons.join('; ') })
            : null,
          models.length > 0
            ? el('div', { className: 'table-scroll' }, [
                el('table', { className: 'data-table responsive-table' }, [
                  el('thead', null, el('tr', null, [
                    el('th', { text: t('ui.settings.apps.colModel') }),
                    el('th', { text: t('ui.settings.apps.colLayer') }),
                    el('th', { text: t('ui.designer.version') }),
                    el('th', { text: t('ui.settings.apps.colRevision') }),
                    el('th', { text: t('ui.settings.apps.colLicense') }),
                  ])),
                  el('tbody', null, models.map((m) => el('tr', null, [
                    el('td', { 'data-label': t('ui.settings.apps.colModel'), text: m.name }),
                    el('td', { 'data-label': t('ui.settings.apps.colLayer'), text: `${m.layer || '—'} / ${m.source || '—'}` }),
                    el('td', { 'data-label': t('ui.designer.version'), className: 'mono', text: m.version || t('ui.designer.versionNotSet') }),
                    el('td', { 'data-label': t('ui.settings.apps.colRevision'), className: 'mono', text: m.revision ? String(m.revision).slice(0, 12) : '—' }),
                    el('td', { 'data-label': t('ui.settings.apps.colLicense'), text: m.licenseStatus?.status || '—' }),
                  ]))),
                ]),
              ])
            : null,
        ]),
      );
    }
  }

  const bar = actionBar([barHost], [
    el('button', { type: 'button', className: 'btn btn-sm', text: t('ui.common.refresh'), onClick: load }),
  ]);
  container.appendChild(
    el('div', null, [bar, sectionIntro(t('ui.settings.apps.title'), t('ui.settings.apps.desc'))]),
  );
  container.appendChild(removalHost);
  container.appendChild(host);

  // A removal that ends while this page shows it also reads the list again.
  let seen = mine()?.outcome ?? null;
  removalView = () => {
    renderRemoval();
    const outcome = mine()?.outcome ?? null;
    if (outcome && outcome !== seen) void load();
    seen = outcome;
  };
  renderRemoval();

  void load();
  return () => {
    cancelled = true;
    removalView = null;
  };
}
