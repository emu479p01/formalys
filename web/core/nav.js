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
  const walk = (menuName, items, trail) => {
    for (const item of items || []) {
      if (!isMenuItemVisible(item)) continue;
      if (Array.isArray(item.items) && item.items.length > 0) {
        walk(menuName, item.items, item.label ? [...trail, item.label] : trail);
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
        group: trail.join(' / '),
      });
    }
  };
  for (const menu of app.menus) {
    walk(menu.name, menu.items, menu.label ? [menu.label] : []);
  }
  return leaves;
}

/** "Find a page": the visible pages of an app whose name or group name holds `query`. */
export function searchMenuPages(app, query) {
  const needle = String(query || '').trim().toLocaleLowerCase();
  if (!needle) return [];
  return flattenMenuLeaves(app).filter((leaf) => (
    `${leaf.label}\n${leaf.group}`.toLocaleLowerCase().includes(needle)
  ));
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
  const entry = SETTINGS_SECTIONS.find((s) => s.id === section);
  if (!entry || entry.masterAdminOnly) return false;
  const secAdmin = Boolean(user?.capabilities?.securityAdmin || meta?.capabilities?.securityAdmin);
  const maint = Boolean(user?.capabilities?.maintenance || meta?.capabilities?.maintenance);
  if (section === 'updates' || section === 'instance') return maint || secAdmin;
  return secAdmin;
}

/** Every section of System settings, in the order the tabs and the menu panel show them. */
export const SETTINGS_SECTIONS = [
  { id: 'users', labelKey: 'ui.settings.tabUsers' },
  { id: 'invites', labelKey: 'ui.settings.tabInvites' },
  { id: 'roles', labelKey: 'ui.settings.tabRoles' },
  { id: 'sign-in', labelKey: 'ui.settings.tabSignIn', masterAdminOnly: true },
  { id: 'mail', labelKey: 'ui.settings.tabMail', masterAdminOnly: true },
  { id: 'data', labelKey: 'ui.settings.tabData', masterAdminOnly: true },
  { id: 'applications', labelKey: 'ui.settings.tabApplications' },
  { id: 'instance', labelKey: 'ui.settings.tabInstance' },
  { id: 'backups', labelKey: 'ui.settings.tabBackups', masterAdminOnly: true },
  { id: 'view-tokens', labelKey: 'ui.settings.tabViewTokens', masterAdminOnly: true },
  { id: 'function-tokens', labelKey: 'ui.settings.tabFunctionTokens', masterAdminOnly: true },
  { id: 'updates', labelKey: 'ui.settings.tabUpdates' },
  { id: 'ai', labelKey: 'ui.settings.tabAi', masterAdminOnly: true },
  { id: 'ai-data', labelKey: 'ui.settings.tabAiData', masterAdminOnly: true },
].map((section) => ({ ...section, href: `/settings/${section.id}` }));

/** Where the links to System settings lead: the first section this person may open. */
function settingsHome(user, meta) {
  return visibleSettingsSections(user, meta)[0]?.href ?? '/settings/users';
}

