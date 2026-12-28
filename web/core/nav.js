/**
 * Shell header (single-row with searchable app switcher & unified account menu),
 * sidebar navigation from menu metadata, recent/favorites, breadcrumbs, and role display helpers.
 */

import { el, clearNode, envBadgeClass } from './dom.js';
import { t, getLocale, localeDisplayName, supportedLocales } from './i18n.js';
import { safeInternalRedirect } from './router.js';

const BUILTIN_ROLE_LABEL_KEYS = {
  FW_SystemAdminRole: 'ui.settings.roles.systemAdminRole',
  FW_DesignerRole: 'ui.settings.roles.designerRole',
};

/**
 * Resolves a technical role identifier (e.g. FW_SystemAdminRole) into a human-readable
 * label plus its technical name for secondary display.
 */
export function resolveRoleDisplay(roleName, catalogRoles = []) {
  const raw = String(roleName || '').trim();
  if (!raw) return { label: t('ui.common.unknown'), technicalName: '' };
  const match = Array.isArray(catalogRoles)
    ? catalogRoles.find((r) => r && r.name === raw)
    : null;
  if (match && match.label && match.label !== raw) {
    return { label: match.label, technicalName: raw };
  }
  const builtInKey = BUILTIN_ROLE_LABEL_KEYS[raw];
  if (builtInKey) {
    return { label: t(builtInKey), technicalName: raw };
  }
  // Convert technical PascalCase / FW_ prefixed names into a readable fallback label
  const stripped = raw.replace(/^FW_/, '').replace(/Role$/, '');
  const spaced = stripped
    .replace(/([a-z0-9])([A-Z])/g, '$1 $2')
    .replace(/[_-]+/g, ' ')
    .trim();
  const label = spaced || raw;
  return { label, technicalName: label !== raw ? raw : '' };
}

export function isMenuItemVisible(item) {
  if (!item || typeof item !== 'object') return false;
  if (item.visible !== undefined) return Boolean(item.visible);
  return item.hidden !== true;
}

export function resolveMenuItemTarget(item, appName) {
  if (item.route) {
    const safe = safeInternalRedirect(item.route, '');
    return safe || null;
  }
  const targetType = item.target?.type ?? (item.form ? 'form' : item.action ? 'function' : null);
  const targetName =
    (item.target && 'name' in item.target ? item.target.name : null) ??
    item.form ??
    item.action ??
    '';
  if (!targetName) return null;
  if (targetType === 'function') return `/action/${encodeURIComponent(targetName)}`;
  if (targetType === 'report') return `/report/${encodeURIComponent(targetName)}`;
  if (targetType === 'form' && appName) {
    return `/app/${encodeURIComponent(appName)}/form/${encodeURIComponent(targetName)}`;
  }
  return null;
}

export function firstAccessibleFormInApp(app) {
  if (!app || !Array.isArray(app.menus)) return null;
  const search = (items) => {
    for (const item of items || []) {
      if (!isMenuItemVisible(item)) continue;
      if (item.target?.type === 'form' && item.target.name) return item.target.name;
      if (item.form) return item.form;
      if (Array.isArray(item.items)) {
        const found = search(item.items);
        if (found) return found;
      }
    }
    return null;
  };
  for (const menu of app.menus) {
    const found = search(menu.items);
    if (found) return found;
  }
  return null;
}

export function flattenMenuLeaves(app) {
  const leaves = [];
  if (!app || !Array.isArray(app.menus)) return leaves;
  const walk = (menuName, items) => {
    for (const item of items || []) {
      if (!isMenuItemVisible(item)) continue;
      if (Array.isArray(item.items) && item.items.length > 0) {
        walk(menuName, item.items);
        continue;
      }
      const href = resolveMenuItemTarget(item, app.name);
      if (!href) continue;
      leaves.push({
        app: app.name,
        menuName,
        itemId: item.id || href,
        label: item.label || item.form || item.action || href,
        href,
      });
    }
  };
  for (const menu of app.menus) {
    walk(menu.name, menu.items);
  }
  return leaves;
}

export function canAccessSettings(user, meta) {
  return Boolean(
    user?.isMasterAdmin ||
    user?.capabilities?.securityAdmin ||
    user?.capabilities?.maintenance ||
    meta?.capabilities?.securityAdmin ||
    meta?.capabilities?.maintenance,
  );
}

/**
 * P10 #11: per-section Settings capability gate so maintenance capability only
 * enters maintenance sections (updates, instance), not user/role/sign-in admin.
 */
export function canAccessSettingsSection(user, meta, section) {
  if (user?.isMasterAdmin) return true;
  const secAdmin = Boolean(user?.capabilities?.securityAdmin || meta?.capabilities?.securityAdmin);
  const maint = Boolean(user?.capabilities?.maintenance || meta?.capabilities?.maintenance);
  if (section === 'updates' || section === 'instance') return maint || secAdmin;
  if (section === 'mail' || section === 'data' || section === 'ai' || section === 'ai-data') return false;
  if (section === 'users' || section === 'invites' || section === 'roles' || section === 'sign-in' || section === 'applications') {
    return secAdmin;
  }
  return secAdmin || maint;
}

