/**
 * Formalys 1.0.0 shell entrypoint.
 * Coordinates instance context, setup/sign-in lifecycle, identity-change cleanup,
 * metadata loading, navigation, route gating, dirty-draft protection, and area mounting.
 */

import { api, ApiError, setUnauthorizedHandler } from './api.js';
import { el, clearNode, renderBanner, confirmDialog, announce, isPhone, onPhoneChange } from './dom.js';
import { t, setLocale, clearServerMessages, normalizeLocaleTag, getLocale } from './i18n.js';
import { createAppState, accountIdentityKey } from './state.js';
import { createRouter, safeInternalRedirect } from './router.js';
import { getArea, registerArea, unregisterArea, listAreas, renderUnavailableArea } from './registry.js';
import {
  renderHeader,
  renderSidebar,
  renderBreadcrumbs,
  createTitleOwner,
  canAccessSettings,
  canAccessSettingsSection,
  canViewDesigner,
  canAccessAiTools,
} from './nav.js';
import { renderSetupView } from '../auth/setup.js';
import { renderLoginView } from '../auth/login.js';
import { renderInviteView } from '../auth/invite.js';
import { renderHomeView } from '../home/home.js';
import { mountSettingsView } from '../settings/settings.js';
import {
  fetchAssistantAvailability,
  createWorkAssistantPanel,
} from '../work/aiAssistant.js';
import '../work/work.js';
import '../designer/designer.js';

function renderForbiddenView(onHome) {
  return el('section', {
    className: 'state-panel',
    role: 'alert',
    'data-testid': 'view-forbidden',
  }, [
    el('h1', { text: t('ui.auth.forbiddenTitle') }),
    el('p', { text: t('ui.auth.forbiddenBody') }),
    el('div', { className: 'state-panel-actions' }, [
      el('a', {
        href: '/',
        className: 'btn btn-primary',
        'data-nav': 'true',
        text: t('ui.area.backHome'),
        onClick: onHome,
      }),
    ]),
  ]);
}

