/**
 * System Settings -> Users.
 * Calls /api/system/security/users and /api/system/security/catalog.
 * Surfaces real server errors when a route is missing or denies access.
 */

import { el, clearNode, renderBanner, openModal, confirmDialog } from '../core/dom.js';
import { t } from '../core/i18n.js';
import { api, ApiError } from '../core/api.js';
import { resolveRoleDisplay } from '../core/nav.js';

function accountLabel(u) {
  return u.email || u.username || String(u.id);
}

function isProtectedOwner(u) {
  return Boolean(u.isMasterAdmin || u.isOwner);
}

export function mountUsersSection(container, { state, notify }) {
  let cancelled = false;
  let users = [];
  let catalog = { roles: [], apps: [] };
  const isLocal = (state.setup?.mode || 'local') === 'local';

  const statusHost = el('div');
  const tableHost = el('div');

  const setError = (err) => {
    clearNode(statusHost);
    if (!err) return;
    const msg = err instanceof ApiError ? err.message : String(err);
    statusHost.appendChild(renderBanner({ type: 'error', text: msg }));
  };

  function openUserEditor(existing = null) {
    const errBox = el('div');
    const setErr = (msg) => {
      clearNode(errBox);
      if (msg) errBox.appendChild(renderBanner({ type: 'error', text: msg }));
    };

    const emailInput = el('input', {
      id: 'user-email',
      type: 'email',
      className: 'input',
      required: true,
      disabled: Boolean(existing),
      value: existing ? accountLabel(existing) : '',
      'data-testid': 'user-form-email',
    });
    const displayNameInput = el('input', {
      id: 'user-display-name',
      type: 'text',
      className: 'input',
      value: existing?.displayName || '',
      'data-testid': 'user-form-display-name',
    });
    const passwordInput = el('input', {
      id: 'user-password',
      type: 'password',
      className: 'input',
      minlength: '12',
      autocomplete: 'new-password',
      'data-testid': 'user-form-password',
    });
    const enabledCheck = el('input', {
      id: 'user-enabled',
      type: 'checkbox',
      checked: existing ? Boolean(existing.enabled) : true,
    });

    const selectedRoles = new Set(existing?.roles || []);
    const grants = catalog.apps.map((app) => {
      const found = (existing?.appAccess || []).find((g) => g.appName === app.name);
      return {
        appName: app.name,
        label: app.label || app.name,
        canOpen: Boolean(found?.canOpen),
        canCustomize: Boolean(found?.canCustomize),
      };
    });

    let closeModal = () => {};
    const saveBtn = el('button', {
      type: 'button',
      className: 'btn btn-primary',
      'data-testid': 'user-form-save',
      text: t('ui.common.save'),
      onClick: async () => {
        setErr('');
        saveBtn.disabled = true;
        try {
          const payload = {
            email: emailInput.value.trim(),
            username: emailInput.value.trim(),
            displayName: displayNameInput.value.trim(),
            enabled: enabledCheck.checked,
            roles: [...selectedRoles],
            appAccess: grants
              .filter((g) => g.canOpen || g.canCustomize)
              .map(({ appName, canOpen, canCustomize }) => ({ appName, canOpen, canCustomize })),
          };
          if (!existing && isLocal) {
            payload.password = passwordInput.value;
          }
          if (existing) {
            await api.patch(`/api/system/security/users/${encodeURIComponent(existing.id)}`, payload);
          } else {
            await api.post('/api/system/security/users', payload);
          }
          closeModal('saved');
          notify('success', t('ui.settings.users.saved'));
          await load();
        } catch (err) {
          setErr(err instanceof ApiError ? err.message : String(err));
        } finally {
          saveBtn.disabled = false;
        }
      },
    });

    const rolesBlock = el('div', { className: 'field' }, [
      el('label', { text: t('ui.settings.users.colRoles') }),
      catalog.roles.length
        ? el('div', { className: 'tag-list' }, catalog.roles.map((role) => {
            const cb = el('input', {
              type: 'checkbox',
              checked: selectedRoles.has(role.name),
              onChange: () => {
                if (cb.checked) selectedRoles.add(role.name);
                else selectedRoles.delete(role.name);
              },
            });
            return el('label', { className: 'checkbox-row' }, [
              cb,
              el('span', { className: 'role-pill' }, [
                el('span', { className: 'role-label', text: role.label || resolveRoleDisplay(role.name, catalog.roles).label }),
                role.label && role.label !== role.name
                  ? el('span', { className: 'role-tech mono', text: role.name })
                  : null,
              ]),
            ]);
          }))
        : el('p', { className: 'field-hint', text: t('ui.settings.roles.noRoles') }),
    ]);

    const grantsBlock = grants.length
      ? el('div', { className: 'table-scroll' }, [
          el('table', { className: 'data-table' }, [
            el('thead', null, el('tr', null, [
              el('th', { text: t('ui.header.appsGroup') }),
              el('th', { text: t('ui.settings.roles.openGrant') }),
              el('th', { text: t('ui.settings.roles.customizeGrant') }),
            ])),
            el('tbody', null, grants.map((g) => {
              const openCb = el('input', {
                type: 'checkbox',
                checked: g.canOpen,
                onChange: () => { g.canOpen = openCb.checked; },
              });
              const custCb = el('input', {
                type: 'checkbox',
                checked: g.canCustomize,
                onChange: () => { g.canCustomize = custCb.checked; },
              });
              return el('tr', null, [
                el('td', null, [el('strong', { text: g.label }), ' ', el('span', { className: 'muted-text mono', text: g.appName })]),
                el('td', null, openCb),
                el('td', null, custCb),
              ]);
            })),
          ]),
        ])
      : null;

    const body = el('div', { className: 'form-stack' }, [
      errBox,
      el('div', { className: 'form-grid' }, [
        el('div', { className: 'field' }, [
          el('label', { for: 'user-email', text: t('ui.auth.email') }),
          emailInput,
        ]),
        el('div', { className: 'field' }, [
          el('label', { for: 'user-display-name', text: t('ui.auth.displayName') }),
          displayNameInput,
        ]),
      ]),
      !existing && isLocal
        ? el('div', { className: 'field' }, [
            el('label', { for: 'user-password', text: t('ui.auth.newPassword') }),
            passwordInput,
          ])
        : null,
      el('label', { className: 'checkbox-row' }, [enabledCheck, t('ui.common.enabled')]),
      rolesBlock,
      grantsBlock,
    ]);

    closeModal = openModal({
      title: existing ? t('ui.settings.users.editTitle') : t('ui.settings.users.createTitle'),
      closeLabel: t('ui.common.close'),
      body,
      footer: [
        el('button', { type: 'button', className: 'btn', text: t('ui.common.cancel'), onClick: () => closeModal('cancel') }),
        saveBtn,
      ],
    });
  }

  function openResetModal(user) {
    const errBox = el('div');
    const pwInput = el('input', {
      id: 'reset-user-pw',
      type: 'password',
      className: 'input',
      minlength: '12',
      autocomplete: 'new-password',
    });
    let closeModal = () => {};
    const confirmBtn = el('button', {
      type: 'button',
      className: 'btn btn-primary',
      text: t('ui.settings.users.resetPassword'),
      onClick: async () => {
        clearNode(errBox);
        confirmBtn.disabled = true;
        try {
          await api.post(`/api/system/security/users/${encodeURIComponent(user.id)}/reset-password`, {
            newPassword: pwInput.value,
          });
          pwInput.value = '';
          closeModal('done');
          notify('success', t('ui.settings.users.passwordReset'));
        } catch (err) {
          errBox.appendChild(renderBanner({ type: 'error', text: err instanceof ApiError ? err.message : String(err) }));
        } finally {
          confirmBtn.disabled = false;
        }
      },
    });
    closeModal = openModal({
      title: `${t('ui.settings.users.resetPassword')} — ${accountLabel(user)}`,
      closeLabel: t('ui.common.close'),
      body: el('div', { className: 'form-stack' }, [
        errBox,
        el('div', { className: 'field' }, [
          el('label', { for: 'reset-user-pw', text: t('ui.auth.newPassword') }),
          pwInput,
        ]),
      ]),
      footer: [
        el('button', { type: 'button', className: 'btn', text: t('ui.common.cancel'), onClick: () => closeModal('cancel') }),
        confirmBtn,
      ],
    });
  }

  function renderTable() {
    clearNode(tableHost);
    if (users.length === 0) {
      tableHost.appendChild(el('p', { className: 'muted-text', text: t('ui.settings.users.empty') }));
      return;
    }

    const tbody = el('tbody', null, users.map((u) => {
      const owner = isProtectedOwner(u);
      const actions = owner
        ? [el('span', { className: 'badge badge-owner', text: t('ui.settings.users.protectedOwner') })]
        : [
            el('button', {
              type: 'button',
              className: 'btn btn-sm',
              text: t('ui.common.edit'),
              onClick: () => openUserEditor(u),
            }),
            isLocal
              ? el('button', {
                  type: 'button',
                  className: 'btn btn-sm',
                  text: t('ui.settings.users.resetPassword'),
                  onClick: () => openResetModal(u),
                })
              : null,
            el('button', {
              type: 'button',
              className: 'btn btn-sm',
              text: t('ui.settings.users.unlock'),
              onClick: async () => {
                try {
                  await api.post(`/api/system/security/users/${encodeURIComponent(u.id)}/unlock`, {});
                  notify('success', t('ui.settings.users.unlocked'));
                } catch (err) {
                  setError(err);
                }
              },
            }),
            el('button', {
              type: 'button',
              className: 'btn btn-danger btn-sm',
              text: t('ui.common.delete'),
              onClick: async () => {
                const ok = await confirmDialog({
                  title: t('ui.common.delete'),
                  message: t('ui.settings.users.deleteConfirm', { account: accountLabel(u) }),
                  confirmLabel: t('ui.common.delete'),
                  cancelLabel: t('ui.common.cancel'),
                  danger: true,
                });
                if (!ok) return;
                try {
                  await api.delete(`/api/system/security/users/${encodeURIComponent(u.id)}`);
                  notify('success', t('ui.settings.users.deleted'));
                  await load();
                } catch (err) {
                  setError(err);
                }
              },
            }),
          ];

      return el('tr', null, [
        el('td', null, [
          el('div', null, [
            el('strong', { text: accountLabel(u) }),
            owner ? ' ' : null,
            owner ? el('span', { className: 'badge badge-owner', text: t('ui.header.masterAdmin') }) : null,
          ]),
          u.displayName ? el('div', { className: 'muted-text', text: u.displayName }) : null,
        ]),
        el('td', null, el('span', {
          className: u.enabled ? 'badge badge-success' : 'badge badge-neutral',
          text: u.enabled ? t('ui.common.enabled') : t('ui.common.disabled'),
        })),
        el('td', null, (u.roles && u.roles.length)
          ? el('div', { className: 'tag-list' }, u.roles.map((r) => {
              const info = resolveRoleDisplay(r, catalog.roles);
              return el('span', { className: 'role-pill', 'data-testid': `user-role-${r}` }, [
                el('span', { className: 'role-label', text: info.label }),
                info.technicalName
                  ? el('span', { className: 'role-tech mono', text: info.technicalName })
                  : null,
              ]);
            }))
          : el('span', { className: 'muted-text', text: t('ui.common.none') })),
        el('td', null, (u.appAccess && u.appAccess.length)
          ? el('div', null, u.appAccess.map((g) => {
              const parts = [];
              if (g.canOpen) parts.push(t('ui.settings.roles.openGrant'));
              if (g.canCustomize) parts.push(t('ui.settings.roles.customizeGrant'));
              return el('div', null, [el('strong', { text: g.appName }), `: ${parts.join(' + ')}`]);
            }))
          : el('span', { className: 'muted-text', text: t('ui.common.none') })),
        el('td', null, el('div', { className: 'row-actions' }, actions)),
      ]);
    }));

    tableHost.appendChild(
      el('div', { className: 'table-scroll' }, [
        el('table', { className: 'data-table', 'data-testid': 'users-table' }, [
          el('thead', null, el('tr', null, [
            el('th', { text: t('ui.settings.users.colAccount') }),
            el('th', { text: t('ui.settings.users.colStatus') }),
            el('th', { text: t('ui.settings.users.colRoles') }),
            el('th', { text: t('ui.settings.users.colApps') }),
            el('th', { text: t('ui.settings.users.colActions') }),
          ])),
          tbody,
        ]),
      ]),
    );
  }

  async function load() {
    setError(null);
    clearNode(tableHost);
    tableHost.appendChild(el('p', { className: 'muted-text', text: t('ui.common.loading') }));
    try {
      const [userRes, catRes] = await Promise.all([
        api.get('/api/system/security/users'),
        api.get('/api/system/security/catalog').catch(() => ({ roles: [], apps: [] })),
      ]);
      if (cancelled) return;
      users = Array.isArray(userRes?.data) ? userRes.data : [];
      catalog = {
        roles: Array.isArray(catRes?.roles) ? catRes.roles : [],
        apps: Array.isArray(catRes?.apps) ? catRes.apps : [],
      };
      renderTable();
    } catch (err) {
      if (cancelled) return;
      clearNode(tableHost);
      setError(err);
    }
  }

  const card = el('section', { className: 'card' }, [
    el('div', { className: 'page-header' }, [
      el('div', null, [
        el('h2', { className: 'card-title', text: t('ui.settings.users.title') }),
        el('p', { className: 'card-desc', text: t('ui.settings.users.desc') }),
      ]),
      el('div', { className: 'page-actions' }, [
        el('button', { type: 'button', className: 'btn btn-sm', text: t('ui.common.refresh'), onClick: load }),
        el('button', {
          type: 'button',
          className: 'btn btn-primary btn-sm',
          'data-testid': 'btn-new-user',
          text: t('ui.settings.users.newUser'),
          onClick: () => openUserEditor(null),
        }),
      ]),
    ]),
    statusHost,
    tableHost,
  ]);

  container.appendChild(card);
  void load();
  return () => { cancelled = true; };
}