export function canAccessDesigner(user, meta, env) {
  const devEnv = String(env || '').toUpperCase() === 'DEV';
  const hasCap = Boolean(
    user?.isMasterAdmin ||
    user?.capabilities?.designer ||
    meta?.capabilities?.designer,
  );
  return devEnv && hasCap;
}

export function canViewDesigner(user, meta) {
  return Boolean(
    user?.isMasterAdmin ||
    user?.capabilities?.designer ||
    meta?.capabilities?.designer ||
    (Array.isArray(meta?.customizeApps) && meta.customizeApps.length > 0) ||
    (Array.isArray(meta?.apps) && meta.apps.some((a) => a && a.canCustomize)),
  );
}

/**
 * Shell gate for AI Tools (/account/ai-tools): available to anyone who may design
 * (Customize on at least one app) or the Master Admin.
 */
export function canAccessAiTools(user, meta) {
  return canViewDesigner(user, meta);
}

export function buildBreadcrumbs(route, state) {
  const crumbs = [{ label: t('ui.nav.home'), href: '/' }];
  const apps = state.meta?.apps ?? [];

  if (route.area === 'home') {
    return [{ label: t('ui.nav.home'), href: null }];
  }

  if (route.area === 'work') {
    const appName = route.params.app;
    if (appName) {
      const appObj = apps.find((a) => a.name === appName);
      if (!appObj) {
        crumbs.push({ label: t('ui.work.states.noPermissionTitle'), href: null });
        return crumbs;
      }
      crumbs.push({ label: appObj.label || appName, href: `/app/${encodeURIComponent(appName)}` });
    }
    if (route.params.form) {
      const formObj = (state.meta?.forms ?? []).find((f) => f.name === route.params.form);
      if (!formObj) {
        crumbs.push({ label: t('ui.work.states.noPermissionTitle'), href: null });
        return crumbs;
      }
      crumbs.push({
        label: formObj.label || route.params.form,
        href: route.params.id
          ? `/app/${encodeURIComponent(appName)}/form/${encodeURIComponent(route.params.form)}`
          : null,
      });
    }
    if (route.params.id) {
      const idLabel = route.params.id === 'new'
        ? t('ui.work.form.newBreadcrumb')
        : `#${route.params.id}`;
      crumbs.push({ label: idLabel, href: null });
    }
    if (route.name === 'work-action') {
      crumbs.push({ label: route.params.name, href: null });
    }
    if (route.name === 'work-report') {
      crumbs.push({ label: route.params.name, href: null });
    }
    if (crumbs.length > 0) crumbs[crumbs.length - 1].href = null;
    return crumbs;
  }

  if (route.area === 'designer') {
    crumbs.push({ label: t('ui.nav.designer'), href: '/designer' });
    if (route.name === 'designer-wizard') {
      crumbs.push({ label: t('ui.designer.wizard.title'), href: null });
      return crumbs;
    }
    if (route.name === 'designer-packages') {
      crumbs.push({ label: t('ui.designer.packages.title'), href: null });
      return crumbs;
    }
    if (route.name === 'designer-orphans') {
      crumbs.push({ label: t('ui.designer.orphans.title'), href: null });
      return crumbs;
    }
    if (route.name === 'designer-ai-proposals') {
      crumbs.push({ label: t('ui.designer.aiProposals.title'), href: null });
      return crumbs;
    }
    if (route.params.app) {
      const appObj = apps.find((a) => a.name === route.params.app);
      crumbs.push({
        label: appObj?.label || route.params.app,
        href: `/designer/app/${encodeURIComponent(route.params.app)}`,
      });
    }
    if (route.params.model && route.params.model !== '_') {
      const appObj = apps.find((a) => a.name === route.params.app);
      const modelObj = appObj?.models?.find((m) => m.name === route.params.model);
      crumbs.push({
        label: modelObj?.label || route.params.model,
        href: `/designer/app/${encodeURIComponent(route.params.app)}/model/${encodeURIComponent(route.params.model)}`,
      });
    }
    if (route.params.kind) {
      const kindKey = `ui.designer.kind.${route.params.kind}`;
      const translatedKind = t(kindKey);
      const kindLabel = translatedKind === kindKey ? route.params.kind : translatedKind;
      if (route.params.name) {
        const labelKey = `${route.params.kind}:${route.params.name}`;
        const displayName = state.designerArtifactLabels?.get?.(labelKey) || route.params.name;
        crumbs.push({ label: `${kindLabel}: ${displayName}`, href: null });
      } else {
        crumbs.push({ label: `${t('ui.designer.newItemPrefix')} ${kindLabel}`, href: null });
      }
    }
    crumbs[crumbs.length - 1].href = null;
    return crumbs;
  }

  if (route.area === 'settings') {
    if (route.name === 'account' || route.name === 'account-password') {
      crumbs.push({ label: t('ui.nav.myAccount'), href: null });
      return crumbs;
    }
    if (route.name === 'account-ai-tools') {
      crumbs.push({ label: t('ui.nav.myAccount'), href: '/account/security' });
      crumbs.push({ label: t('ui.aiTools.title'), href: null });
      return crumbs;
    }
    crumbs.push({ label: t('ui.nav.settings'), href: '/settings/users' });
    const tabMap = {
      users: 'ui.settings.tabUsers',
      invites: 'ui.settings.tabInvites',
      roles: 'ui.settings.tabRoles',
      'sign-in': 'ui.settings.tabSignIn',
      mail: 'ui.settings.tabMail',
      data: 'ui.settings.tabData',
      applications: 'ui.settings.tabApplications',
      instance: 'ui.settings.tabInstance',
      backups: 'ui.settings.tabBackups',
      updates: 'ui.settings.tabUpdates',
      ai: 'ui.settings.tabAi',
      'ai-data': 'ui.settings.tabAiData',
      'view-tokens': 'ui.settings.tabViewTokens',
    };
    const key = tabMap[route.params.section];
    if (key) crumbs.push({ label: t(key), href: null });
    crumbs[crumbs.length - 1].href = null;
    return crumbs;
  }

  return crumbs;
}

