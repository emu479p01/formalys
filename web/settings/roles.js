/**
 * System Settings -> Roles & App Access.
 * Loads /api/system/security/catalog, /api/system/security/users,
 * /api/system/security/customize-review, and /api/system/security/access-revocations.
 */

import { el, clearNode, renderBanner } from '../core/dom.js';
import { t } from '../core/i18n.js';
import { api, ApiError } from '../core/api.js';
import { resolveRoleDisplay } from '../core/nav.js';

export function mountRolesSection(container) {
  let cancelled = false;
  const bodyHost = el('div');

  async function load() {
    clearNode(bodyHost);
    bodyHost.appendChild(el('p', { className: 'muted-text', text: t('ui.common.loading') }));

    const [catRes, usersRes, custRes, revRes] = await Promise.allSettled([
      api.get('/api/system/security/catalog'),
      api.get('/api/system/security/users'),
      api.get('/api/system/security/customize-review'),
      api.get('/api/system/security/access-revocations'),
    ]);
    if (cancelled) return;
    clearNode(bodyHost);

    // 1. Roles catalog
    const rolesCard = el('section', { className: 'card' }, [
      el('h2', { className: 'card-title', text: t('ui.settings.roles.catalogTitle') }),
    ]);
    if (catRes.status === 'rejected') {
      const err = catRes.reason;
      rolesCard.appendChild(renderBanner({ type: 'error', text: err instanceof ApiError ? err.message : String(err) }));
    } else {
      const roles = Array.isArray(catRes.value?.roles) ? catRes.value.roles : [];
      if (roles.length === 0) {
        rolesCard.appendChild(el('p', { className: 'muted-text', text: t('ui.settings.roles.noRoles') }));
      } else {
        rolesCard.appendChild(
          el('div', { className: 'tag-list' }, roles.map((r) => {
            const info = resolveRoleDisplay(r.name, roles);
            return el('span', { className: 'role-pill' }, [
              el('span', { className: 'role-label', text: r.label || info.label }),
              (r.label && r.label !== r.name) || info.technicalName
                ? el('span', { className: 'role-tech mono', text: r.name })
                : null,
            ]);
          })),
        );
      }
    }
    bodyHost.appendChild(rolesCard);

    // 2. Access matrix summary
    const matrixCard = el('section', { className: 'card' }, [
      el('h2', { className: 'card-title', text: t('ui.settings.roles.matrixTitle') }),
    ]);
    if (usersRes.status === 'rejected') {
      const err = usersRes.reason;
      matrixCard.appendChild(renderBanner({ type: 'error', text: err instanceof ApiError ? err.message : String(err) }));
    } else {
      const users = Array.isArray(usersRes.value?.data) ? usersRes.value.data : [];
      if (users.length === 0) {
        matrixCard.appendChild(el('p', { className: 'muted-text', text: t('ui.settings.users.empty') }));
      } else {
        matrixCard.appendChild(
          el('div', { className: 'table-scroll' }, [
            el('table', { className: 'data-table' }, [
              el('thead', null, el('tr', null, [
                el('th', { text: t('ui.settings.users.colAccount') }),
                el('th', { text: t('ui.settings.users.colRoles') }),
                el('th', { text: t('ui.settings.users.colApps') }),
              ])),
              el('tbody', null, users.map((u) => {
                const catalogRoles = catRes.status === 'fulfilled' && Array.isArray(catRes.value?.roles)
                  ? catRes.value.roles
                  : [];
                return el('tr', null, [
                  el('td', { text: u.email || u.username || String(u.id) }),
                  el('td', null, (u.roles && u.roles.length)
                    ? el('div', { className: 'tag-list' }, u.roles.map((r) => {
                        const info = resolveRoleDisplay(r, catalogRoles);
                        return el('span', { className: 'role-pill' }, [
                          el('span', { className: 'role-label', text: info.label }),
                          info.technicalName
                            ? el('span', { className: 'role-tech mono', text: info.technicalName })
                            : null,
                        ]);
                      }))
                    : el('span', { className: 'muted-text', text: t('ui.common.none') })),
                  el('td', {
                    text: (u.appAccess || [])
                      .map((g) => `${g.appName} (${[g.canOpen ? t('ui.settings.roles.openGrant') : '', g.canCustomize ? t('ui.settings.roles.customizeGrant') : ''].filter(Boolean).join('+')})`)
                      .join(', ') || t('ui.common.none'),
                  }),
                ]);
              })),
            ]),
          ]),
        );
      }
    }
    bodyHost.appendChild(matrixCard);

    // 3. Customize review
    const custCard = el('section', { className: 'card' }, [
      el('h2', { className: 'card-title', text: t('ui.settings.roles.customizeReviewTitle') }),
    ]);
    if (custRes.status === 'rejected') {
      const err = custRes.reason;
      custCard.appendChild(renderBanner({ type: 'error', text: err instanceof ApiError ? err.message : String(err) }));
    } else {
      const rows = Array.isArray(custRes.value?.data) ? custRes.value.data : [];
      if (rows.length === 0) {
        custCard.appendChild(el('p', { className: 'muted-text', text: t('ui.settings.roles.noCustomize') }));
      } else {
        custCard.appendChild(
          el('div', { className: 'table-scroll' }, [
            el('table', { className: 'data-table' }, [
              el('thead', null, el('tr', null, [
                el('th', { text: t('ui.settings.users.colAccount') }),
                el('th', { text: t('ui.header.appsGroup') }),
                el('th', { text: t('ui.settings.roles.colSource') }),
              ])),
              el('tbody', null, rows.map((row) => el('tr', null, [
                el('td', { text: row.email || row.username || String(row.userId) }),
                el('td', { text: row.appName }),
                el('td', { text: row.source || t('ui.settings.roles.sourceAdmin') }),
              ]))),
            ]),
          ]),
        );
      }
    }
    bodyHost.appendChild(custCard);

    // 4. Access revocations
    const revCard = el('section', { className: 'card' }, [
      el('h2', { className: 'card-title', text: t('ui.settings.roles.revocationsTitle') }),
    ]);
    if (revRes.status === 'rejected') {
      const err = revRes.reason;
      revCard.appendChild(renderBanner({ type: 'error', text: err instanceof ApiError ? err.message : String(err) }));
    } else {
      const rows = Array.isArray(revRes.value?.data) ? revRes.value.data : [];
      if (rows.length === 0) {
        revCard.appendChild(el('p', { className: 'muted-text', text: t('ui.settings.roles.noRevocations') }));
      } else {
        revCard.appendChild(
          el('div', { className: 'table-scroll' }, [
            el('table', { className: 'data-table' }, [
              el('thead', null, el('tr', null, [
                el('th', { text: t('ui.settings.users.colAccount') }),
                el('th', { text: t('ui.header.appsGroup') }),
                el('th', { text: t('ui.common.revoked') }),
              ])),
              el('tbody', null, rows.map((row) => el('tr', null, [
                el('td', { text: row.email || row.username || String(row.userId) }),
                el('td', { text: row.appName }),
                el('td', { className: 'mono', text: row.revokedAt || '—' }),
              ]))),
            ]),
          ]),
        );
      }
    }
    bodyHost.appendChild(revCard);
  }

  container.appendChild(
    el('section', { className: 'card' }, [
      el('div', { className: 'page-header' }, [
        el('div', null, [
          el('h2', { className: 'card-title', text: t('ui.settings.roles.title') }),
          el('p', { className: 'card-desc', text: t('ui.settings.roles.desc') }),
        ]),
        el('button', { type: 'button', className: 'btn btn-sm', text: t('ui.common.refresh'), onClick: load }),
      ]),
    ]),
  );
  container.appendChild(bodyHost);

  void load();
  return () => { cancelled = true; };
}