/** The sections this person may open. */
export function visibleSettingsSections(user, meta) {
  return SETTINGS_SECTIONS.filter((section) => canAccessSettingsSection(user, meta, section.id));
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
    crumbs.push({ label: t('ui.nav.settings'), href: settingsHome(state.user, state.meta) });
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
      'function-tokens': 'ui.settings.tabFunctionTokens',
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

  const navExpanded = Boolean(state.mobileDrawerOpen);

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

// Line icons, drawn on a 24px grid. The first ten are the names an app's metadata may use.
const ICON_PATHS = {
  app: 'M5 5h14v14H5z',
  grid: 'M4 4h7v7H4zM13 4h7v7h-7zM4 13h7v7H4zM13 13h7v7h-7z',
  users: 'M9 11a3.5 3.5 0 1 0 0-7 3.5 3.5 0 0 0 0 7zM3 20c0-3.3 2.7-6 6-6s6 2.700 6 6M16 4.5a3.5 3.5 0 0 1 0 6.500M18 14.500c1.8.9 3 2.8 3 5.500',
  settings: 'M12 15a3 3 0 1 0 0-6 3 3 0 0 0 0 6zM12 3v3M12 18v3M3 12h3M18 12h3M5.600 5.600l2.100 2.100M16.300 16.300l2.100 2.100M5.600 18.400l2.100-2.100M16.300 7.700l2.100-2.100',
  database: 'M4 6c0-1.7 3.600-3 8-3s8 1.300 8 3-3.600 3-8 3-8-1.300-8-3zM4 6v12c0 1.700 3.600 3 8 3s8-1.300 8-3V6M4 12c0 1.700 3.600 3 8 3s8-1.300 8-3',
  table: 'M4 5h16v14H4zM4 10h16M10 10v9',
  chart: 'M4 4v16h16M8 16v-4M12 16V8M16 16v-6',
  shield: 'M12 3l8 3v5c0 5-3.400 8.500-8 10-4.600-1.500-8-5-8-10V6z',
  wrench: 'M14.500 6a4 4 0 0 0 5 5l-9 9-3-3 9-9M14.500 6a4 4 0 0 1 4-2l-2.500 2.500',
  file: 'M6 3h8l4 4v14H6zM14 3v4h4M9 12h6M9 16h6',
  home: 'M4 11l8-7 8 7M6 10v10h12V10M10 20v-6h4v6',
  designer: 'M4 20l1-4L16 5l3 3L8 19zM14 7l3 3M13 20h7',
  system: 'M4 7h9M17 7h3M4 17h3M11 17h9M15 4.500v5M9 14.500v5',
  panel: 'M4 5h16v14H4zM10 5v14',
};

export function svgIcon(name, className = 'icon') {
  const ns = 'http://www.w3.org/2000/svg';
  const svg = document.createElementNS(ns, 'svg');
  svg.setAttribute('viewBox', '0 0 24 24');
  svg.setAttribute('class', className);
  svg.setAttribute('aria-hidden', 'true');
  svg.setAttribute('focusable', 'false');
  const path = document.createElementNS(ns, 'path');
  path.setAttribute('d', ICON_PATHS[name] || ICON_PATHS.app);
  svg.appendChild(path);
  return svg;
}

/** The first `count` letters of `text` as a reader sees them: Thai vowels stay with their consonant. */
function firstLetters(text, count) {
  const segmenter = globalThis.Intl?.Segmenter ? new Intl.Segmenter() : null;
  const letters = segmenter ? Array.from(segmenter.segment(text), (part) => part.segment) : Array.from(text);
  return letters.slice(0, count).join('');
}

/** An app's mark: the icon its metadata names, or two letters of its label. */
export function appMark(app) {
  const icon = app?.icon;
  // `app` is the default icon, the same for every app that did not choose one.
  if (icon && icon !== 'app' && Object.hasOwn(ICON_PATHS, icon)) return svgIcon(icon);
  return el('span', {
    className: 'rail-monogram',
    'aria-hidden': 'true',
    text: firstLetters(String(app?.label || app?.name || '?'), 2),
  });
}

function browserStorage() {
  try {
    return globalThis.localStorage ?? null;
  } catch {
    return null;
  }
}

// The copy in memory keeps the menu working when the browser blocks or fills up its storage.
const storedMemory = new Map();

/** A JSON value under `key`, read once and then kept in memory. */
function storedValue(key, storage, parse) {
  if (!storedMemory.has(key)) {
    let value;
    try {
      value = JSON.parse(storage?.getItem(key) ?? 'null');
    } catch {
      value = null;
    }
    storedMemory.set(key, parse(value));
  }
  return {
    get: () => storedMemory.get(key),
    set(value, saved = value) {
      storedMemory.set(key, value);
      try {
        storage?.setItem(key, JSON.stringify(saved));
      } catch {
        /* blocked or full: remembered until the page is closed */
      }
    },
  };
}

const names = (value) => new Set(Array.isArray(value) ? value.filter((v) => typeof v === 'string') : []);

/** Which menu groups a person has closed or opened, per account and app. */
export function menuGroupState(userId, appName, storage = browserStorage()) {
  const closed = storedValue(`formalys.nav.closed.${userId}.${appName}`, storage, names);
  const opened = storedValue(`formalys.nav.opened.${userId}.${appName}`, storage, names);
  const put = (store, group, present) => {
    const set = store.get();
    if (set.has(group) === present) return;
    if (present) set.add(group);
    else set.delete(group);
    store.set(set, [...set]);
  };
  return {
    isClosed: (group) => closed.get().has(group),
    isOpen: (group, fallback) => !closed.get().has(group) && (opened.get().has(group) || fallback),
    setClosed(group, value) {
      put(closed, group, value);
      put(opened, group, !value);
    },
    /** Forgets that a group was closed, without recording that the person opened it. */
    reveal: (group) => put(closed, group, false),
  };
}

/** Whether the person keeps the menu panel open on a wide screen: true, false or never said. */
export function panelPreference(userId, storage = browserStorage()) {
  const value = storedValue(`formalys.nav.panel.${userId}`, storage, (v) => (typeof v === 'boolean' ? v : null));
  return { get: value.get, set: (open) => value.set(Boolean(open)) };
}

/** An app with more visible pages than this starts with its groups closed. */
const OPEN_MENU_LIMIT = 12;

let lastSidebarPlace = null;
let navGroupSeq = 0;

/** A header button that opens and closes `list`. A group with the active page is opened on arrival. */
function renderMenuGroup(tag, label, groupKey, list, context, hasActive) {
  const { groups, navigated, startOpen, controls } = context;
  if (hasActive && navigated) groups.reveal(groupKey);
  const open = groups.isOpen(groupKey, startOpen || hasActive);
  navGroupSeq += 1;
  list.setAttribute('id', `nav-group-${navGroupSeq}`);
  list.hidden = !open;
  const toggle = el('button', {
    type: 'button',
    className: 'nav-group-label nav-group-toggle',
    'aria-expanded': String(open),
    'aria-controls': `nav-group-${navGroupSeq}`,
    'data-focus-key': `group:${groupKey}`,
    onClick: () => set(list.hidden),
  }, [
    el('span', { className: 'nav-chevron', 'aria-hidden': 'true' }),
    el('span', { className: 'nav-group-name', text: label }),
  ]);
  const set = (next) => {
    list.hidden = !next;
    toggle.setAttribute('aria-expanded', String(next));
    groups.setClosed(groupKey, !next);
  };
  controls.push(set);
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
      'data-focus-key': `page:${favKey}`,
      text: item.label || item.form || item.action || href,
      onClick: () => onItemOpen?.({ app: appName, menuName, itemId, href }),
    });
    const favBtn = showFavorites && item.id
      ? el('button', {
          type: 'button',
          className: 'nav-fav-btn',
          'aria-pressed': String(isFav),
          'aria-label': `${t('ui.a11y.toggleFavorite')}: ${item.label || itemId}`,
          'data-focus-key': `star:${favKey}`,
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

/** A link of the panel that is not a menu entry: it is marked, never announced as the current page. */
function pageLink(leaf, { route, onItemOpen }, kind) {
  return el('a', {
    href: leaf.href,
    className: route.path === leaf.href ? 'nav-link is-here' : 'nav-link',
    'data-nav': 'true',
    'data-focus-key': `${kind}:${leaf.menuName}\0${leaf.itemId}`,
    text: leaf.label,
    onClick: () => onItemOpen?.({ app: leaf.app, menuName: leaf.menuName, itemId: leaf.itemId, href: leaf.href }),
  });
}

function panelSection(testId, label, links, empty = null) {
  return el('div', { className: 'sidebar-section', 'data-testid': testId }, [
    el('h3', { className: 'sidebar-heading', text: label }),
    links.length
      ? el('ul', { className: 'nav-list' }, links.map((link) => el('li', null, link)))
      : el('p', { className: 'nav-empty', text: empty }),
  ]);
}

/** Favourites, Recent and the menu of one app. */
function appSections(app, args) {
  const { state, route, onItemOpen, onToggleFavorite, navigated } = args;
  const favorites = state.navPrefs?.favorites ?? [];
  const leaves = flattenMenuLeaves(app);
  const leafMap = new Map(leaves.map((l) => [`${l.menuName}\0${l.itemId}`, l]));
  const known = (list) => (list ?? []).map((e) => leafMap.get(`${e.menuName}\0${e.itemId}`)).filter(Boolean);
  const sections = [];

  // Favorites and recent items only render once the server route answers
  if (state.navPrefsAvailable === true) {
    const favs = known(favorites);
    if (favs.length > 0) {
      sections.push(panelSection('nav-favorites', t('ui.nav.favorites'), favs.map((l) => pageLink(l, args, 'fav'))));
    }
    const recent = known(state.navPrefs?.recent).filter((l) => l.href !== route.path).slice(0, 6);
    sections.push(panelSection(
      'nav-recent', t('ui.nav.recent'), recent.map((l) => pageLink(l, args, 'recent')), t('ui.nav.recentEmpty'),
    ));
  }

  const controls = [];
  const context = {
    currentPath: route.path,
    favSet: new Set(favorites.map((f) => `${f.menuName}\0${f.itemId}`)),
    showFavorites: state.navPrefsAvailable === true,
    onItemOpen,
    onToggleFavorite,
    groups: menuGroupState(state.user?.id, app.name),
    startOpen: leaves.length <= OPEN_MENU_LIMIT,
    navigated,
    controls,
  };
  const tree = [];
  for (const menu of app.menus ?? []) {
    const rendered = renderMenuItems(menu.items, app.name, menu.name, context, menu.name);
    if (!rendered) continue;
    tree.push(menu.label
      ? renderMenuGroup('div', menu.label, menu.name, rendered.list, context, rendered.hasActive)
      : rendered.list);
  }
  const all = (open) => () => controls.forEach((set) => set(open));
  const action = (testId, key, open) => el('button', {
    type: 'button',
    className: 'nav-mini-btn',
    'data-testid': testId,
    'data-focus-key': testId,
    text: t(key),
    onClick: all(open),
  });
  sections.push(el('div', { className: 'sidebar-section', 'data-testid': 'app-nav-section' }, [
    el('div', { className: 'nav-section-head' }, [
      el('h3', { className: 'sidebar-heading', text: t('ui.nav.menu') }),
      controls.length
        ? el('div', { className: 'nav-tree-controls' }, [
          action('nav-expand-all', 'ui.nav.expandAll', true),
          action('nav-collapse-all', 'ui.nav.collapseAll', false),
        ])
        : null,
    ]),
    tree.length ? tree : el('p', { className: 'nav-empty', text: t('ui.nav.noMenus') }),
  ]));
  return sections;
}

/** "Find a page": a field over the current app's menu with a result list run by the keyboard. */
function pageSearch(app, args, body, sections) {
  const view = args.view;
  let active = 0;
  let results = [];
  const input = el('input', {
    type: 'search',
    className: 'input nav-search',
    placeholder: t('ui.nav.findPage'),
    'aria-label': t('ui.nav.findPage'),
    role: 'combobox',
    'aria-autocomplete': 'list',
    'aria-expanded': 'false',
    autocomplete: 'off',
    'data-testid': 'nav-find-page',
    'data-focus-key': 'find',
  });
  input.value = view.query || '';

  const mark = () => {
    results.forEach((node, i) => {
      node.classList?.toggle('is-active', i === active);
      node.setAttribute('aria-selected', String(i === active));
    });
    if (results[active]) {
      input.setAttribute('aria-activedescendant', results[active].id);
      results[active].scrollIntoView?.({ block: 'nearest' });
    } else {
      input.removeAttribute('aria-activedescendant');
    }
  };

  const draw = () => {
    const query = input.value.trim();
    view.query = input.value;
    active = 0;
    results = [];
    input.setAttribute('aria-expanded', String(Boolean(query)));
    if (query) input.setAttribute('aria-controls', 'nav-search-results');
    else input.removeAttribute('aria-controls');
    clearNode(body);
    if (!query) {
      for (const section of sections()) body.appendChild(section);
      input.removeAttribute('aria-activedescendant');
      return;
    }
    const found = searchMenuPages(app, query);
    results = found.map((leaf, i) => el('a', {
      href: leaf.href,
      id: `nav-result-${i}`,
      className: 'nav-search-item',
      role: 'option',
      tabindex: '-1',
      'data-nav': 'true',
      onClick: () => args.onItemOpen?.({ app: leaf.app, menuName: leaf.menuName, itemId: leaf.itemId, href: leaf.href }),
    }, [
      el('span', { className: 'nav-search-label', text: leaf.label }),
      leaf.group ? el('span', { className: 'nav-search-group', text: leaf.group }) : null,
    ]));
    body.appendChild(el('div', {
      id: 'nav-search-results',
      className: 'nav-search-list',
      role: 'listbox',
      'aria-label': t('ui.nav.findPage'),
      'data-testid': 'nav-search-results',
    }, results));
    if (!results.length) {
      body.appendChild(el('p', {
        className: 'nav-empty', role: 'status', 'data-testid': 'nav-search-empty', text: t('ui.nav.noPageFound'),
      }));
    }
    mark();
  };

  input.addEventListener('input', draw);
  input.addEventListener('keydown', (event) => {
    if ((event.key === 'ArrowDown' || event.key === 'ArrowUp') && results.length) {
      event.preventDefault();
      active = (active + (event.key === 'ArrowDown' ? 1 : results.length - 1)) % results.length;
      mark();
    } else if (event.key === 'Enter' && results[active]) {
      event.preventDefault();
      results[active].click();
    } else if (event.key === 'Escape' && input.value) {
      // The first Escape empties the field; the next one closes what holds it.
      event.preventDefault();
      event.stopPropagation();
      input.value = '';
      draw();
    }
  });
  draw();
  return el('div', { className: 'nav-search-wrap' }, [input]);
}

/** The panel beside the rail: an app's menu, the settings sections or the list of apps. */
function renderPanel(args) {
  const { state, route, view } = args;
  const apps = state.meta?.apps ?? [];
  const appName = view.app || route.params?.app || null;
  const app = appName ? apps.find((a) => a.name === appName) : null;
  const inSettings = !view.app && isSystemSettings(route);
  const title = app
    ? app.label || app.name
    : t(inSettings ? 'ui.nav.settings' : 'ui.header.appsGroup');
  const body = el('div', { className: 'nav-panel-scroll', 'data-testid': 'nav-panel-scroll' });
  let search = null;

  if (app) {
    let first = true;
    search = pageSearch(app, args, body, () => {
      // Arrival opens the group of the current page once, not again after a search.
      const sections = appSections(app, { ...args, navigated: first && args.navigated });
      first = false;
      return sections;
    });
  } else {
    const links = inSettings
      ? visibleSettingsSections(state.user, state.meta).map((section) => el('a', {
        href: section.href,
        className: route.params?.section === section.id ? 'nav-link active' : 'nav-link',
        'aria-current': route.params?.section === section.id ? 'page' : null,
        'data-nav': 'true',
        'data-testid': `settings-nav-${section.id}`,
        text: t(section.labelKey),
      }))
      : apps.map((entry) => el('a', {
        href: appHrefForRoute(entry, { area: 'work' }),
        className: 'nav-link',
        'data-nav': 'true',
        text: entry.label || entry.name,
      }));
    body.appendChild(el('ul', { className: 'nav-list' }, links.map((link) => el('li', null, link))));
  }

  return el('div', {
    className: 'nav-panel',
    id: 'nav-panel',
    'data-testid': 'nav-panel',
    'data-menu': appName || (inSettings ? ':settings' : ':apps'),
  }, [
    el('div', { className: 'nav-panel-head' }, [el('h2', { className: 'nav-panel-title', text: title })]),
    search,
    body,
  ]);
}

function isSystemSettings(route) {
  return route.area === 'settings' && !['account', 'account-password', 'account-ai-tools'].includes(route.name);
}

function railLink({ href, testId, icon, label, current }) {
  return el('a', {
    href,
    className: current ? 'rail-btn is-active' : 'rail-btn',
    'aria-current': current ? 'page' : null,
    'data-nav': 'true',
    'data-testid': testId,
    title: label,
  }, [svgIcon(icon), el('span', { className: 'rail-label', text: label })]);
}

/**
 * How the rail shows an app. `active` is the place the person is in. In the Designer that is never
 * an app: the one whose menu was opened there is only marked quietly, as `open`.
 */
export function railAppState(route, view, name) {
  if (route.area === 'designer') {
    const open = view.app === name;
    return { active: false, open, pressed: open };
  }
  const active = (view.app || route.params?.app) === name;
  return { active, open: false, pressed: active };
}

/**
 * The navigation: a rail with Home and one button per app, and a panel with the menu of one of
 * them. Below the drawer width the same elements form the drawer.
 * `view` holds what the person looks at without going anywhere: `app` and the search `query`.
 */
export function renderSidebar({
  state, route, view = { app: null, query: '' }, onItemOpen, onToggleFavorite, onBrowseApp, onClose,
}) {
  const user = state.user;
  const apps = state.meta?.apps ?? [];
  // A redraw of the same page leaves a group that was just closed alone.
  const place = `${user?.id}\0${route.path}`;
  const navigated = place !== lastSidebarPlace;
  lastSidebarPlace = place;

  const rail = el('div', { className: 'nav-rail', 'data-testid': 'nav-rail' }, [
    el('div', { className: 'rail-apps' }, [
      railLink({ href: '/', testId: 'rail-home', icon: 'home', label: t('ui.nav.home'), current: route.area === 'home' }),
      el('span', { className: 'rail-divider', 'aria-hidden': 'true' }),
      apps.map((app) => {
        const label = app.label || app.name;
        const { active, open, pressed } = railAppState(route, view, app.name);
        return el('button', {
          type: 'button',
          className: `rail-btn rail-app${active ? ' is-active' : ''}${open ? ' is-open' : ''}`,
          'aria-pressed': String(pressed),
          'data-testid': `rail-app-${app.name}`,
          'data-app': app.name,
          title: label,
          onClick: () => onBrowseApp?.(app.name),
        }, [appMark(app), el('span', { className: 'rail-label', text: label })]);
      }),
    ]),
    el('div', { className: 'rail-foot' }, [
      canViewDesigner(user, state.meta)
        ? railLink({ href: '/designer', testId: 'rail-designer', icon: 'designer', label: t('ui.nav.designer'), current: route.area === 'designer' })
        : null,
      canAccessSettings(user, state.meta)
        ? railLink({ href: settingsHome(user, state.meta), testId: 'rail-settings', icon: 'system', label: t('ui.nav.settings'), current: isSystemSettings(route) })
        : null,
    ]),
  ]);

  return el('nav', {
    className: 'shell-sidebar',
    'aria-label': t('ui.a11y.mainNav'),
    'data-testid': 'shell-sidebar',
  }, [
    el('button', {
      type: 'button',
      className: 'btn drawer-close',
      'aria-label': t('ui.a11y.closeMenu'),
      'data-testid': 'nav-close',
      text: '×',
      onClick: () => onClose?.(),
    }),
    rail,
    renderPanel({ state, route, view, navigated, onItemOpen, onToggleFavorite }),
  ]);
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