/** The tab title: `record – page | brand (instance)`. */
export function formatTitle({ page, record, brand, instance }) {
  const suffix = instance ? `${brand} (${instance})` : brand;
  const head = [record, page].map((part) => String(part ?? '').trim()).filter(Boolean).join(' – ');
  return head ? `${head} | ${suffix}` : suffix;
}

/** The page part of the title as the route alone tells it; a page with more to say sets its own. */
export function routeTitle(route, state) {
  if (route.area === 'auth') return '';
  if (route.area === 'home') return t('ui.home.title');
  if (route.name === 'designer-root') return t('ui.designer.title');
  // A work record is named by its form: the breadcrumb shows the record id.
  if (route.area !== 'work') return buildBreadcrumbs(route, state).at(-1).label;
  const meta = state.meta;
  if (!meta) return '';
  const { app, form, id, name } = route.params;
  const named = (list, key) => (list ?? []).find((entry) => entry?.name === key);
  if (route.name === 'work-action') return named(meta.functions, name)?.label || name;
  if (route.name === 'work-report') return named(meta.reports, name)?.label || name;
  if (route.name === 'work-app') {
    const appMeta = named(meta.apps, app);
    return appMeta ? appMeta.label || appMeta.name : t('ui.work.states.noPermissionTitle');
  }
  const formMeta = named(meta.forms, form);
  if (!formMeta || !named(meta.tables, formMeta.table)) return t('ui.work.states.noPermissionTitle');
  const caption = formMeta.label || formMeta.name;
  return id === 'new' ? t('ui.work.form.newTitle', { form: caption }) : caption;
}

/**
 * The one writer of `document.title`. `open` shows the route's title at once and returns
 * the setter for that page; the setter of a page that was left does nothing.
 */
export function createTitleOwner({ state, brand, doc = document }) {
  let current = 0;
  return {
    open(route) {
      const mine = ++current;
      const set = (page, record) => {
        if (mine === current) doc.title = formatTitle({ page, record, ...brand() });
      };
      set(routeTitle(route, state));
      return set;
    },
  };
}

function appHrefForRoute(app, route) {
  if (route.area === 'designer') {
    const firstModel = app.models?.[0]?.name;
    return firstModel
      ? `/designer/app/${encodeURIComponent(app.name)}/model/${encodeURIComponent(firstModel)}`
      : `/designer/app/${encodeURIComponent(app.name)}`;
  }
  const firstForm = firstAccessibleFormInApp(app);
  return firstForm
    ? `/app/${encodeURIComponent(app.name)}/form/${encodeURIComponent(firstForm)}`
    : `/app/${encodeURIComponent(app.name)}`;
}

function userInitials(user) {
  const source = (user?.displayName || user?.email || user?.username || '?').trim();
  const parts = source.split(/[\s@._-]+/).filter(Boolean);
  if (parts.length >= 2) return `${parts[0][0]}${parts[1][0]}`.toUpperCase();
  return source.slice(0, 2).toUpperCase();
}

/**
 * Searchable, keyboard-usable Apps-only switcher popover.
 */
