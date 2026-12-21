/**
 * Shell header, app switcher, navigation from menu metadata, recent/favorites, and breadcrumbs.
 */

import { el, envBadgeClass } from './dom.js';
import { t, getLocale, localeDisplayName, supportedLocales } from './i18n.js';

export function isMenuItemVisible(item) {
  if (!item || typeof item !== 'object') return false;
  if (item.visible !== undefined) return Boolean(item.visible);
  return item.hidden !== true;
}

export function resolveMenuItemTarget(item, appName) {
  if (item.route) return item.route;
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

export function canAccessDesigner(user, meta, env) {
  const devEnv = String(env || '').toUpperCase() === 'DEV';
  const hasCap = Boolean(
    user?.isMasterAdmin ||
    user?.capabilities?.designer ||
    meta?.capabilities?.designer,
  );
  return devEnv && hasCap;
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
      const appLabel = appObj?.label || appName;
      crumbs.push({ label: appLabel, href: `/app/${encodeURIComponent(appName)}` });
    }
    if (route.params.form) {
      const formObj = (state.meta?.forms ?? []).find((f) => f.name === route.params.form);
      const formLabel = formObj?.label || route.params.form;
      crumbs.push({
        label: formLabel,
        href: route.params.id
          ? `/app/${encodeURIComponent(appName)}/form/${encodeURIComponent(route.params.form)}`
          : null,
      });
    }
    if (route.params.id) {
      crumbs.push({ label: `#${route.params.id}`, href: null });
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
    if (route.params.app) {
      const appObj = apps.find((a) => a.name === route.params.app);
      crumbs.push({
        label: appObj?.label || route.params.app,
        href: `/designer/app/${encodeURIComponent(route.params.app)}`,
      });
    }
    if (route.params.model) {
      crumbs.push({
        label: route.params.model,
        href: `/designer/app/${encodeURIComponent(route.params.app)}/model/${encodeURIComponent(route.params.model)}`,
      });
    }
    if (route.params.kind && route.params.name) {
      crumbs.push({ label: `${route.params.kind}: ${route.params.name}`, href: null });
    } else if (route.params.kind) {
      crumbs.push({ label: route.params.kind, href: null });
    }
    crumbs[crumbs.length - 1].href = null;
    return crumbs;
  }

  if (route.area === 'settings') {
    if (route.name === 'account-password') {
      crumbs.push({ label: t('ui.nav.accountPassword'), href: null });
      return crumbs;
    }
    crumbs.push({ label: t('ui.nav.settings'), href: '/settings/users' });
    const tabMap = {
      users: 'ui.settings.tabUsers',
      invites: 'ui.settings.tabInvites',
      roles: 'ui.settings.tabRoles',
      applications: 'ui.settings.tabApplications',
      instance: 'ui.settings.tabInstance',
      updates: 'ui.settings.tabUpdates',
    };
    const key = tabMap[route.params.section];
    if (key) crumbs.push({ label: t(key), href: null });
    crumbs[crumbs.length - 1].href = null;
    return crumbs;
  }

  return crumbs;
}

export function renderHeader({ state, route, onNavigate, onChangeLocale, onSignOut, onToggleNav }) {
  const ctx = state.context ?? { instance: '—', env: '' };
  const user = state.user;
  const apps = state.meta?.apps ?? [];
  const brandTitle = state.meta?.branding?.title || state.setup?.branding?.title || t('ui.brand.name');

  const switcher = el('select', {
    id: 'app-switcher',
    className: 'header-select',
    'aria-label': t('ui.a11y.appSwitcher'),
    'data-testid': 'app-switcher',
    onChange: (event) => {
      const target = event.target.value;
      if (target) onNavigate(target);
    },
  });

  const areasGroup = el('optgroup', { label: t('ui.header.areasGroup') });
  areasGroup.appendChild(el('option', { value: '/', text: t('ui.header.home') }));
  if (canAccessDesigner(user, state.meta, ctx.env)) {
    areasGroup.appendChild(el('option', { value: '/designer', text: t('ui.header.designer') }));
  }
  if (canAccessSettings(user, state.meta)) {
    areasGroup.appendChild(el('option', { value: '/settings/users', text: t('ui.header.settings') }));
  }
  switcher.appendChild(areasGroup);

  if (apps.length > 0) {
    const appsGroup = el('optgroup', { label: t('ui.header.appsGroup') });
    for (const app of apps) {
      const firstForm = firstAccessibleFormInApp(app);
      const href = firstForm
        ? `/app/${encodeURIComponent(app.name)}/form/${encodeURIComponent(firstForm)}`
        : `/app/${encodeURIComponent(app.name)}`;
      appsGroup.appendChild(el('option', { value: href, text: app.label || app.name }));
    }
    switcher.appendChild(appsGroup);
  }

  // Keep switcher reflecting the current URL area/app
  let selectedValue = '/';
  if (route.area === 'settings') selectedValue = '/settings/users';
  else if (route.area === 'designer') selectedValue = '/designer';
  else if (route.area === 'work' && route.params.app) {
    const app = apps.find((a) => a.name === route.params.app);
    if (app) {
      const firstForm = firstAccessibleFormInApp(app);
      selectedValue = firstForm
        ? `/app/${encodeURIComponent(app.name)}/form/${encodeURIComponent(firstForm)}`
        : `/app/${encodeURIComponent(app.name)}`;
    }
  }
  switcher.value = selectedValue;

  const locales = supportedLocales(state.meta?.availableLocales);
  const langSelect = el('select', {
    id: 'language-switcher',
    className: 'header-select',
    'aria-label': t('ui.a11y.languageSwitcher'),
    'data-testid': 'language-switcher',
    onChange: (event) => onChangeLocale(event.target.value),
  }, locales.map((code) => el('option', {
    value: code,
    text: localeDisplayName(code),
    selected: code === getLocale() || code === getLocale().split('-')[0],
  })));
  langSelect.value = locales.includes(getLocale()) ? getLocale() : getLocale().split('-')[0];

  return el('header', { className: 'shell-header' }, [
    el('div', { className: 'header-left' }, [
      el('button', {
        type: 'button',
        className: 'btn btn-quiet btn-sm',
        'aria-label': t('ui.a11y.toggleSidebar'),
        'aria-expanded': String(state.mobileDrawerOpen || !state.sidebarCollapsed),
        'data-testid': 'nav-toggle',
        text: '☰',
        onClick: onToggleNav,
      }),
      el('a', {
        href: '/',
        className: 'brand-link',
        'data-nav': 'true',
      }, [
        el('span', { className: 'brand-mark', 'aria-hidden': 'true', text: 'F' }),
        el('span', { text: brandTitle }),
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
        'aria-label': `${t('ui.header.environment')}: ${ctx.env || 'UNKNOWN'}`,
        text: ctx.env || 'ENV',
      }),
      el('div', { className: 'header-select-wrap' }, [switcher]),
    ]),
    el('div', { className: 'header-right' }, [
      el('div', { className: 'account-chip', 'data-testid': 'header-account' }, [
        el('span', {
          className: 'account-email',
          'data-testid': 'header-email',
          title: user?.email || user?.username || '',
          text: user?.email || user?.username || '',
        }),
        user?.isMasterAdmin
          ? el('span', {
              className: 'badge badge-owner',
              'data-testid': 'master-admin-badge',
              text: t('ui.header.masterAdmin'),
            })
          : null,
      ]),
      langSelect,
      el('button', {
        type: 'button',
        className: 'btn btn-sm',
        'data-testid': 'btn-sign-out',
        text: t('ui.header.signOut'),
        onClick: onSignOut,
      }),
    ]),
  ]);
}

