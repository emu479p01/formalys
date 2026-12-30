/**
 * System Settings -> Users (Identity v2 + P10 #11, #12, #23).
 * - Calls /api/system/security/users and /api/system/security/catalog (never swallows catalog errors).
 * - Master Admin can allow one-time SSO linking for a person (7-day expiry) and unlink identities.
 * - Responsive table stacks cleanly into readable cards on 360px phones.
 */

import { el, clearNode, renderBanner, openModal, confirmDialog, actionBar, sectionIntro } from '../core/dom.js';
import { t } from '../core/i18n.js';
import { api, ApiError } from '../core/api.js';
import { resolveRoleDisplay } from '../core/nav.js';
import { runWithReauth } from './reauth.js';

function accountLabel(u) {
  return u.email || u.username || String(u.id);
}

/**
 * What the signed-in person may do with account `u` where Master Admin is concerned.
 * A Master Admin account takes no edit, password reset, disable or delete. Only the primary
 * owner gives the right and takes it away, never on the primary owner's own account.
 */
export function masterAccountState(u, viewer) {
  const primary = Boolean(u?.isPrimaryOwner);
  const master = primary || Boolean(u?.isMasterAdmin || u?.isOwner);
  const self = String(u?.id) === String(viewer?.id);
  const manages = Boolean(viewer?.isPrimaryOwner) && !primary && !self;
  return {
    kind: primary ? 'primary' : master ? 'master' : 'person',
    editable: !master,
    canMake: manages && !master && Boolean(u?.enabled),
    canRemove: manages && master,
    // The server leaves another Master Admin's sign-in methods and lock to the primary owner.
    signInMethods: !master || self || Boolean(viewer?.isPrimaryOwner),
    canUnlock: manages && master,
    reasonKey: primary
      ? 'ui.settings.users.primaryLocked'
      : master
        ? (viewer?.isPrimaryOwner ? 'ui.settings.users.masterLockedOwner' : 'ui.settings.users.masterLocked')
        : null,
  };
}

function formatExpiryDate(raw) {
  if (!raw) return '—';
  const ms = typeof raw === 'number' ? (raw > 1e12 ? raw : raw * 1000) : Date.parse(raw);
  if (Number.isNaN(ms)) return String(raw);
  return new Date(ms).toLocaleDateString();
}

export function isAppAdminRoleEntry(role) {
  if (!role) return false;
  if (typeof role === 'string') return /^[^:\s]+:admin$/.test(role);
  return Boolean(role.builtIn && role.app && role.name === `${role.app}:admin`);
}

export function filterGeneralRoles(catalogRoles = [], catalogApps = []) {
  const appNames = new Set((catalogApps || []).map((a) => a?.name).filter(Boolean));
  return (catalogRoles || []).filter((role) => {
    if (!role || !role.name) return false;
    if (isAppAdminRoleEntry(role) && (appNames.size === 0 || appNames.has(role.app))) {
      return false;
    }
    const m = /^([^:\s]+):admin$/.exec(role.name);
    if (m && appNames.has(m[1])) return false;
    return true;
  });
}

export function appsOpenWithoutRole(grants = [], selectedRoles = new Set(), catalogRoles = []) {
  const roleSet = selectedRoles instanceof Set ? selectedRoles : new Set(selectedRoles || []);
  const roleAppMap = new Map();
  for (const r of catalogRoles || []) {
    if (r && r.name && r.app) {
      roleAppMap.set(r.name, r.app);
    }
  }
  const missing = [];
  for (const g of grants || []) {
    if (!g || !g.canOpen) continue;
    const adminRole = `${g.appName}:admin`;
    if (roleSet.has(adminRole)) continue;
    let hasRoleInApp = false;
    for (const rName of roleSet) {
      if (roleAppMap.get(rName) === g.appName) {
        hasRoleInApp = true;
        break;
      }
      if (rName === adminRole) {
        hasRoleInApp = true;
        break;
      }
    }
    if (!hasRoleInApp) missing.push(g);
  }
  return missing;
}

export function unknownAssignedRoles(existingRoles = [], catalogRoles = [], catalogApps = []) {
  const knownRoles = new Set((catalogRoles || []).map((r) => r?.name).filter(Boolean));
  const knownApps = new Set((catalogApps || []).map((a) => a?.name).filter(Boolean));
  const unknown = [];
  for (const rName of existingRoles || []) {
    if (!rName || knownRoles.has(rName)) continue;
    const m = /^([^:\s]+):admin$/.exec(rName);
    if (m && knownApps.has(m[1])) continue;
    if (!unknown.includes(rName)) unknown.push(rName);
  }
  return unknown;
}