function buildAppSwitcher({ apps, route, onNavigate }) {
  const currentAppName = route.params?.app || null;
  const currentApp = currentAppName ? apps.find((a) => a.name === currentAppName) : null;
  const currentLabel = currentApp ? (currentApp.label || currentApp.name) : t('ui.header.switchApp');

  let open = false;
  let activeIndex = -1;
  let filtered = [...apps];

  const wrap = el('div', { className: 'header-popover-wrap app-switcher-wrap' });
  const listId = 'app-switcher-listbox';

  const trigger = el('button', {
    type: 'button',
    id: 'app-switcher',
    className: 'header-trigger app-switcher-trigger',
    'aria-label': t('ui.a11y.appSwitcher'),
    'aria-haspopup': 'listbox',
    'aria-expanded': 'false',
    'aria-controls': listId,
    'data-testid': 'app-switcher',
  }, [
    el('span', { className: 'trigger-label', 'data-testid': 'app-switcher-current', text: currentLabel }),
    el('span', { className: 'trigger-caret', 'aria-hidden': 'true', text: '▾' }),
  ]);

  const searchInput = el('input', {
    type: 'search',
    className: 'input popover-search',
    placeholder: t('ui.header.searchApps'),
    'aria-label': t('ui.header.searchApps'),
    'aria-controls': listId,
    'data-testid': 'app-switcher-search',
  });

  const listbox = el('ul', {
    id: listId,
    className: 'switcher-list',
    role: 'listbox',
    'aria-label': t('ui.header.appsGroup'),
    'data-testid': 'app-switcher-list',
  });

  const panel = el('div', {
    className: 'header-popover app-switcher-popover',
    hidden: true,
    'data-testid': 'app-switcher-panel',
  }, [
    el('div', { className: 'popover-search-wrap' }, [searchInput]),
    listbox,
  ]);

  const setActive = (idx) => {
    const items = listbox.querySelectorAll('[role="option"]');
    if (items.length === 0) {
      activeIndex = -1;
      searchInput.removeAttribute('aria-activedescendant');
      return;
    }
    activeIndex = ((idx % items.length) + items.length) % items.length;
    items.forEach((node, i) => {
      node.classList.toggle('is-active', i === activeIndex);
    });
    const activeNode = items[activeIndex];
    if (activeNode) {
      searchInput.setAttribute('aria-activedescendant', activeNode.id);
      activeNode.scrollIntoView?.({ block: 'nearest' });
    }
  };

  const selectApp = (app) => {
    closePanel(false);
    onNavigate(appHrefForRoute(app, route));
  };

  const renderOptions = () => {
    clearNode(listbox);
    const q = searchInput.value.trim().toLowerCase();
    filtered = apps.filter((app) => {
      if (!q) return true;
      const label = String(app.label || '').toLowerCase();
      const name = String(app.name || '').toLowerCase();
      return label.includes(q) || name.includes(q);
    });

    if (apps.length === 0) {
      listbox.appendChild(el('li', { className: 'switcher-empty', text: t('ui.header.noApps') }));
      activeIndex = -1;
      return;
    }
    if (filtered.length === 0) {
      listbox.appendChild(el('li', { className: 'switcher-empty', text: t('ui.header.noMatchingApps') }));
      activeIndex = -1;
      return;
    }

    let initialIdx = 0;
    filtered.forEach((app, i) => {
      const isCurrent = app.name === currentAppName;
      if (isCurrent) initialIdx = i;
      const option = el('li', {
        id: `app-opt-${i}`,
        role: 'option',
        className: isCurrent ? 'switcher-option is-current' : 'switcher-option',
        'aria-selected': String(isCurrent),
        'data-testid': `app-switcher-option-${app.name}`,
        onClick: () => selectApp(app),
        onMouseenter: () => setActive(i),
      }, [
        el('span', { className: 'switcher-option-main' }, [
          el('span', { className: 'switcher-option-label', text: app.label || app.name }),
          el('span', { className: 'switcher-option-slug mono', text: app.name }),
        ]),
        isCurrent ? el('span', { className: 'switcher-check', 'aria-hidden': 'true', text: '✓' }) : null,
      ]);
      listbox.appendChild(option);
    });
    setActive(initialIdx);
  };

  const onOutsideClick = (event) => {
    if (!wrap.isConnected) {
      document.removeEventListener('click', onOutsideClick);
      return;
    }
    if (open && !wrap.contains(event.target)) {
      closePanel(false);
    }
  };

  const onDocKey = (event) => {
    if (!wrap.isConnected) {
      document.removeEventListener('keydown', onDocKey);
      return;
    }
    if (open && event.key === 'Escape') {
      event.preventDefault();
      event.stopPropagation();
      closePanel(true);
    }
  };

  const openPanel = () => {
    if (open) return;
    open = true;
    panel.hidden = false;
    trigger.setAttribute('aria-expanded', 'true');
    searchInput.value = '';
    renderOptions();
    document.addEventListener('click', onOutsideClick);
    document.addEventListener('keydown', onDocKey);
    searchInput.focus();
  };

  const closePanel = (returnFocus = false) => {
    if (!open) return;
    open = false;
    panel.hidden = true;
    trigger.setAttribute('aria-expanded', 'false');
    document.removeEventListener('click', onOutsideClick);
    document.removeEventListener('keydown', onDocKey);
    if (returnFocus) trigger.focus();
  };

  trigger.addEventListener('click', (event) => {
    event.stopPropagation();
    if (open) closePanel(false);
    else openPanel();
  });

  trigger.addEventListener('keydown', (event) => {
    if (event.key === 'ArrowDown' || event.key === 'Enter' || event.key === ' ') {
      event.preventDefault();
      openPanel();
    }
  });

  searchInput.addEventListener('input', () => renderOptions());
  searchInput.addEventListener('keydown', (event) => {
    if (event.key === 'ArrowDown') {
      event.preventDefault();
      setActive(activeIndex + 1);
    } else if (event.key === 'ArrowUp') {
      event.preventDefault();
      setActive(activeIndex - 1);
    } else if (event.key === 'Home') {
      event.preventDefault();
      setActive(0);
    } else if (event.key === 'End') {
      event.preventDefault();
      setActive(filtered.length - 1);
    } else if (event.key === 'Enter') {
      event.preventDefault();
      if (activeIndex >= 0 && filtered[activeIndex]) {
        selectApp(filtered[activeIndex]);
      }
    } else if (event.key === 'Tab') {
      closePanel(false);
    }
  });

  wrap.appendChild(trigger);
  wrap.appendChild(panel);
  return wrap;
}