export function bootShell(rootElement = document.getElementById('app-root')) {
  const state = createAppState();
  let activeCleanup = null;
  let assistantApp = null;
  let assistantAvail = null;
  let assistantCheckGen = 0;
  let assistantOpen = false;
  let assistantPanel = null;
  let assistantHost = null;
  let assistantTriggerEl = null;
  const headerExtraHost = el('div', { className: 'header-assistant-host' });
  const titles = createTitleOwner({
    state,
    brand: () => ({
      brand: state.meta?.branding?.title || state.setup?.branding?.title || t('ui.brand.name'),
      instance: state.context?.instance,
    }),
  });

  function destroyAssistantPanel() {
    if (assistantPanel) {
      try { assistantPanel.destroy(); } catch { /* ignore */ }
      assistantPanel = null;
    }
    if (assistantHost) {
      assistantHost.remove();
      assistantHost = null;
    }
    document.body.classList.remove('has-ai-assistant');
    assistantOpen = false;
  }

  function renderAssistantHeaderControl(appName) {
    clearNode(headerExtraHost);
    assistantTriggerEl = null;
    if (!appName || !assistantAvail) return;
    const isMasterAdmin = Boolean(state.user?.isMasterAdmin);
    if (assistantAvail.available || assistantAvail.hasHistory) {
      const btn = el('button', {
        type: 'button',
        className: assistantOpen ? 'btn btn-sm btn-primary header-assistant-btn' : 'btn btn-sm header-assistant-btn',
        'aria-expanded': String(assistantOpen),
        'aria-label': t('ui.aiAssistant.openLabel'),
        'data-testid': 'btn-open-ai-assistant',
        text: t('ui.aiAssistant.buttonLabel'),
        onClick: () => toggleAssistantPanel(appName),
      });
      assistantTriggerEl = btn;
      headerExtraHost.appendChild(btn);
    }
    if (!isMasterAdmin || assistantAvail.available) return;
    if (assistantAvail.reason === 'data_off') {
      headerExtraHost.appendChild(
        el('a', {
          href: '/settings/ai-data',
          className: 'btn btn-sm btn-quiet header-assistant-link',
          'data-nav': 'true',
          'data-testid': 'link-ai-data-settings',
          text: t('ui.aiAssistant.enableDataLink'),
        }),
      );
    } else if (assistantAvail.reason === 'no_connection') {
      headerExtraHost.appendChild(
        el('a', {
          href: '/settings/ai',
          className: 'btn btn-sm btn-quiet header-assistant-link',
          'data-nav': 'true',
          'data-testid': 'link-ai-settings',
          text: t('ui.aiAssistant.setupConnectionLink'),
        }),
      );
    }
  }

  function toggleAssistantPanel(appName) {
    if (assistantOpen) {
      destroyAssistantPanel();
      renderAssistantHeaderControl(appName);
      if (assistantTriggerEl) assistantTriggerEl.focus();
      return;
    }
    const appObj = (state.meta?.apps || []).find((a) => a && a.name === appName) || null;
    assistantOpen = true;
    assistantPanel = createWorkAssistantPanel({
      state,
      appName,
      appLabel: appObj?.label || appName,
      initialConnections: assistantAvail?.connections || [],
      notify,
      announce,
      onClose: () => {
        destroyAssistantPanel();
        renderAssistantHeaderControl(appName);
        if (assistantTriggerEl) assistantTriggerEl.focus();
      },
      onUnavailable: (avail) => {
        assistantAvail = avail;
        destroyAssistantPanel();
        renderAssistantHeaderControl(appName);
      },
    });
    assistantHost = el('div', {
      className: 'ai-assistant-overlay',
      'data-testid': 'ai-assistant-overlay',
    }, [assistantPanel.element]);
    document.body.appendChild(assistantHost);
    document.body.classList.add('has-ai-assistant');
    renderAssistantHeaderControl(appName);
  }

  function syncAssistantForRoute(route) {
    const appName = route?.area === 'work' ? route.params?.app || null : null;
    if (!appName) {
      assistantApp = null;
      assistantAvail = null;
      assistantCheckGen += 1;
      destroyAssistantPanel();
      clearNode(headerExtraHost);
      return;
    }
    if (appName === assistantApp) {
      renderAssistantHeaderControl(appName);
      return;
    }
    assistantApp = appName;
    assistantAvail = null;
    destroyAssistantPanel();
    clearNode(headerExtraHost);
    const myCheck = ++assistantCheckGen;
    void fetchAssistantAvailability(appName).then((avail) => {
      if (myCheck !== assistantCheckGen || assistantApp !== appName) return;
      assistantAvail = avail;
      renderAssistantHeaderControl(appName);
    });
  }
  let activeAreaHandler = null;
  let handlingUnauthorized = false;
  // While a sign-out is under way a 401 is expected: remember it instead of showing "session expired".
  let signingOut = false;
  let missedExpiry = false;
  let metaLoadGen = 0;
  let navPrefGen = 0;
  let mountGen = 0;
  // Puts the drawer of the page on screen in step with the state, without rendering the page.
  let syncDrawer = () => {};
  // Draws the menu of the page on screen again, without rendering the page.
  let redrawSidebar = () => {};
  let identityCheckGen = 0;
  let recheckInFlight = false;

  // Expose the documented extension registry so P11/P12 modules can register cleanly.
  if (typeof window !== 'undefined') {
    window.FormalysShell = { registerArea, unregisterArea, getArea, listAreas };
  }

  const updateSkipLink = () => {
    const skip = document.getElementById('skip-link');
    if (skip) skip.textContent = t('ui.a11y.skipToContent');
  };

  function notify(type, text) {
    state.banner = { type, text };
    announce(text);
    renderCurrent();
  }

  function clearBanner() {
    state.banner = null;
    renderCurrent();
  }

  function unmountActive() {
    // Invalidate any pending async area mounts (P10 #17)
    mountGen += 1;
    if (typeof activeCleanup === 'function') {
      try { activeCleanup(); } catch { /* ignore unmount error */ }
    }
    activeCleanup = null;
    activeAreaHandler = null;
    syncDrawer = () => {};
    redrawSidebar = () => {};
    // The next page may have no drawer to release the lock.
    document.body.classList.remove('has-drawer');
  }

  async function refreshSetupStatus() {
    try {
      state.setup = await api.get('/api/setup/status', { notifyUnauthorized: false });
    } catch {
      /* keep prior setup status if unreachable */
    }
  }

  async function loadNavigationPreferences() {
    if (!state.user) return;
    const reqGen = ++navPrefGen;
    const reqAccount = state.scoped.activeAccount();
    try {
      const prefs = await api.get('/api/navigation/preferences');
      if (reqGen !== navPrefGen || reqAccount !== state.scoped.activeAccount() || !state.user) return;
      if (prefs && typeof prefs === 'object') {
        state.navPrefsAvailable = true;
        state.navPrefs = {
          favorites: Array.isArray(prefs.favorites) ? prefs.favorites : [],
          recent: Array.isArray(prefs.recent) ? prefs.recent : [],
        };
      }
    } catch {
      state.navPrefsAvailable = false;
      /* non-blocking: navigation still renders from metadata */
    }
  }

  async function loadMetadata() {
    if (!state.user) return;
    const reqGen = ++metaLoadGen;
    const reqAccount = state.scoped.activeAccount();
    state.metaLoading = true;
    state.metaError = null;
    try {
      const meta = await api.get('/api/metadata');
      if (reqGen !== metaLoadGen || reqAccount !== state.scoped.activeAccount() || !state.user) return;
      state.meta = meta;
      state.metaError = null;
      const loc = meta?.locale || state.user?.locale || getLocale();
      setLocale(loc, meta?.uiMessages || {});
      updateSkipLink();
    } catch (err) {
      if (err instanceof ApiError && err.status === 401) {
        state.clearPrivate();
        clearServerMessages();
        return;
      }
      if (reqGen !== metaLoadGen || reqAccount !== state.scoped.activeAccount() || !state.user) return;
      state.metaError = err instanceof ApiError ? err.message : String(err);
    } finally {
      if (reqGen === metaLoadGen) state.metaLoading = false;
    }
  }

  async function checkIdentity() {
    const reqGen = ++identityCheckGen;
    try {
      const me = await api.get('/api/me', { notifyUnauthorized: false });
      if (reqGen !== identityCheckGen) return state.user;
      const changed = state.applyUser(me);
      if (changed) {
        clearServerMessages();
      }
      if (me?.locale) {
        setLocale(me.locale);
        updateSkipLink();
      }
      return me;
    } catch (err) {
      if (err instanceof ApiError && err.status === 401) {
        if (reqGen === identityCheckGen) {
          state.clearPrivate();
          clearServerMessages();
        }
        return null;
      }
      throw err;
    }
  }

  async function recheckActiveIdentity() {
    if (!state.user || recheckInFlight || handlingUnauthorized) return;
    const beforeKey = accountIdentityKey(state.user);
    recheckInFlight = true;
    // The panel shows one person's records: keep it out of sight until we know who this is.
    const hidden = assistantHost;
    const focused = hidden?.contains(document.activeElement) ? document.activeElement : null;
    if (hidden) hidden.style.visibility = 'hidden';
    const reveal = () => {
      if (!hidden) return;
      hidden.style.visibility = '';
      focused?.focus();
    };
    try {
      const me = await api.get('/api/me', { notifyUnauthorized: false });
      if (!state.user) return;
      const afterKey = accountIdentityKey(me);
      if (beforeKey && afterKey !== beforeKey) {
        // Identity switched (e.g. Cloudflare Access user change) -> wipe workspace immediately (P10 #16)
        await handleExpiredSession();
      } else {
        reveal();
      }
    } catch (err) {
      if (err instanceof ApiError && err.status === 401) {
        await handleUnauthorized();
      } else if (hidden && hidden === assistantHost) {
        // Not confirmed: close it, so opening it again reads afresh as whoever is signed in.
        destroyAssistantPanel();
        renderAssistantHeaderControl(assistantApp);
      }
    } finally {
      recheckInFlight = false;
    }
  }

  async function handleChangeLocale(nextLocale) {
    const normalized = normalizeLocaleTag(nextLocale);
    const prev = getLocale();
    state.localeReloadFailed = false;
    state.banner = null;
    setLocale(normalized);
    updateSkipLink();

    if (!state.user) {
      renderCurrent();
      return;
    }

    let ok = true;
    try {
      const saved = await api.patch('/api/me/locale', { locale: normalized });
      if (state.user) state.user.locale = saved?.locale || normalized;
      try {
        await loadMetadata();
        if (state.metaError) {
          state.localeReloadFailed = true;
        }
      } catch {
        state.localeReloadFailed = true;
      }
    } catch (err) {
      ok = false;
      if (err instanceof ApiError && err.status === 401) return;
      setLocale(prev);
      updateSkipLink();
      state.banner = { type: 'error', text: err instanceof ApiError ? err.message : String(err) };
    }
    if (ok && state.scoped.hasDirty()) {
      // Finding 8: preserve the mounted editor, its draft, and its dirty guards on language switch.
      return;
    }
    renderCurrent();
  }

  async function handleSignOut({ sessionEnded = false } = {}) {
    // Nothing can be saved any more once the server has ended the session.
    if (!sessionEnded && state.scoped.hasDirty()) {
      const leave = await confirmDialog({
        title: t('ui.dirty.title'),
        message: t('ui.dirty.message'),
        confirmLabel: t('ui.dirty.leave'),
        cancelLabel: t('ui.dirty.stay'),
        danger: true,
      });
      if (!leave) return;
    }
    try {
      await api.post('/api/logout', {}, { notifyUnauthorized: false });
    } catch {
      /* always clear local state even if server session was already gone */
    }
    unmountActive();
    syncAssistantForRoute(null);
    metaLoadGen += 1;
    navPrefGen += 1;
    state.clearPrivate();
    clearServerMessages();
    state.banner = null;
    await router.replace('/signed-out', { skipGuard: true });
  }

  /** Runs work that ends the session itself, such as an owner transfer followed by sign-out. */
  async function endingSession(work) {
    signingOut = true;
    missedExpiry = false;
    try {
      return await work();
    } finally {
      signingOut = false;
      if (missedExpiry && state.user) await handleExpiredSession();
    }
  }

  async function handleExpiredSession() {
    // Synchronously wipe private state and clear DOM so old workspace never flashes (P10 #8)
    unmountActive();
    syncAssistantForRoute(null);
    metaLoadGen += 1;
    navPrefGen += 1;
    state.clearPrivate();
    clearServerMessages();
    state.banner = null;
    clearNode(rootElement);
    if (handlingUnauthorized) return;
    handlingUnauthorized = true;
    try {
      await router.replace('/expired', { skipGuard: true });
    } finally {
      handlingUnauthorized = false;
    }
  }

  async function handleUnauthorized() {
    if (signingOut) {
      missedExpiry = true;
      return;
    }
    // A late answer to a request sent before signing out.
    if (!state.user) return;
    await handleExpiredSession();
  }

  setUnauthorizedHandler(handleUnauthorized);

  async function onSignedIn(rawRedirect) {
    await refreshSetupStatus();
    const me = await checkIdentity();
    if (!me) {
      await router.replace('/login', { skipGuard: true });
      return;
    }
    await Promise.all([loadMetadata(), loadNavigationPreferences()]);
    if (!state.user) return;
    const target = safeInternalRedirect(rawRedirect, '/');
    await router.replace(target, { skipGuard: true });
  }

  async function onSetupComplete() {
    await refreshSetupStatus();
    if (state.setup) state.setup.required = false;
    await router.replace('/login?notice=setup-complete', { skipGuard: true });
  }

  function renderContextError() {
    unmountActive();
    clearNode(rootElement);
    rootElement.appendChild(
      el('main', { id: 'main-content', className: 'auth-page', tabindex: '-1', 'data-testid': 'view-context-error' }, [
        el('section', { className: 'auth-card' }, [
          el('h1', { text: t('ui.auth.contextErrorTitle') }),
          el('p', { className: 'auth-copy', text: t('ui.auth.contextErrorBody') }),
          renderBanner({ type: 'error', text: state.contextError }),
          el('button', {
            type: 'button',
            className: 'btn btn-primary btn-block',
            'data-testid': 'btn-retry-context',
            text: t('ui.common.retry'),
            onClick: () => void bootstrap(),
          }),
        ]),
      ]),
    );
  }

  async function renderRoute(route) {
    // Before anything loads: the title of the page being left must not stay.
    titles.open(route);

    if (state.contextError) {
      renderContextError();
      return;
    }

    // Enforce setup boundary before any workspace screen
    if (state.setup?.required && route.name !== 'setup') {
      await router.replace('/setup', { skipGuard: true });
      return;
    }
    if (!state.setup?.required && route.name === 'setup') {
      await router.replace(state.user ? '/' : '/login', { skipGuard: true });
      return;
    }

    // Public auth routes
    if (route.public) {
      if (route.name === 'login' && state.user) {
        const dest = safeInternalRedirect(route.query.get('redirect'), '/');
        await router.replace(dest, { skipGuard: true });
        return;
      }
      unmountActive();
      clearNode(rootElement);
      let view;
      if (route.name === 'setup') {
        view = renderSetupView({
          state,
          route,
          onChangeLocale: handleChangeLocale,
          onSetupComplete,
          onNavigate: (url) => router.navigate(url),
        });
      } else if (route.name === 'invite') {
        view = renderInviteView({
          state,
          route,
          onChangeLocale: handleChangeLocale,
          onSignedIn,
          onNavigate: (url) => router.navigate(url),
        });
      } else {
        const variant = route.name === 'signed-out' || route.name === 'expired' ? route.name : 'login';
        view = renderLoginView({
          state,
          route,
          variant,
          onChangeLocale: handleChangeLocale,
          onSignedIn,
          onNavigate: (url) => router.navigate(url),
        });
      }
      rootElement.appendChild(view);
      titles.open(route);
      return;
    }

    // Protected route: require authenticated identity, preserving query & hash (P10 #21)
    if (!state.user) {
      const fullDest = safeInternalRedirect(route.fullPath || router.currentUrl(), '/');
      const redirect = fullDest !== '/' ? `?redirect=${encodeURIComponent(fullDest)}` : '';
      await router.replace(`/login${redirect}`, { skipGuard: true });
      return;
    }

    // Ensure metadata is attempted once when authenticated
    if (!state.meta && !state.metaError && !state.metaLoading) {
      await Promise.all([loadMetadata(), loadNavigationPreferences()]);
      if (!state.user) return; // 401 handler redirected to /expired
      // Another page was opened meanwhile, without the metadata: render that one.
      if (route !== router.current()) {
        renderCurrent();
        return;
      }
    }

    if (!state.user) return;
    renderAuthenticatedShell(route);
  }

  function renderAuthenticatedShell(route) {
    if (!state.user) return;
    unmountActive();
    clearNode(rootElement);
    const setTitle = titles.open(route);
    const forbiddenView = () => {
      setTitle(t('ui.auth.forbiddenTitle'));
      return renderForbiddenView();
    };

    const onItemOpen = ({ app, menuName, itemId }) => {
      state.mobileDrawerOpen = false;
      if (menuName && itemId) {
        void api
          .post('/api/navigation/recent', { app, menuName, itemId }, { notifyUnauthorized: false })
          .then(loadNavigationPreferences)
          .catch(() => {});
      }
    };

    const onToggleFavorite = ({ menuName, itemId, favorite }) => {
      void api
        .put(
          `/api/navigation/favorites/${encodeURIComponent(menuName)}/${encodeURIComponent(itemId)}`,
          { favorite },
          { notifyUnauthorized: false },
        )
        .then(async () => {
          await loadNavigationPreferences();
          // Rendering the page again would drop what is typed and not saved.
          if (state.scoped.hasDirty()) redrawSidebar();
          else renderCurrent();
        })
        .catch(() => {});
    };

    const syncDrawerAndSidebar = () => {
      const sidebarEl = rootElement.querySelector('.shell-sidebar');
      const bodyEl = rootElement.querySelector('.shell-body');
      const toggleEl = rootElement.querySelector('[data-testid="nav-toggle"]');
      const isMobile = window.innerWidth <= 900;
      if (sidebarEl) {
        sidebarEl.classList.toggle('drawer-open', Boolean(state.mobileDrawerOpen));
        sidebarEl.classList.toggle('collapsed', Boolean(state.sidebarCollapsed));
      }
      if (toggleEl) {
        toggleEl.setAttribute('aria-expanded', String(isMobile ? Boolean(state.mobileDrawerOpen) : !state.sidebarCollapsed));
      }
      if (bodyEl) {
        const existingBackdrop = bodyEl.querySelector('.drawer-backdrop');
        if (state.mobileDrawerOpen && !existingBackdrop) {
          bodyEl.insertBefore(
            el('div', {
              className: 'drawer-backdrop',
              'aria-hidden': 'true',
              onClick: () => {
                state.mobileDrawerOpen = false;
                syncDrawerAndSidebar();
              },
            }),
            sidebarEl || bodyEl.firstChild,
          );
        } else if (!state.mobileDrawerOpen && existingBackdrop) {
          existingBackdrop.remove();
        }
      }
      syncPhoneDrawer(sidebarEl, toggleEl, () => {
        state.mobileDrawerOpen = false;
        syncDrawerAndSidebar();
      });
    };

    const header = renderHeader({
      state,
      route,
      headerExtra: route.area === 'work' && route.params?.app ? headerExtraHost : null,
      onNavigate: (url) => void router.navigate(url),
      onChangeLocale: (loc) => void handleChangeLocale(loc),
      onSignOut: () => void handleSignOut(),
      onToggleNav: () => {
        if (window.innerWidth <= 900) {
          state.mobileDrawerOpen = !state.mobileDrawerOpen;
        } else {
          state.sidebarCollapsed = !state.sidebarCollapsed;
        }
        // Finding 8: toggle drawer/sidebar in place so mounted editor and its draft are preserved.
        syncDrawerAndSidebar();
      },
    });

    const drawSidebar = () => renderSidebar({
      state,
      route,
      onItemOpen,
      onToggleFavorite,
    });
    const sidebar = drawSidebar();

    const backdrop = state.mobileDrawerOpen
      ? el('div', {
          className: 'drawer-backdrop',
          'aria-hidden': 'true',
          onClick: () => {
            state.mobileDrawerOpen = false;
            syncDrawerAndSidebar();
          },
        })
      : null;

    const main = el('main', {
      id: 'main-content',
      className: 'shell-main',
      tabindex: '-1',
    });

    if (state.localeReloadFailed) {
      main.appendChild(
        renderBanner({
          type: 'warning',
          text: t('ui.auth.localePartial'),
          actions: [
            el('button', {
              type: 'button',
              className: 'btn btn-sm',
              text: t('ui.common.retry'),
              onClick: async () => {
                state.localeReloadFailed = false;
                await loadMetadata();
                if (state.metaError) state.localeReloadFailed = true;
                renderCurrent();
              },
            }),
          ],
        }),
      );
    }

    if (state.banner) {
      main.appendChild(
        renderBanner({
          type: state.banner.type,
          text: state.banner.text,
          actions: [
            el('button', {
              type: 'button',
              className: 'btn btn-quiet btn-sm',
              'aria-label': t('ui.common.close'),
              text: '×',
              onClick: clearBanner,
            }),
          ],
        }),
      );
    }

    const areaHost = el('div', { className: 'area-host' });
    main.appendChild(areaHost);

    const areaContext = {
      route,
      state,
      api,
      i18n: { t, getLocale },
      router: {
        navigate: (url) => router.navigate(url),
        replace: (url) => router.replace(url),
      },
      scoped: state.scoped,
      app: route.params?.app
        ? (state.meta?.apps ?? []).find((a) => a.name === route.params.app) ?? null
        : null,
      notify,
      announce,
      setTitle,
      reloadMetadata: async (opts = {}) => {
        await loadMetadata();
        if (opts?.render !== false) renderCurrent();
      },
      refreshSetupStatus,
      onSignedOut: () => handleSignOut({ sessionEnded: true }),
      endingSession,
    };

    const isAccountRoute = route.name === 'account' || route.name === 'account-password';
    const isAiToolsRoute = route.name === 'account-ai-tools';

    if (route.area === 'home') {
      areaHost.appendChild(
        renderHomeView({
          state,
          notify,
          onRetryMetadata: async () => {
            await loadMetadata();
            renderCurrent();
          },
          onReloadMetadata: async () => {
            await loadMetadata();
            renderCurrent();
          },
        }),
      );
    } else if (isAiToolsRoute) {
      // AI Tools has its own shell gate: may design, or Master Admin.
      if (!canAccessAiTools(state.user, state.meta)) {
        areaHost.appendChild(forbiddenView());
      } else {
        activeCleanup = mountSettingsView(areaHost, areaContext) || null;
      }
    } else if (route.area === 'settings') {
      // Gate System Settings routes (P10 #11): My account is for every signed-in user;
      // System Settings is gated per section; Sign-in policy requires Master Admin.
      if (!isAccountRoute && !canAccessSettingsSection(state.user, state.meta, route.params?.section)) {
        areaHost.appendChild(forbiddenView());
      } else if ((route.params?.section === 'sign-in' || route.params?.section === 'mail' || route.params?.section === 'data' || route.params?.section === 'ai' || route.params?.section === 'ai-data' || route.params?.section === 'view-tokens') && !state.user?.isMasterAdmin) {
        areaHost.appendChild(forbiddenView());
      } else {
        activeCleanup = mountSettingsView(areaHost, areaContext) || null;
      }
    } else if (route.area === 'designer') {
      // Gate Designer routes (P10 #11): require designer/customize rights before mounting.
      if (!canViewDesigner(state.user, state.meta)) {
        areaHost.appendChild(forbiddenView());
      } else {
        const handler = getArea('designer');
        if (handler) {
          activeAreaHandler = handler;
          const thisMountGen = ++mountGen;
          const maybeCleanup = handler.mount(areaHost, areaContext);
          if (typeof maybeCleanup === 'function') {
            activeCleanup = maybeCleanup;
          } else if (maybeCleanup && typeof maybeCleanup.then === 'function') {
            maybeCleanup.then((fn) => {
              if (typeof fn !== 'function') return;
              if (thisMountGen !== mountGen) {
                try { fn(); } catch { /* ignore stale cleanup */ }
              } else {
                activeCleanup = fn;
              }
            }).catch((err) => {
              if (thisMountGen === mountGen) {
                areaHost.appendChild(renderBanner({ type: 'error', text: String(err) }));
              }
            });
          }
        } else {
          areaHost.appendChild(renderUnavailableArea('designer', areaContext));
        }
      }
    } else if (route.area === 'work') {
      const handler = getArea('work');
      if (handler) {
        activeAreaHandler = handler;
        const thisMountGen = ++mountGen;
        const maybeCleanup = handler.mount(areaHost, areaContext);
        if (typeof maybeCleanup === 'function') {
          activeCleanup = maybeCleanup;
        } else if (maybeCleanup && typeof maybeCleanup.then === 'function') {
          maybeCleanup.then((fn) => {
            if (typeof fn !== 'function') return;
            if (thisMountGen !== mountGen) {
              try { fn(); } catch { /* ignore stale cleanup */ }
            } else {
              activeCleanup = fn;
            }
          }).catch((err) => {
            if (thisMountGen === mountGen) {
              areaHost.appendChild(renderBanner({ type: 'error', text: String(err) }));
            }
          });
        }
      } else {
        areaHost.appendChild(renderUnavailableArea('work', areaContext));
      }
    }

    const shell = el('div', { className: 'shell-layout', 'data-testid': 'authenticated-shell' }, [
      header,
      el('div', { className: 'shell-body' }, [
        backdrop,
        sidebar,
        el('div', { className: 'shell-main-wrap' }, [
          renderBreadcrumbs(route, state),
          main,
        ]),
      ]),
    ]);

    rootElement.appendChild(shell);
    syncDrawer = syncDrawerAndSidebar;
    redrawSidebar = () => {
      const old = rootElement.querySelector('.shell-sidebar');
      const { scrollTop } = old;
      const next = drawSidebar();
      old.replaceWith(next);
      next.scrollTop = scrollTop;
      syncDrawerAndSidebar();
    };
    if (isPhone()) syncDrawer();
    syncAssistantForRoute(route);
  }

  function renderCurrent() {
    void renderRoute(router.current());
  }

  const router = createRouter({
    onRoute: renderRoute,
    beforeLeave: async (_from, to) => {
      if (activeAreaHandler && typeof activeAreaHandler.canLeave === 'function') {
        const ok = await activeAreaHandler.canLeave(to);
        if (!ok) return false;
      }
      if (state.scoped.hasDirty()) {
        const leave = await confirmDialog({
          title: t('ui.dirty.title'),
          message: t('ui.dirty.message'),
          confirmLabel: t('ui.dirty.leave'),
          cancelLabel: t('ui.dirty.stay'),
          danger: true,
        });
        if (!leave) return false;
        state.scoped._dirtyGuards.clear();
      }
      state.mobileDrawerOpen = false;
      return true;
    },
  });

  // Intercept internal SPA navigation clicks
  const onDocClick = (event) => {
    if (event.defaultPrevented || event.button !== 0 || event.metaKey || event.ctrlKey || event.shiftKey || event.altKey) {
      return;
    }
    const anchor = event.target?.closest?.('a[data-nav="true"]');
    if (!anchor) return;
    const href = anchor.getAttribute('href');
    if (!href || !href.startsWith('/')) return;
    event.preventDefault();
    void router.navigate(href);
  };
  document.addEventListener('click', onDocClick);

  const onKeydown = (event) => {
    if (event.key === 'Escape' && state.mobileDrawerOpen) {
      state.mobileDrawerOpen = false;
      syncDrawer();
      document.querySelector('[data-testid="nav-toggle"]')?.focus();
    }
  };
  document.addEventListener('keydown', onKeydown);
  const stopWatchingWidth = onPhoneChange(() => syncDrawer());

  const onBeforeUnload = (event) => {
    if (state.scoped.hasDirty()) {
      event.preventDefault();
      event.returnValue = '';
    }
  };
  window.addEventListener('beforeunload', onBeforeUnload);

  // Re-check active identity on tab visibility / focus (P10 #16: Access user switch)
  const onVisibilityChange = () => {
    if (document.visibilityState === 'visible') {
      void recheckActiveIdentity();
    }
  };
  const onWindowFocus = () => {
    void recheckActiveIdentity();
  };
  document.addEventListener('visibilitychange', onVisibilityChange);
  window.addEventListener('focus', onWindowFocus);

  async function bootstrap() {
    state.contextError = null;
    try {
      state.context = await api.get('/api/context', { notifyUnauthorized: false });
      state.setup = await api.get('/api/setup/status', { notifyUnauthorized: false });
    } catch (err) {
      state.contextError = err instanceof ApiError ? err.message : String(err);
      renderContextError();
      return;
    }

    const current = router.current();
    if (!state.setup?.required && current.name !== 'signed-out' && current.name !== 'expired') {
      try {
        await checkIdentity();
      } catch (err) {
        state.contextError = err instanceof ApiError ? err.message : String(err);
        renderContextError();
        return;
      }
    }

    await renderRoute(router.current());
  }

  void bootstrap();

  return {
    state,
    router,
    bootstrap,
    destroy() {
      unmountActive();
      syncAssistantForRoute(null);
      router.destroy();
      stopWatchingWidth();
      document.removeEventListener('click', onDocClick);
      document.removeEventListener('keydown', onKeydown);
      window.removeEventListener('beforeunload', onBeforeUnload);
      document.removeEventListener('visibilitychange', onVisibilityChange);
      window.removeEventListener('focus', onWindowFocus);
    },
  };
}