export function unknownAppGrants(existingAppAccess = [], catalogApps = []) {
  const knownApps = new Set((catalogApps || []).map((a) => a?.name).filter(Boolean));
  const unknown = [];
  for (const g of existingAppAccess || []) {
    if (!g || !g.appName || knownApps.has(g.appName)) continue;
    unknown.push({
      appName: g.appName,
      label: g.appName,
      canOpen: Boolean(g.canOpen),
      canCustomize: Boolean(g.canCustomize),
      unknownApp: true,
    });
  }
  return unknown;
}

/** From this many applications the table of rights has a search field. */
const APP_SEARCH_FROM = 8;

/**
 * The roles of a person: a chip for each chosen one and a searchable list to choose from.
 * `roles` are those that can be chosen, `stale` the assigned ones that no longer exist. Only
 * `selected` is changed, and only for the role that is picked or removed.
 */
function buildRolePicker({ roles, stale, selected, onChange }) {
  const listId = 'user-role-listbox';
  let open = false;
  let active = -1;
  let shown = [];

  const chips = el('ul', { className: 'role-chips', 'aria-label': t('ui.settings.users.selectedRoles') });
  const input = el('input', {
    id: 'user-role-search',
    type: 'text',
    className: 'input',
    role: 'combobox',
    'aria-autocomplete': 'list',
    'aria-expanded': 'false',
    'aria-controls': listId,
    autocomplete: 'off',
    placeholder: t('ui.settings.users.searchRoles'),
    'data-testid': 'user-role-search',
  });
  const list = el('ul', {
    id: listId,
    className: 'role-options',
    role: 'listbox',
    'aria-multiselectable': 'true',
    'aria-label': t('ui.settings.users.colRoles'),
    'data-testid': 'user-role-listbox',
    hidden: true,
    // The field keeps the focus while the list is used with the pointer.
    onMouseDown: (event) => event.preventDefault(),
  });
  const empty = el('p', { className: 'field-hint', role: 'status', hidden: true });

  const roleText = (role) => [
    el('span', { className: role.stale ? 'role-label mono' : 'role-label', text: role.label }),
    !role.stale && role.label !== role.name ? el('span', { className: 'role-tech mono', text: role.name }) : null,
  ];

  const drawChips = () => {
    clearNode(chips);
    const chosen = [...roles, ...stale].filter((role) => selected.has(role.name));
    chosen.forEach((role, index) => {
      chips.appendChild(el('li', {
        className: 'role-chip',
        'data-testid': role.stale ? `user-stale-role-row-${role.name}` : `user-role-chip-${role.name}`,
      }, [
        el('span', { className: 'role-pill' }, [
          ...roleText(role),
          role.stale
            ? el('span', { className: 'badge badge-warning', text: t('ui.settings.users.roleNoLongerExists') })
            : null,
        ]),
        el('button', {
          type: 'button',
          className: 'role-chip-remove',
          'aria-label': t('ui.settings.users.removeRole', { role: role.label === role.name ? role.name : `${role.label} (${role.name})` }),
          'data-testid': `user-role-remove-${role.name}`,
          text: '×',
          onClick: () => {
            selected.delete(role.name);
            drawChips();
            drawList();
            onChange();
            // The keyboard stays among the chips, or goes to the field after the last one.
            const rest = chips.querySelectorAll('button[type]');
            (rest[Math.min(index, rest.length - 1)] || input).focus();
          },
        }),
      ]));
    });
    if (chosen.length === 0) {
      chips.appendChild(el('li', { className: 'field-hint', text: t('ui.settings.users.noRolesSelected') }));
    }
  };

  const mark = () => {
    shown.forEach(({ node }, i) => { node.className = i === active ? 'role-option is-active' : 'role-option'; });
    const current = open ? shown[active] : null;
    if (current) {
      input.setAttribute('aria-activedescendant', current.node.id);
      current.node.scrollIntoView?.({ block: 'nearest' });
    } else {
      input.removeAttribute('aria-activedescendant');
    }
  };

  const toggle = (name) => {
    if (selected.has(name)) selected.delete(name);
    else selected.add(name);
    for (const option of shown) option.node.setAttribute('aria-selected', String(selected.has(option.name)));
    drawChips();
    onChange();
  };

  function drawList() {
    clearNode(list);
    const query = input.value.trim().toLowerCase();
    shown = (open ? roles : [])
      .filter((role) => !query || role.label.toLowerCase().includes(query) || role.name.toLowerCase().includes(query))
      .map((role, i) => ({
        name: role.name,
        node: el('li', {
          id: `user-role-option-${i}`,
          className: 'role-option',
          role: 'option',
          'aria-selected': String(selected.has(role.name)),
          'data-testid': `user-role-option-${role.name}`,
          onClick: () => toggle(role.name),
        }, [el('span', { className: 'role-check', 'aria-hidden': 'true' }), el('span', { className: 'role-pill' }, roleText(role))]),
      }));
    for (const { node } of shown) list.appendChild(node);
    list.hidden = shown.length === 0;
    empty.textContent = open && shown.length === 0 ? t('ui.settings.users.noMatchingRoles') : '';
    empty.hidden = !empty.textContent;
    input.setAttribute('aria-expanded', String(shown.length > 0));
    active = Math.min(active, shown.length - 1);
    mark();
  }

  // The list closes after a click elsewhere has landed. Closing when the field loses the
  // focus would move what is under the pointer before the click arrives.
  const outside = (event) => {
    if (!picker.contains(event.target)) show(false);
  };

  const show = (next, start = -1) => {
    if (next !== open) document[next ? 'addEventListener' : 'removeEventListener']('click', outside, true);
    open = next;
    active = start;
    drawList();
  };

  input.addEventListener('click', () => { if (!open) show(true); });
  input.addEventListener('input', () => show(true, 0));
  input.addEventListener('keydown', (event) => {
    if (event.key === 'ArrowDown' || event.key === 'ArrowUp') {
      event.preventDefault();
      const down = event.key === 'ArrowDown';
      if (!open) show(true, down ? 0 : roles.length - 1);
      else if (shown.length) {
        active = active < 0 && !down ? shown.length - 1 : (active + (down ? 1 : shown.length - 1)) % shown.length;
        mark();
      }
    } else if (event.key === 'Tab') {
      show(false);
    } else if (event.key === 'Enter') {
      event.preventDefault();
      if (open && shown[active]) toggle(shown[active].name);
    } else if (event.key === 'Escape' && (open || input.value)) {
      // The first Escape closes the list; the next one closes the dialog.
      event.preventDefault();
      event.stopPropagation();
      input.value = '';
      show(false);
    }
  });

  drawChips();
  const picker = el('div', { className: 'role-picker', 'data-testid': 'user-roles-picker' }, [chips, input, list, empty]);
  // From a chip, too, the first Escape closes the list and not the dialog.
  picker.addEventListener('keydown', (event) => {
    if (event.key !== 'Escape' || !open) return;
    event.preventDefault();
    event.stopPropagation();
    show(false);
  });
  return picker;
}