/**
 * Unified Account Menu holding email, role, change password (local mode only),
 * display language selector, and sign out.
 */
function buildAccountMenu({ state, onNavigate, onChangeLocale, onSignOut }) {
  const user = state.user;
  const email = user?.email || user?.username || '';
  const catalogRoles = state.meta?.roles ?? [];

  let open = false;
  const wrap = el('div', { className: 'header-popover-wrap account-menu-wrap' });
  const menuId = 'account-menu-popover';

  const trigger = el('button', {
    type: 'button',
    className: 'header-trigger account-menu-trigger',
    'aria-label': `${t('ui.a11y.accountMenu')}${email ? `: ${email}` : ''}`,
    'aria-haspopup': 'true',
    'aria-expanded': 'false',
    'aria-controls': menuId,
    'data-testid': 'account-menu-trigger',
  }, [
    el('span', { className: 'account-avatar', 'aria-hidden': 'true', text: userInitials(user) }),
    el('span', { className: 'trigger-caret', 'aria-hidden': 'true', text: '▾' }),
  ]);

  const locales = supportedLocales(state.meta?.availableLocales);
  const langSelect = el('select', {
    id: 'language-switcher',
    className: 'select account-lang-select',
    'aria-label': t('ui.a11y.languageSwitcher'),
    'data-testid': 'language-switcher',
    onChange: (event) => {
      closeMenu(false);
      onChangeLocale(event.target.value);
    },
  }, locales.map((code) => el('option', {
    value: code,
    text: localeDisplayName(code),
    selected: code === getLocale() || code === getLocale().split('-')[0],
  })));
  langSelect.value = locales.includes(getLocale()) ? getLocale() : getLocale().split('-')[0];

  // Role display inside account menu
  const roleNodes = [];
  if (user?.isMasterAdmin) {
    roleNodes.push(
      el('span', {
        className: 'badge badge-owner',
        'data-testid': 'account-menu-master-admin',
        text: t('ui.header.masterAdmin'),
      }),
    );
  }
  if (user?.isPrimaryOwner) {
    roleNodes.push(
      el('span', {
        className: 'badge badge-owner',
        'data-testid': 'account-menu-primary-owner',
        text: t('ui.header.primaryOwner'),
      }),
    );
  }
  const userRoles = Array.isArray(user?.roles) ? user.roles : [];
  for (const r of userRoles) {
    const info = resolveRoleDisplay(r, catalogRoles);
    roleNodes.push(
      el('span', { className: 'badge badge-neutral' }, [
        info.label,
      ]),
    );
  }
  if (roleNodes.length === 0) {
    roleNodes.push(el('span', { className: 'badge badge-neutral', text: t('ui.header.memberRole') }));
  }

  const panel = el('div', {
    id: menuId,
    className: 'header-popover account-menu-popover',
    hidden: true,
    'data-testid': 'account-menu',
  }, [
    el('div', { className: 'account-menu-identity' }, [
      user?.displayName ? el('div', { className: 'account-menu-name', text: user.displayName }) : null,
      el('div', {
        className: 'account-menu-email',
        'data-testid': 'account-menu-email',
        text: email,
      }),
      el('div', { className: 'account-menu-roles', 'data-testid': 'account-menu-role' }, roleNodes),
    ]),
    el('div', { className: 'account-menu-section' }, [
      el('label', {
        for: 'language-switcher',
        className: 'account-menu-label',
        text: t('ui.header.language'),
      }),
      langSelect,
    ]),
    el('div', { className: 'account-menu-actions' }, [
      el('button', {
        type: 'button',
        className: 'account-menu-item',
        'data-testid': 'account-menu-my-account',
        text: t('ui.nav.myAccount'),
        onClick: () => {
          closeMenu(false);
          onNavigate('/account/security');
        },
      }),
      el('button', {
        type: 'button',
        className: 'account-menu-item',
        'data-testid': 'account-menu-change-password',
        text: t('ui.nav.accountPassword'),
        onClick: () => {
          closeMenu(false);
          onNavigate('/account/password');
        },
      }),
      canAccessAiTools(user, state.meta)
        ? el('button', {
            type: 'button',
            className: 'account-menu-item',
            'data-testid': 'account-menu-ai-tools',
            text: t('ui.nav.aiTools'),
            onClick: () => {
              closeMenu(false);
              onNavigate('/account/ai-tools');
            },
          })
        : null,
      el('button', {
        type: 'button',
        className: 'account-menu-item account-menu-item-danger',
        'data-testid': 'btn-sign-out',
        text: t('ui.header.signOut'),
        onClick: () => {
          closeMenu(false);
          onSignOut();
        },
      }),
    ]),
  ]);

  const onOutsideClick = (event) => {
    if (!wrap.isConnected) {
      document.removeEventListener('click', onOutsideClick);
      return;
    }
    if (open && !wrap.contains(event.target)) {
      closeMenu(false);
    }
  };

  const onDocKey = (event) => {
    if (!wrap.isConnected) {
      document.removeEventListener('keydown', onDocKey);
      return;
    }
    if (open && event.key === 'Escape') {
      event.preventDefault();
      event.stopPropagation();
      closeMenu(true);
    }
  };

  const openMenu = () => {
    if (open) return;
    open = true;
    panel.hidden = false;
    trigger.setAttribute('aria-expanded', 'true');
    document.addEventListener('click', onOutsideClick);
    document.addEventListener('keydown', onDocKey);
  };

  const closeMenu = (returnFocus = false) => {
    if (!open) return;
    open = false;
    panel.hidden = true;
    trigger.setAttribute('aria-expanded', 'false');
    document.removeEventListener('click', onOutsideClick);
    document.removeEventListener('keydown', onDocKey);
    if (returnFocus) trigger.focus();
  };

  trigger.addEventListener('click', (event) => {
    event.stopPropagation();
    if (open) closeMenu(false);
    else openMenu();
  });

  trigger.addEventListener('keydown', (event) => {
    if (event.key === 'ArrowDown') {
      event.preventDefault();
      openMenu();
      langSelect.focus();
    }
  });

  wrap.appendChild(trigger);
  wrap.appendChild(panel);
  return wrap;
}