// Auto-boot when loaded in a real browser document containing #app-root
if (typeof document !== 'undefined' && document.getElementById('app-root')) {
  bootShell(document.getElementById('app-root'));
}

/**
 * On a phone the navigation drawer behaves as a dialog: a close button, focus kept inside
 * and given back to the button that opened it, and the page held still.
 */
function syncPhoneDrawer(sidebar, toggle, close) {
  if (!sidebar?.querySelector) return;
  const closer = sidebar.querySelector('.drawer-close');
  const open = isPhone() && sidebar.classList.contains('drawer-open');
  document.body?.classList.toggle('has-drawer', open);
  if (open && !closer) {
    const button = el('button', {
      type: 'button',
      className: 'btn drawer-close',
      'aria-label': t('ui.a11y.closeMenu'),
      'data-testid': 'nav-close',
      text: '×',
      onClick: close,
    });
    sidebar.insertBefore(button, sidebar.firstChild);
    sidebar.onkeydown = (event) => {
      if (event.key !== 'Tab' || !isPhone()) return;
      const items = [...sidebar.querySelectorAll('a[href], button:not(:disabled)')].filter((n) => n.offsetParent);
      const edge = event.shiftKey ? items[0] : items[items.length - 1];
      if (document.activeElement !== edge) return;
      event.preventDefault();
      (event.shiftKey ? items[items.length - 1] : items[0]).focus();
    };
    button.focus();
  } else if (!open && closer) {
    const held = sidebar.contains(document.activeElement);
    closer.remove();
    sidebar.onkeydown = null;
    if (held) toggle?.focus();
  }
}