function renderMenuItems(items, appName, menuName, { currentPath, favSet, onItemOpen, onToggleFavorite }) {
  const ul = el('ul', { className: 'nav-list' });
  for (const item of items || []) {
    if (!isMenuItemVisible(item)) continue;
    if (Array.isArray(item.items) && item.items.length > 0) {
      const childUl = renderMenuItems(item.items, appName, menuName, {
        currentPath,
        favSet,
        onItemOpen,
        onToggleFavorite,
      });
      childUl.className = 'nav-sublist';
      const li = el('li', { className: 'nav-group' }, [
        el('div', { className: 'nav-group-label', text: item.label || '' }),
        childUl,
      ]);
      ul.appendChild(li);
      continue;
    }
    const href = resolveMenuItemTarget(item, appName);
    if (!href) continue;
    const itemId = item.id || href;
    const favKey = `${menuName}\0${itemId}`;
    const isFav = favSet.has(favKey);
    const isActive = currentPath === href || currentPath.startsWith(`${href}/`);
    const link = el('a', {
      href,
      className: isActive ? 'nav-link active' : 'nav-link',
      'aria-current': isActive ? 'page' : null,
      'data-nav': 'true',
      text: item.label || item.form || item.action || href,
      onClick: () => onItemOpen?.({ app: appName, menuName, itemId }),
    });
    const favBtn = item.id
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
  return ul;
}

export function renderSidebar({ state, route, onItemOpen, onToggleFavorite }) {
  const user = state.user;
  const ctx = state.context ?? {};
  const apps = state.meta?.apps ?? [];
  const activeAppName = route.params?.app || null;
  const activeApp = activeAppName ? apps.find((a) => a.name === activeAppName) : null;

  const classes = ['shell-sidebar'];
  if (state.sidebarCollapsed) classes.push('collapsed');
  if (state.mobileDrawerOpen) classes.push('drawer-open');

  const nav = el('nav', {
    className: classes.join(' '),
    'aria-label': t('ui.a11y.mainNav'),
    'data-testid': 'shell-sidebar',
  });

  // Top-level areas
  const areasList = el('ul', { className: 'nav-list' }, [
    el('li', null, el('a', {
      href: '/',
      className: route.area === 'home' ? 'nav-link active' : 'nav-link',
      'aria-current': route.area === 'home' ? 'page' : null,
      'data-nav': 'true',
      text: t('ui.nav.home'),
    })),
    canAccessDesigner(user, state.meta, ctx.env)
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
          className: route.area === 'settings' && route.name !== 'account-password' ? 'nav-link active' : 'nav-link',
          'aria-current': route.area === 'settings' && route.name !== 'account-password' ? 'page' : null,
          'data-nav': 'true',
          text: t('ui.nav.settings'),
        }))
      : null,
    state.setup?.mode === 'local'
      ? el('li', null, el('a', {
          href: '/account/password',
          className: route.name === 'account-password' ? 'nav-link active' : 'nav-link',
          'aria-current': route.name === 'account-password' ? 'page' : null,
          'data-nav': 'true',
          text: t('ui.nav.accountPassword'),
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
      for (const menu of activeApp.menus) {
        if (menu.label) {
          appSection.appendChild(el('div', { className: 'nav-group-label', text: menu.label }));
        }
        appSection.appendChild(
          renderMenuItems(menu.items, activeApp.name, menu.name, {
            currentPath: route.path,
            favSet,
            onItemOpen,
            onToggleFavorite,
          }),
        );
      }
    }
    nav.appendChild(appSection);

    // Favorites scoped to this app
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

    // Recent items scoped to this app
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