export function renderHeader({ state, route, onNavigate, onChangeLocale, onSignOut, onToggleNav, headerExtra = null }) {
  const ctx = state.context ?? { instance: '—', env: '' };
  const apps = state.meta?.apps ?? [];
  const brandTitle = state.meta?.branding?.title || state.setup?.branding?.title || t('ui.brand.name');

  const isSmallScreen = typeof window !== 'undefined' && window.innerWidth <= 900;
  const navExpanded = isSmallScreen ? Boolean(state.mobileDrawerOpen) : !state.sidebarCollapsed;

  return el('header', { className: 'shell-header', 'data-testid': 'shell-header' }, [
    el('div', { className: 'header-left' }, [
      el('button', {
        type: 'button',
        className: 'btn btn-quiet btn-sm header-nav-toggle',
        'aria-label': t('ui.a11y.toggleSidebar'),
        'aria-expanded': String(navExpanded),
        'data-testid': 'nav-toggle',
        text: '☰',
        onClick: onToggleNav,
      }),
      el('a', {
        href: '/',
        className: 'brand-link',
        'data-nav': 'true',
      }, [
        el('img', {
          src: '/ui/assets/logo.png',
          className: 'brand-logo',
          alt: '',
          width: '26',
          height: '26',
          'data-testid': 'brand-logo',
        }),
        el('span', { className: 'brand-title', text: brandTitle }),
      ]),
      el('span', { className: 'header-sep', 'aria-hidden': 'true', text: '/' }),
      el('span', {
        className: 'instance-name',
        'data-testid': 'header-instance',
        title: `${t('ui.header.instance')}: ${ctx.instance}`,
        text: ctx.instance || '—',
      }),
      el('span', {
        className: envBadgeClass(ctx.env),
        'data-testid': 'header-env-badge',
        'aria-label': `${t('ui.header.environment')}: ${ctx.env || t('ui.common.unknown')}`,
        text: ctx.env || t('ui.common.unknown'),
      }),
    ]),
    el('div', { className: 'header-right' }, [
      headerExtra,
      buildAppSwitcher({ apps, route, onNavigate }),
      buildAccountMenu({ state, onNavigate, onChangeLocale, onSignOut }),
    ]),
  ]);
}

// Which menu groups a person has closed, per account and app. The copy in memory keeps the
// menu working when the browser blocks or fills up its storage.
const closedGroupMemory = new Map();
let lastSidebarPlace = null;
let navGroupSeq = 0;

function browserStorage() {
  try {
    return globalThis.localStorage ?? null;
  } catch {
    return null;
  }
}

export function menuGroupState(userId, appName, storage = browserStorage()) {
  const key = `formalys.nav.closed.${userId}.${appName}`;
  let closed = closedGroupMemory.get(key);
  if (!closed) {
    closed = new Set();
    try {
      const saved = JSON.parse(storage?.getItem(key) ?? '[]');
      if (Array.isArray(saved)) closed = new Set(saved.filter((v) => typeof v === 'string'));
    } catch {
      /* unreadable or broken: every group starts open */
    }
    closedGroupMemory.set(key, closed);
  }
  return {
    isClosed: (group) => closed.has(group),
    setClosed(group, value) {
      if (value === closed.has(group)) return;
      if (value) closed.add(group);
      else closed.delete(group);
      try {
        storage?.setItem(key, JSON.stringify([...closed]));
      } catch {
        /* blocked or full: remembered until the page is closed */
      }
    },
  };
}