export function buildUserSavePayload({
  email,
  displayName,
  enabled,
  selectedRoles,
  grants,
  existing,
  password,
  catalogAvailable,
  rolesDirty = true,
  appAccessDirty = true,
}) {
  const payload = {
    email: String(email || '').trim(),
    username: String(email || '').trim(),
    displayName: String(displayName || '').trim(),
    enabled: Boolean(enabled),
  };
  // P10 #12 + 1.1.0 fix #4: When the roles/apps catalog failed to load, NEVER send empty
  // roles/appAccess on an edit. On edit, also omit roles or appAccess unless that part changed.
  if (catalogAvailable) {
    if (!existing || rolesDirty) {
      payload.roles = [...selectedRoles];
    }
    if (!existing || appAccessDirty) {
      payload.appAccess = grants
        .filter((g) => g.canOpen || g.canCustomize)
        .map(({ appName, canOpen, canCustomize }) => ({ appName, canOpen, canCustomize }));
    }
  }
  if (!existing) {
    payload.password = password;
  }
  return payload;
}

export function mountUsersSection(container, { state, notify }) {
  let cancelled = false;
  let users = [];
  let catalog = { roles: [], apps: [] };
  let catalogError = null;
  // Track session-granted SSO link permissions (7-day TTL) even if list API omits them
  const sessionAllowMap = new Map();

  const canManageUsers = Boolean(
    state.user?.isMasterAdmin || state.user?.capabilities?.securityAdmin || state.meta?.capabilities?.securityAdmin,
  );
  const isMasterAdmin = Boolean(state.user?.isMasterAdmin);
  const ownerEmail = state.user?.email || '';

  const statusHost = el('div');
  const catalogErrHost = el('div');
  const tableHost = el('div');

  const setError = (err) => {
    clearNode(statusHost);
    if (!err) return;
    const msg = err instanceof ApiError ? err.message : String(err);
    statusHost.appendChild(renderBanner({ type: 'error', text: msg }));
  };

  const setCatalogError = (err) => {
    clearNode(catalogErrHost);
    catalogError = err || null;
    if (!err) return;
    const msg = err instanceof ApiError ? err.message : String(err);
    catalogErrHost.appendChild(
      renderBanner({
        type: 'warning',
        text: t('ui.settings.users.catalogLoadError', { error: msg }),
      }),
    );
  };

  function openAllowSsoLinkModal(user) {
    const errBox = el('div');
    const emailInput = el('input', {
      id: 'allow-sso-email',
      type: 'email',
      className: 'input',
      required: true,
      value: user.email || '',
      'data-testid': 'allow-sso-email',
    });
    let closeModal = () => {};
    const saveBtn = el('button', {
      type: 'button',
      className: 'btn btn-primary',
      'data-testid': 'allow-sso-submit',
      text: t('ui.settings.users.allowSsoBtn'),
      onClick: async () => {
        clearNode(errBox);
        const expectedEmail = emailInput.value.trim();
        if (!expectedEmail) {
          errBox.appendChild(renderBanner({ type: 'error', text: t('ui.auth.email') }));
          return;
        }
        saveBtn.disabled = true;
        try {
          // Matches P1 AllowLinkBody { email } with deny_unknown_fields + fresh_sign_in
          await runWithReauth(ownerEmail, () =>
            api.post(`/api/system/security/users/${encodeURIComponent(user.id)}/allow-sso-link`, {
              email: expectedEmail,
            }),
          );
          const expiresAt = new Date(Date.now() + 7 * 24 * 60 * 60 * 1000).toISOString();
          sessionAllowMap.set(user.id, { expectedEmail, expiresAt, usedAt: null });
          closeModal('done');
          notify('success', t('ui.settings.users.allowSsoGranted', { email: expectedEmail }));
          await load();
        } catch (err) {
          errBox.appendChild(renderBanner({ type: 'error', text: err instanceof ApiError ? err.message : String(err) }));
        } finally {
          saveBtn.disabled = false;
        }
      },
    });

    closeModal = openModal({
      title: t('ui.settings.users.allowSsoTitle', { account: accountLabel(user) }),
      closeLabel: t('ui.common.close'),
      body: el('div', { className: 'form-stack' }, [
        el('p', { className: 'card-desc', text: t('ui.settings.users.allowSsoDesc') }),
        errBox,
        el('div', { className: 'field' }, [
          el('label', { for: 'allow-sso-email', text: t('ui.settings.users.expectedSsoEmail') }),
          emailInput,
        ]),
      ]),
      footer: [
        el('button', { type: 'button', className: 'btn', text: t('ui.common.cancel'), onClick: () => closeModal('cancel') }),
        saveBtn,
      ],
    });
  }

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
    const initialRolesKey = [...selectedRoles].sort().join('\0');
    const grants = catalog.apps.map((app) => {
      const found = (existing?.appAccess || []).find((g) => g.appName === app.name);
      return {
        appName: app.name,
        label: app.label || app.name,
        canOpen: Boolean(found?.canOpen),
        canCustomize: Boolean(found?.canCustomize),
        unknownApp: false,
      };
    });
    const staleGrants = existing ? unknownAppGrants(existing.appAccess, catalog.apps) : [];
    for (const sg of staleGrants) {
      grants.push(sg);
    }
    const snapshotAppAccess = () => grants
      .filter((g) => g.canOpen || g.canCustomize)
      .map((g) => `${g.appName}:${g.canOpen ? 1 : 0}:${g.canCustomize ? 1 : 0}`)
      .sort()
      .join('\0');
    const initialAppAccessKey = snapshotAppAccess();
    const staleRoles = existing ? unknownAssignedRoles(existing.roles, catalog.roles, catalog.apps) : [];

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
          const rolesDirty = !existing || [...selectedRoles].sort().join('\0') !== initialRolesKey;
          // Taking App Admin away sends the grants too, so what is saved is what is shown.
          const lostAppAdmin = grants.some((g) => !g.unknownApp
            && existing?.roles?.includes(`${g.appName}:admin`) && !selectedRoles.has(`${g.appName}:admin`));
          const appAccessDirty = !existing || lostAppAdmin || snapshotAppAccess() !== initialAppAccessKey;
          const payload = buildUserSavePayload({
            email: emailInput.value,
            displayName: displayNameInput.value,
            enabled: enabledCheck.checked,
            selectedRoles,
            grants,
            existing,
            password: passwordInput.value,
            catalogAvailable: !catalogError,
            rolesDirty,
            appAccessDirty,
          });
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

    const openNoRoleHost = el('div', { 'data-testid': 'user-open-no-role-warnings' });
    const updateOpenNoRoleWarnings = () => {
      clearNode(openNoRoleHost);
      if (catalogError) return;
      const missing = appsOpenWithoutRole(grants, selectedRoles, catalog.roles);
      if (missing.length === 0) return;
      const appNames = missing.map((g) => g.label || g.appName).join(', ');
      openNoRoleHost.appendChild(
        renderBanner({
          type: 'warning',
          text: t('ui.settings.users.openWithoutRoleWarning', { apps: appNames }),
        }),
      );
    };

    const generalRoles = filterGeneralRoles(catalog.roles, catalog.apps);
    const hasRoleRows = generalRoles.length > 0 || staleRoles.length > 0;
    const rolesBlock = el('div', { className: 'field' }, [
      el('label', { for: 'user-role-search', text: t('ui.settings.users.colRoles') }),
      catalogError
        ? renderBanner({
            type: 'warning',
            text: t('ui.settings.users.catalogLoadError', {
              error: catalogError instanceof ApiError ? catalogError.message : String(catalogError),
            }),
          })
        : hasRoleRows
          ? buildRolePicker({
              roles: generalRoles.map((role) => ({
                name: role.name,
                label: role.label || resolveRoleDisplay(role.name, catalog.roles).label,
              })),
              stale: staleRoles.map((name) => ({ name, label: name, stale: true })),
              selected: selectedRoles,
              onChange: updateOpenNoRoleWarnings,
            })
          : el('p', { className: 'field-hint', text: t('ui.settings.roles.noRoles') }),
    ]);

    const grantsBlock = grants.length
      ? el('div', { className: 'table-scroll' }, [
          el('table', { className: 'data-table responsive-table', 'data-testid': 'user-grants-table' }, [
            el('thead', null, el('tr', null, [
              el('th', { text: t('ui.header.appsGroup') }),
              el('th', { text: t('ui.settings.roles.openGrant') }),
              el('th', { text: t('ui.settings.roles.appAdminGrant') }),
              el('th', { text: t('ui.settings.users.canChangeApp') }),
            ])),
            el('tbody', null, grants.map((g) => {
              const adminRoleName = `${g.appName}:admin`;
              const isAdmin = !g.unknownApp && selectedRoles.has(adminRoleName);
              const appAriaPrefix = `${g.label} (${g.appName})`;
              const openIncludedHint = el('span', {
                className: 'muted-text',
                hidden: !isAdmin,
                text: ` ${t('ui.settings.roles.includedLabel')}`,
              });
              const openCb = el('input', {
                type: 'checkbox',
                checked: isAdmin || g.canOpen,
                disabled: isAdmin,
                'aria-label': `${appAriaPrefix} — ${t('ui.settings.roles.openGrant')}`,
                'data-testid': `user-grant-open-${g.appName}`,
                onChange: () => {
                  g.canOpen = openCb.checked;
                  updateOpenNoRoleWarnings();
                },
              });
              const custCb = el('input', {
                type: 'checkbox',
                checked: g.canCustomize,
                'aria-label': `${appAriaPrefix} — ${t('ui.settings.users.canChangeApp')}`,
                'data-testid': `user-grant-customize-${g.appName}`,
                onChange: () => { g.canCustomize = custCb.checked; },
              });
              const adminCb = g.unknownApp
                ? null
                : el('input', {
                    type: 'checkbox',
                    checked: isAdmin,
                    'aria-label': `${appAriaPrefix} — ${t('ui.settings.roles.appAdminGrant')}`,
                    'data-testid': `user-grant-admin-${g.appName}`,
                    onChange: () => {
                      if (adminCb.checked) {
                        selectedRoles.add(adminRoleName);
                        openCb.checked = true;
                        openCb.disabled = true;
                        openIncludedHint.hidden = false;
                      } else {
                        selectedRoles.delete(adminRoleName);
                        openCb.disabled = false;
                        openCb.checked = g.canOpen;
                        openIncludedHint.hidden = true;
                        // Changing the application goes with App Admin; it can be ticked again.
                        g.canCustomize = false;
                        custCb.checked = false;
                      }
                      updateOpenNoRoleWarnings();
                    },
                  });
              return el('tr', { 'data-testid': g.unknownApp ? `user-stale-app-row-${g.appName}` : `user-grant-row-${g.appName}` }, [
                el('td', { 'data-label': t('ui.header.appsGroup') }, [
                  el('strong', { text: g.label }),
                  g.unknownApp ? ' ' : el('span', { className: 'muted-text mono', text: ` ${g.appName}` }),
                  g.unknownApp
                    ? el('span', { className: 'badge badge-warning', text: t('ui.settings.users.appNoLongerExists') })
                    : null,
                  g.unknownApp
                    ? el('div', { className: 'field-hint', text: t('ui.settings.users.appNoLongerExistsRemoveNote') })
                    : null,
                ]),
                el('td', { 'data-label': t('ui.settings.roles.openGrant') }, [openCb, openIncludedHint]),
                el('td', { 'data-label': t('ui.settings.roles.appAdminGrant') }, adminCb || el('span', { className: 'muted-text', text: '—' })),
                el('td', { 'data-label': t('ui.settings.users.canChangeApp') }, custCb),
              ]);
            })),
          ]),
        ])
      : null;

    updateOpenNoRoleWarnings();

    // Only hides rows: what is ticked in them stays and is saved.
    let grantSearch = null;
    if (grantsBlock && grants.length >= APP_SEARCH_FROM) {
      const rows = grantsBlock.querySelectorAll('tr[data-testid]');
      const none = el('p', { className: 'field-hint', role: 'status', hidden: true, text: t('ui.header.noMatchingApps') });
      const input = el('input', {
        type: 'search',
        className: 'input',
        placeholder: t('ui.settings.users.findApp'),
        'aria-label': t('ui.settings.users.findApp'),
        'data-testid': 'user-grants-search',
      });
      const filter = () => {
        const query = input.value.trim().toLowerCase();
        let found = 0;
        // Rows are drawn in the order of `grants`.
        grants.forEach((g, i) => {
          rows[i].hidden = Boolean(query)
            && !g.label.toLowerCase().includes(query) && !g.appName.toLowerCase().includes(query);
          if (!rows[i].hidden) found += 1;
        });
        none.hidden = found > 0;
      };
      input.addEventListener('input', filter);
      input.addEventListener('keydown', (event) => {
        if (event.key !== 'Escape' || !input.value) return;
        event.preventDefault();
        event.stopPropagation();
        input.value = '';
        filter();
      });
      grantSearch = el('div', { className: 'field' }, [input, none]);
    }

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
      !existing
        ? el('div', { className: 'field' }, [
            el('label', { for: 'user-password', text: t('ui.auth.newPassword') }),
            passwordInput,
          ])
        : null,
      el('label', { className: 'checkbox-row' }, [enabledCheck, t('ui.common.enabled')]),
      rolesBlock,
      openNoRoleHost,
      grantSearch,
      grantsBlock,
      grantsBlock
        ? el('p', { className: 'field-hint', 'data-testid': 'user-change-app-hint', text: t('ui.settings.users.canChangeAppHint') })
        : null,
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
          await runWithReauth(ownerEmail, () =>
            api.post(`/api/system/security/users/${encodeURIComponent(user.id)}/reset-password`, {
              newPassword: pwInput.value,
            }),
          );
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

  function openMakeMasterModal(user) {
    const errBox = el('div');
    const emailInput = el('input', {
      id: 'make-master-email',
      type: 'email',
      className: 'input',
      autocomplete: 'off',
      'data-testid': 'make-master-email',
    });
    const confirmBtn = el('button', {
      type: 'submit',
      className: 'btn btn-danger',
      disabled: true,
      form: 'make-master-form',
      'data-testid': 'make-master-submit',
      text: t('ui.settings.users.makeMaster'),
    });
    const matches = () => emailInput.value.trim() === String(user.email || '');
    emailInput.addEventListener('input', () => { confirmBtn.disabled = !matches(); });
    let closeModal = () => {};
    let busy = false;
    const form = el('form', {
      id: 'make-master-form',
      className: 'form-stack',
      novalidate: true,
      onSubmit: async (event) => {
        event.preventDefault();
        if (busy || !matches()) return;
        busy = true;
        confirmBtn.disabled = true;
        clearNode(errBox);
        try {
          await runWithReauth(ownerEmail, () =>
            api.put(`/api/system/master-admins/${encodeURIComponent(user.id)}`, { confirmation: emailInput.value.trim() }),
          );
          closeModal('done');
          notify('success', t('ui.settings.users.masterMade', { account: accountLabel(user) }));
          await load();
        } catch (err) {
          errBox.appendChild(renderBanner({ type: 'error', text: err instanceof ApiError ? err.message : String(err) }));
        } finally {
          busy = false;
          confirmBtn.disabled = !matches();
        }
      },
    }, [
      renderBanner({ type: 'warning', text: t('ui.settings.users.makeMasterDesc', { account: accountLabel(user) }) }),
      errBox,
      el('div', { className: 'field' }, [
        el('label', { for: 'make-master-email', text: t('ui.settings.users.makeMasterEmail', { email: user.email || '' }) }),
        emailInput,
      ]),
    ]);
    closeModal = openModal({
      title: `${t('ui.settings.users.makeMaster')} — ${accountLabel(user)}`,
      closeLabel: t('ui.common.close'),
      body: form,
      footer: [
        el('button', { type: 'button', className: 'btn', text: t('ui.common.cancel'), onClick: () => closeModal('cancel') }),
        confirmBtn,
      ],
    });
    emailInput.focus();
  }

  async function removeMaster(user) {
    const ok = await confirmDialog({
      title: t('ui.settings.users.removeMaster'),
      message: t('ui.settings.users.removeMasterConfirm', { account: accountLabel(user) }),
      confirmLabel: t('ui.settings.users.removeMaster'),
      cancelLabel: t('ui.common.cancel'),
      danger: true,
    });
    if (!ok) return;
    setError(null);
    try {
      await runWithReauth(ownerEmail, () =>
        api.delete(`/api/system/master-admins/${encodeURIComponent(user.id)}`),
      );
      notify('success', t('ui.settings.users.masterRemoved', { account: accountLabel(user) }));
      await load();
    } catch (err) {
      setError(err);
    }
  }

  function renderSsoCell(u) {
    const items = [];
    const linked = Array.isArray(u.identities) ? u.identities : [];
    const allow = u.ssoLinkAllow || u.allowSsoLink || sessionAllowMap.get(u.id) || null;

    for (const idObj of linked) {
      const prov = idObj.provider === 'access'
        ? t('ui.settings.signIn.accessTitle')
        : idObj.provider === 'oidc'
          ? t('ui.settings.signIn.oidcTitle')
          : String(idObj.provider || '');
      items.push(
        el('div', { className: 'sso-state-row', 'data-testid': `user-sso-identity-${u.id}-${idObj.id}` }, [
          el('span', { className: 'status-pill', text: `${prov}: ${idObj.email || t('ui.settings.users.ssoLinked')}` }),
          isMasterAdmin && masterAccountState(u, state.user).signInMethods
            ? el('button', {
                type: 'button',
                className: 'btn btn-quiet btn-xs',
                'data-testid': `btn-admin-unlink-${u.id}-${idObj.id}`,
                text: t('ui.account.unlinkBtn'),
                onClick: async () => {
                  const ok = await confirmDialog({
                    title: t('ui.account.unlinkBtn'),
                    message: t('ui.settings.users.adminUnlinkConfirm', { account: accountLabel(u), provider: prov }),
                    confirmLabel: t('ui.account.unlinkBtn'),
                    cancelLabel: t('ui.common.cancel'),
                    danger: true,
                  });
                  if (!ok) return;
                  setError(null);
                  try {
                    await runWithReauth(ownerEmail, () =>
                      api.delete(`/api/system/security/users/${encodeURIComponent(u.id)}/identities/${encodeURIComponent(idObj.id)}`),
                    );
                    notify('success', t('ui.account.unlinkedNotice'));
                    await load();
                  } catch (err) {
                    setError(err);
                  }
                },
              })
            : null,
        ]),
      );
    }

    if (allow && !allow.usedAt) {
      items.push(
        el('div', { className: 'sso-state-row', 'data-testid': `user-sso-allow-${u.id}` }, [
          el('span', {
            className: 'badge badge-info',
            text: t('ui.settings.users.ssoAllowPending', {
              email: allow.expectedEmail || allow.email || '',
              expires: formatExpiryDate(allow.expiresAt),
            }),
          }),
        ]),
      );
    }

    if (items.length === 0 && u.ssoLinked) {
      items.push(
        el('div', { className: 'sso-state-row', 'data-testid': `user-sso-linked-${u.id}` }, [
          el('span', { className: 'status-pill', text: t('ui.settings.users.ssoLinked') }),
        ]),
      );
    }

    if (items.length === 0) {
      return el('span', { className: 'muted-text', text: t('ui.settings.users.ssoNotLinked') });
    }
    return el('div', { className: 'form-stack-tight' }, items);
  }

  function unlockButton(u) {
    return el('button', {
      type: 'button',
      className: 'btn btn-quiet btn-sm btn-xs',
      'data-testid': `btn-unlock-${u.id}`,
      text: t('ui.settings.users.unlock'),
      onClick: async () => {
        try {
          await api.post(`/api/system/security/users/${encodeURIComponent(u.id)}/unlock`, {});
          notify('success', t('ui.settings.users.unlocked'));
        } catch (err) {
          setError(err);
        }
      },
    });
  }

  function renderTable() {
    clearNode(tableHost);
    if (users.length === 0) {
      tableHost.appendChild(el('p', { className: 'muted-text', text: t('ui.settings.users.empty') }));
      return;
    }

    const tbody = el('tbody', null, users.map((u) => {
      const master = masterAccountState(u, state.user);
      const actions = [];
      if (master.editable && canManageUsers) {
        actions.push(
          el('button', {
            type: 'button',
            className: 'btn btn-quiet btn-sm btn-xs',
            text: t('ui.common.edit'),
            onClick: () => openUserEditor(u),
          }),
          el('button', {
            type: 'button',
            className: 'btn btn-quiet btn-sm btn-xs',
            text: t('ui.settings.users.resetPassword'),
            onClick: () => openResetModal(u),
          }),
          unlockButton(u),
          el('button', {
            type: 'button',
            className: 'btn btn-danger btn-sm btn-xs',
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
        );
      }

      if (master.canUnlock && canManageUsers) actions.push(unlockButton(u));
      if (master.canMake) {
        actions.push(
          el('button', {
            type: 'button',
            className: 'btn btn-quiet btn-sm btn-xs',
            'data-testid': `btn-make-master-${u.id}`,
            text: t('ui.settings.users.makeMaster'),
            onClick: () => openMakeMasterModal(u),
          }),
        );
      }
      if (master.canRemove) {
        actions.push(
          el('button', {
            type: 'button',
            className: 'btn btn-danger btn-sm btn-xs',
            'data-testid': `btn-remove-master-${u.id}`,
            text: t('ui.settings.users.removeMaster'),
            onClick: () => void removeMaster(u),
          }),
        );
      }

      if (isMasterAdmin && u.enabled && master.signInMethods) {
        actions.push(
          el('button', {
            type: 'button',
            className: 'btn btn-quiet btn-sm btn-xs',
            'data-testid': `btn-allow-sso-${u.id}`,
            text: t('ui.settings.users.allowSsoBtn'),
            onClick: () => openAllowSsoLinkModal(u),
          }),
        );
      }

      return el('tr', null, [
        el('td', { 'data-label': t('ui.settings.users.colAccount') }, [
          el('div', null, [
            el('strong', { text: accountLabel(u) }),
            master.kind === 'person' ? null : ' ',
            master.kind === 'person'
              ? null
              : el('span', {
                  className: 'badge badge-owner',
                  'data-testid': `user-master-badge-${u.id}`,
                  text: t(master.kind === 'primary' ? 'ui.header.primaryOwner' : 'ui.header.masterAdmin'),
                }),
          ]),
          u.displayName ? el('div', { className: 'muted-text', text: u.displayName }) : null,
        ]),
        el('td', { 'data-label': t('ui.settings.users.colStatus') }, el('span', {
          className: 'status-pill',
          text: u.enabled ? t('ui.common.enabled') : t('ui.common.disabled'),
        })),
        el('td', { 'data-label': t('ui.settings.users.colRoles') }, (u.roles && u.roles.length)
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
        el('td', { 'data-label': t('ui.settings.users.colApps') }, (u.appAccess && u.appAccess.length)
          ? el('div', null, u.appAccess.map((g) => {
              const parts = [];
              if (g.canOpen) parts.push(t('ui.settings.roles.openGrant'));
              if (g.canCustomize) parts.push(t('ui.settings.users.canChangeApp'));
              return el('div', null, [el('strong', { text: g.appName }), `: ${parts.join(' + ')}`]);
            }))
          : el('span', { className: 'muted-text', text: t('ui.common.none') })),
        el('td', { 'data-label': t('ui.settings.users.colSso') }, renderSsoCell(u)),
        el('td', { 'data-label': t('ui.settings.users.colActions') }, [
          el('div', { className: 'row-actions' }, actions),
          master.reasonKey
            ? el('p', { className: 'field-hint', 'data-testid': `user-locked-reason-${u.id}`, text: t(master.reasonKey) })
            : null,
        ]),
      ]);
    }));

    tableHost.appendChild(
      el('div', { className: 'table-scroll' }, [
        el('table', { className: 'data-table responsive-table users-table', 'data-testid': 'users-table' }, [
          el('thead', null, el('tr', null, [
            el('th', { text: t('ui.settings.users.colAccount') }),
            el('th', { text: t('ui.settings.users.colStatus') }),
            el('th', { text: t('ui.settings.users.colRoles') }),
            el('th', { text: t('ui.settings.users.colApps') }),
            el('th', { text: t('ui.settings.users.colSso') }),
            el('th', { text: t('ui.settings.users.colActions') }),
          ])),
          tbody,
        ]),
      ]),
    );
  }

  async function load() {
    setError(null);
    setCatalogError(null);
    clearNode(tableHost);
    tableHost.appendChild(el('p', { className: 'muted-text', text: t('ui.common.loading') }));
    const [userRes, catRes] = await Promise.allSettled([
      api.get('/api/system/security/users'),
      api.get('/api/system/security/catalog'),
    ]);
    if (cancelled) return;

    if (catRes.status === 'rejected') {
      // Never swallow catalog errors (P10 #12)
      catalog = { roles: [], apps: [] };
      setCatalogError(catRes.reason);
    } else {
      catalog = {
        roles: Array.isArray(catRes.value?.roles) ? catRes.value.roles : [],
        apps: Array.isArray(catRes.value?.apps) ? catRes.value.apps : [],
      };
    }

    if (userRes.status === 'rejected') {
      clearNode(tableHost);
      setError(userRes.reason);
      return;
    }

    users = Array.isArray(userRes.value?.data) ? userRes.value.data : [];
    renderTable();
  }

  const newBtn = canManageUsers
    ? el('button', {
      type: 'button',
      className: 'btn btn-primary btn-sm',
      'data-testid': 'btn-new-user',
      text: t('ui.settings.users.newUser'),
      onClick: () => openUserEditor(null),
    })
    : null;

  const card = el('section', null, [
    actionBar([newBtn], [
      el('button', { type: 'button', className: 'btn btn-sm', text: t('ui.common.refresh'), onClick: load }),
    ]),
    sectionIntro(t('ui.settings.users.title'), t('ui.settings.users.desc')),
    statusHost,
    catalogErrHost,
    tableHost,
  ]);

  container.appendChild(card);
  void load();
  return () => { cancelled = true; };
}
