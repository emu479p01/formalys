/**
 * System Settings -> Applications.
 * Calls /api/system/apps-models and ISV license endpoints (/api/system/licenses/*).
 */

import { el, clearNode, renderBanner } from '../core/dom.js';
import { t } from '../core/i18n.js';
import { api, ApiError } from '../core/api.js';
import { canAccessDesigner } from '../core/nav.js';

export function mountApplicationsSection(container, { state, notify }) {
  let cancelled = false;
  const host = el('div');

  async function load() {
    clearNode(host);
    host.appendChild(el('p', { className: 'muted-text', text: t('ui.common.loading') }));
    try {
      const data = await api.get('/api/system/apps-models');
      if (cancelled) return;
      clearNode(host);
      renderOverview(data);
    } catch (err) {
      if (cancelled) return;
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

    host.appendChild(
      el('section', { className: 'card' }, [
        el('h2', { className: 'card-title', text: t('ui.settings.apps.licensingTitle') }),
        errHost,
        el('dl', { className: 'kv-list' }, [
          el('dt', { text: t('ui.settings.apps.installId') }),
          el('dd', { className: 'mono', text: identity.installationId || '—' }),
          el('dt', { text: t('ui.settings.apps.trustedVendors') }),
          el('dd', { text: vendors.map((v) => v.vendor).join(', ') || t('ui.common.none') }),
        ]),
        el('div', { className: 'form-stack' }, [
          el('div', { className: 'field' }, [
            el('label', { for: 'lic-customer', text: t('ui.settings.apps.customerId') }),
            customerInput,
          ]),
          !identity.customer
            ? el('div', { className: 'row-actions' }, [
                el('button', {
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
                }),
              ])
            : null,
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
            el('button', {
              type: 'button',
              className: 'btn btn-primary btn-sm',
              text: t('ui.settings.apps.importLicense'),
              onClick: () => licFileInput.click(),
            }),
            licFileInput,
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
          className: 'btn btn-sm',
          'data-nav': 'true',
          text: t('ui.home.openWorkspace'),
        }),
      ];
      if (allowDesigner) {
        links.push(
          el('a', {
            href: `/designer/app/${encodeURIComponent(app.name)}`,
            className: 'btn btn-sm',
            'data-nav': 'true',
            text: t('ui.home.openDesigner'),
          }),
        );
      }

      host.appendChild(
        el('section', { className: 'card', 'data-testid': `settings-app-${app.name}` }, [
          el('div', { className: 'page-header' }, [
            el('div', null, [
              el('h3', { className: 'card-title', text: `${app.label || app.name} (${app.name})` }),
              el('p', {
                className: 'card-desc',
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
                el('table', { className: 'data-table' }, [
                  el('thead', null, el('tr', null, [
                    el('th', { text: t('ui.settings.apps.colModel') }),
                    el('th', { text: t('ui.settings.apps.colLayer') }),
                    el('th', { text: t('ui.settings.apps.colRevision') }),
                    el('th', { text: t('ui.settings.apps.colLicense') }),
                  ])),
                  el('tbody', null, models.map((m) => el('tr', null, [
                    el('td', { text: m.name }),
                    el('td', { text: `${m.layer || '—'} / ${m.source || '—'}` }),
                    el('td', { className: 'mono', text: m.revision ? String(m.revision).slice(0, 12) : '—' }),
                    el('td', { text: m.licenseStatus?.status || '—' }),
                  ]))),
                ]),
              ])
            : null,
        ]),
      );
    }
  }

  container.appendChild(
    el('section', { className: 'card' }, [
      el('div', { className: 'page-header' }, [
        el('div', null, [
          el('h2', { className: 'card-title', text: t('ui.settings.apps.title') }),
          el('p', { className: 'card-desc', text: t('ui.settings.apps.desc') }),
        ]),
        el('button', { type: 'button', className: 'btn btn-sm', text: t('ui.common.refresh'), onClick: load }),
      ]),
    ]),
  );
  container.appendChild(host);

  void load();
  return () => { cancelled = true; };
}