/** A header button that opens and closes `list`. A group with the active page is opened on arrival. */
function renderMenuGroup(tag, label, groupKey, list, { groups, navigated }, hasActive) {
  if (hasActive && navigated) groups.setClosed(groupKey, false);
  const open = !groups.isClosed(groupKey);
  navGroupSeq += 1;
  list.setAttribute('id', `nav-group-${navGroupSeq}`);
  list.hidden = !open;
  const toggle = el('button', {
    type: 'button',
    className: 'nav-group-label nav-group-toggle',
    'aria-expanded': String(open),
    'aria-controls': `nav-group-${navGroupSeq}`,
    onClick: () => {
      const close = !list.hidden;
      list.hidden = close;
      toggle.setAttribute('aria-expanded', String(!close));
      groups.setClosed(groupKey, close);
    },
  }, [
    el('span', { className: 'nav-chevron', 'aria-hidden': 'true' }),
    el('span', { text: label }),
  ]);
  return el(tag, { className: 'nav-group' }, [toggle, list]);
}

/** The list for `items`, or null when this person may see none of them. */
function renderMenuItems(items, appName, menuName, context, parentKey) {
  const { currentPath, favSet, showFavorites = false, onItemOpen, onToggleFavorite } = context;
  const ul = el('ul', { className: 'nav-list' });
  let shown = 0;
  let hasActive = false;
  for (const [index, item] of (items || []).entries()) {
    if (!isMenuItemVisible(item)) continue;
    if (Array.isArray(item.items) && item.items.length > 0) {
      const groupKey = `${parentKey}/${item.id || item.label || index}`;
      // Favorite stars belong to the first level only.
      const child = renderMenuItems(item.items, appName, menuName, { ...context, showFavorites: false }, groupKey);
      if (!child) continue;
      child.list.className = 'nav-sublist';
      hasActive = hasActive || child.hasActive;
      shown += 1;
      ul.appendChild(item.label
        ? renderMenuGroup('li', item.label, groupKey, child.list, context, child.hasActive)
        : el('li', { className: 'nav-group' }, [child.list]));
      continue;
    }
    const href = resolveMenuItemTarget(item, appName);
    if (!href) continue;
    const itemId = item.id || href;
    const favKey = `${menuName}\0${itemId}`;
    const isFav = favSet.has(favKey);
    const isActive = currentPath === href || currentPath.startsWith(`${href}/`);
    hasActive = hasActive || isActive;
    shown += 1;
    const link = el('a', {
      href,
      className: isActive ? 'nav-link active' : 'nav-link',
      'aria-current': isActive ? 'page' : null,
      'data-nav': 'true',
      text: item.label || item.form || item.action || href,
      onClick: () => onItemOpen?.({ app: appName, menuName, itemId }),
    });
    const favBtn = showFavorites && item.id
      ? el('button', {
          type: 'button',
          className: 'nav-fav-btn',
          'aria-pressed': String(isFav),
          'aria-label': `${t('ui.a11y.toggleFavorite')}: ${item.label || itemId}`,
          text: isFav ? '★' : '☆',
          onClick: (event) => {
            event.preventDefault();
            event.stopPropagation();
            onToggleFavorite?.({ app: appName, menuName, itemId, favorite: !isFav });
          },
        })
      : null;
    ul.appendChild(el('li', { className: 'nav-item-row' }, [link, favBtn]));
  }
  return shown > 0 ? { list: ul, hasActive } : null;
}

export function renderSidebar({ state, route, onItemOpen, onToggleFavorite }) {
  const user = state.user;
  const ctx = state.context ?? {};
  const apps = state.meta?.apps ?? [];
  const activeAppName = route.params?.app || null;
  const activeApp = activeAppName ? apps.find((a) => a.name === activeAppName) : null;
  // A redraw of the same page leaves a group that was just closed alone.
  const place = `${user?.id}\0${route.path}`;
  const navigated = place !== lastSidebarPlace;
  lastSidebarPlace = place;

  const classes = ['shell-sidebar'];
  if (state.sidebarCollapsed) classes.push('collapsed');
  if (state.mobileDrawerOpen) classes.push('drawer-open');

  const nav = el('nav', {
    className: classes.join(' '),
    'aria-label': t('ui.a11y.mainNav'),
    'data-testid': 'shell-sidebar',
  });

  // Top-level areas (My account & Change password live in the account menu, not here)
  const areasList = el('ul', { className: 'nav-list' }, [
    el('li', null, el('a', {
      href: '/',
      className: route.area === 'home' ? 'nav-link active' : 'nav-link',
      'aria-current': route.area === 'home' ? 'page' : null,
      'data-nav': 'true',
      text: t('ui.nav.home'),
    })),
    canViewDesigner(user, state.meta)
      ? el('li', null, el('a', {
          href: '/designer',
          className: route.area === 'designer' ? 'nav-link active' : 'nav-link',
          'aria-current': route.area === 'designer' ? 'page' : null,
          'data-nav': 'true',
          text: t('ui.nav.designer'),
        }))
      : null,
    canAccessSettings(user, state.meta)
      ? el('li', null, el('a', {
          href: '/settings/users',
          className: route.area === 'settings' && !['account', 'account-password', 'account-ai-tools'].includes(route.name) ? 'nav-link active' : 'nav-link',
          'aria-current': route.area === 'settings' && !['account', 'account-password', 'account-ai-tools'].includes(route.name) ? 'page' : null,
          'data-nav': 'true',
          text: t('ui.nav.settings'),
        }))
      : null,
  ]);

  nav.appendChild(el('div', { className: 'sidebar-section' }, [
    el('h2', { className: 'sidebar-heading', text: t('ui.header.areasGroup') }),
    areasList,
  ]));

  // Active application menu metadata + favorites + recent
  if (activeApp) {
    const favSet = new Set(
      (state.navPrefs?.favorites ?? []).map((f) => `${f.menuName}\0${f.itemId}`),
    );
    const leaves = flattenMenuLeaves(activeApp);
    const leafMap = new Map(leaves.map((l) => [`${l.menuName}\0${l.itemId}`, l]));

    const appSection = el('div', {
      className: 'sidebar-section',
      'data-testid': 'app-nav-section',
    }, [
      el('h2', { className: 'sidebar-heading', text: activeApp.label || activeApp.name }),
    ]);

    if (!activeApp.menus || activeApp.menus.length === 0) {
      appSection.appendChild(el('p', { className: 'nav-empty', text: t('ui.nav.noMenus') }));
    } else {
      const context = {
        currentPath: route.path,
        favSet,
        showFavorites: state.navPrefsAvailable === true,
        onItemOpen,
        onToggleFavorite,
        groups: menuGroupState(user?.id, activeApp.name),
        navigated,
      };
      let shown = 0;
      for (const menu of activeApp.menus) {
        const rendered = renderMenuItems(menu.items, activeApp.name, menu.name, context, menu.name);
        if (!rendered) continue;
        shown += 1;
        appSection.appendChild(menu.label
          ? renderMenuGroup('div', menu.label, menu.name, rendered.list, context, rendered.hasActive)
          : rendered.list);
      }
      if (shown === 0) {
        appSection.appendChild(el('p', { className: 'nav-empty', text: t('ui.nav.noMenus') }));
      }
    }
    nav.appendChild(appSection);

    // Favorites and recent items only render once the server route answers
    if (state.navPrefsAvailable === true) {
      const appFavs = (state.navPrefs?.favorites ?? [])
        .map((f) => leafMap.get(`${f.menuName}\0${f.itemId}`))
        .filter(Boolean);
      if (appFavs.length > 0) {
        nav.appendChild(el('div', { className: 'sidebar-section' }, [
          el('h2', { className: 'sidebar-heading', text: t('ui.nav.favorites') }),
          el('ul', { className: 'nav-list' }, appFavs.map((leaf) =>
            el('li', null, el('a', {
              href: leaf.href,
              className: route.path === leaf.href ? 'nav-link active' : 'nav-link',
              'data-nav': 'true',
              text: leaf.label,
              onClick: () => onItemOpen?.({ app: activeApp.name, menuName: leaf.menuName, itemId: leaf.itemId }),
            })),
          )),
        ]));
      }

      const appRecent = (state.navPrefs?.recent ?? [])
        .map((r) => leafMap.get(`${r.menuName}\0${r.itemId}`))
        .filter(Boolean)
        .slice(0, 6);
      nav.appendChild(el('div', { className: 'sidebar-section' }, [
        el('h2', { className: 'sidebar-heading', text: t('ui.nav.recent') }),
        appRecent.length
          ? el('ul', { className: 'nav-list' }, appRecent.map((leaf) =>
              el('li', null, el('a', {
                href: leaf.href,
                className: route.path === leaf.href ? 'nav-link active' : 'nav-link',
                'data-nav': 'true',
                text: leaf.label,
              })),
            ))
          : el('p', { className: 'nav-empty', text: t('ui.nav.recentEmpty') }),
      ]));
    }
  } else if (apps.length > 0) {
    // Quick app links in sidebar when on Home or Settings
    nav.appendChild(el('div', { className: 'sidebar-section' }, [
      el('h2', { className: 'sidebar-heading', text: t('ui.header.appsGroup') }),
      el('ul', { className: 'nav-list' }, apps.map((app) => {
        const firstForm = firstAccessibleFormInApp(app);
        const href = firstForm
          ? `/app/${encodeURIComponent(app.name)}/form/${encodeURIComponent(firstForm)}`
          : `/app/${encodeURIComponent(app.name)}`;
        return el('li', null, el('a', {
          href,
          className: 'nav-link',
          'data-nav': 'true',
          text: app.label || app.name,
        }));
      })),
    ]));
  }

  return nav;
}

export function renderBreadcrumbs(route, state) {
  const crumbs = buildBreadcrumbs(route, state);
  return el('nav', {
    className: 'breadcrumb-bar',
    'aria-label': t('ui.a11y.breadcrumb'),
    'data-testid': 'breadcrumbs',
  }, [
    el('ol', { className: 'breadcrumb-list' }, crumbs.map((crumb, index) =>
      el('li', { className: 'breadcrumb-item' }, [
        index > 0 ? el('span', { 'aria-hidden': 'true', text: '/' }) : null,
        crumb.href
          ? el('a', { href: crumb.href, 'data-nav': 'true', text: crumb.label })
          : el('span', { className: 'breadcrumb-current', 'aria-current': 'page', text: crumb.label }),
      ]),
    )),
  ]);
}
