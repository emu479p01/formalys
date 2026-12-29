/**
 * Client-side History API router with safe redirect validation and dirty-draft protection.
 */

export function safeInternalRedirect(candidate, fallback = '/') {
  if (
    typeof candidate !== 'string' ||
    !candidate.startsWith('/') ||
    candidate.startsWith('//') ||
    candidate.includes('\\') ||
    /[\u0000-\u001f]/.test(candidate)
  ) {
    return fallback;
  }
  try {
    const parsed = new URL(candidate, 'https://formalys.local');
    if (parsed.origin !== 'https://formalys.local') return fallback;
    const blocked = ['/login', '/setup', '/signed-out', '/expired'];
    if (blocked.some((p) => parsed.pathname === p || parsed.pathname.startsWith(`${p}/`))) {
      return fallback;
    }
    return `${parsed.pathname}${parsed.search}${parsed.hash}`;
  } catch {
    return fallback;
  }
}

const SYSTEM_ALIASES = {
  '/system/security/users': '/settings/users',
  '/system/apps-models': '/settings/applications',
  '/system/maintenance': '/settings/updates',
  '/system/app-data': '/settings/applications',
  '/system/fonts': '/settings/instance',
  '/system/integrations/smtp': '/settings/instance',
};

export function matchRoute(fullUrl) {
  const parsed = new URL(fullUrl, 'https://formalys.local');
  const rawPath = parsed.pathname.replace(/\/+$/, '') || '/';
  const pathname = SYSTEM_ALIASES[rawPath] ?? rawPath;
  const query = parsed.searchParams;
  const fullPath = `${pathname}${parsed.search}${parsed.hash}`;
  const dec = (s) => {
    try { return decodeURIComponent(s); } catch { return s; }
  };

  if (pathname === '/setup') return { name: 'setup', area: 'auth', public: true, path: pathname, fullPath, params: {}, query };
  if (pathname === '/login') return { name: 'login', area: 'auth', public: true, path: pathname, fullPath, params: {}, query };
  if (pathname === '/invite') return { name: 'invite', area: 'auth', public: true, path: pathname, fullPath, params: {}, query };
  if (pathname === '/signed-out') return { name: 'signed-out', area: 'auth', public: true, path: pathname, fullPath, params: {}, query };
  if (pathname === '/expired') return { name: 'expired', area: 'auth', public: true, path: pathname, fullPath, params: {}, query };
  if (pathname === '/') return { name: 'home', area: 'home', public: false, path: '/', fullPath, params: {}, query };

  // My account (linked SSO identities + password change)
  if (pathname === '/account' || pathname === '/account/security') {
    return { name: 'account', area: 'settings', public: false, path: pathname, fullPath, params: { section: 'account' }, query };
  }
  if (pathname === '/account/password') {
    return { name: 'account-password', area: 'settings', public: false, path: pathname, fullPath, params: { section: 'password' }, query };
  }
  if (pathname === '/account/ai-tools') {
    return { name: 'account-ai-tools', area: 'settings', public: false, path: pathname, fullPath, params: { section: 'ai-tools' }, query };
  }

  // System Settings
  if (pathname === '/settings') {
    return { name: 'settings', area: 'settings', public: false, path: '/settings/users', fullPath, params: { section: 'users' }, query };
  }
  const settingsMatch = /^\/settings\/(users|invites|roles|sign-in|mail|data|applications|instance|backups|updates|ai|ai-data|view-tokens|function-tokens)$/.exec(pathname);
  if (settingsMatch) {
    return { name: 'settings', area: 'settings', public: false, path: pathname, fullPath, params: { section: settingsMatch[1] }, query };
  }

  // Work area (/app/:app/...)
  let m = /^\/app\/([^/]+)\/form\/([^/]+)\/([^/]+)$/.exec(pathname);
  if (m) {
    return { name: 'work-record', area: 'work', public: false, path: pathname, fullPath, params: { app: dec(m[1]), form: dec(m[2]), id: dec(m[3]) }, query };
  }
  m = /^\/app\/([^/]+)\/form\/([^/]+)$/.exec(pathname);
  if (m) {
    return { name: 'work-form', area: 'work', public: false, path: pathname, fullPath, params: { app: dec(m[1]), form: dec(m[2]) }, query };
  }
  m = /^\/app\/([^/]+)$/.exec(pathname);
  if (m) {
    return { name: 'work-app', area: 'work', public: false, path: pathname, fullPath, params: { app: dec(m[1]) }, query };
  }
  m = /^\/action\/([^/]+)$/.exec(pathname);
  if (m) {
    return { name: 'work-action', area: 'work', public: false, path: pathname, fullPath, params: { name: dec(m[1]) }, query };
  }
  m = /^\/report\/([^/]+)$/.exec(pathname);
  if (m) {
    return { name: 'work-report', area: 'work', public: false, path: pathname, fullPath, params: { name: dec(m[1]) }, query };
  }

  // Designer area (/designer/app/:app/model/:model/...)
  if (pathname === '/designer') {
    return { name: 'designer-root', area: 'designer', public: false, path: pathname, fullPath, params: {}, query };
  }
  if (pathname === '/designer/wizard') {
    return { name: 'designer-wizard', area: 'designer', public: false, path: pathname, fullPath, params: {}, query };
  }
  if (pathname === '/designer/packages') {
    return { name: 'designer-packages', area: 'designer', public: false, path: pathname, fullPath, params: {}, query };
  }
  if (pathname === '/designer/orphans') {
    return { name: 'designer-orphans', area: 'designer', public: false, path: pathname, fullPath, params: {}, query };
  }
  if (pathname === '/designer/ai-proposals') {
    return { name: 'designer-ai-proposals', area: 'designer', public: false, path: pathname, fullPath, params: {}, query };
  }
  m = /^\/designer\/app\/([^/]+)\/model\/([^/]+)\/new\/([^/]+)$/.exec(pathname);
  if (m) {
    return { name: 'designer-new', area: 'designer', public: false, path: pathname, fullPath, params: { app: dec(m[1]), model: dec(m[2]), kind: dec(m[3]) }, query };
  }
  m = /^\/designer\/app\/([^/]+)\/model\/([^/]+)\/([^/]+)\/([^/]+)$/.exec(pathname);
  if (m) {
    return { name: 'designer-artifact', area: 'designer', public: false, path: pathname, fullPath, params: { app: dec(m[1]), model: dec(m[2]), kind: dec(m[3]), name: dec(m[4]) }, query };
  }
  m = /^\/designer\/app\/([^/]+)\/model\/([^/]+)$/.exec(pathname);
  if (m) {
    return { name: 'designer-model', area: 'designer', public: false, path: pathname, fullPath, params: { app: dec(m[1]), model: dec(m[2]) }, query };
  }
  m = /^\/designer\/app\/([^/]+)$/.exec(pathname);
  if (m) {
    return { name: 'designer-app', area: 'designer', public: false, path: pathname, fullPath, params: { app: dec(m[1]) }, query };
  }

  return { name: 'not-found', area: 'home', public: false, path: pathname, fullPath, params: {}, query };
}

export function createRouter({ onRoute, beforeLeave, readScroll = () => 0 }) {
  let currentUrl = `${window.location.pathname}${window.location.search}${window.location.hash}`;
  let currentRoute = matchRoute(currentUrl);
  let navigating = false;
  // Where each history entry was scrolled, to return there with the back and forward buttons.
  const positions = new Map();
  const newKey = () => `${Date.now().toString(36)}-${Math.random().toString(36).slice(2, 8)}`;
  let currentKey = window.history.state?.key ?? newKey();
  window.history.replaceState({ key: currentKey }, '');

  async function go(targetUrl, { replace = false, skipGuard = false } = {}) {
    const normalized = targetUrl.startsWith('/') ? targetUrl : `/${targetUrl}`;
    const nextRoute = matchRoute(normalized);
    if (!skipGuard && beforeLeave) {
      const allowed = await beforeLeave(currentRoute, nextRoute);
      if (!allowed) return false;
    }
    if (replace) {
      window.history.replaceState({ key: currentKey }, '', normalized);
    } else if (normalized !== currentUrl) {
      positions.set(currentKey, readScroll());
      currentKey = newKey();
      window.history.pushState({ key: currentKey }, '', normalized);
    }
    currentUrl = normalized;
    currentRoute = nextRoute;
    await onRoute(currentRoute);
    return true;
  }

  async function onPopState() {
    if (navigating) return;
    navigating = true;
    try {
      const nextUrl = `${window.location.pathname}${window.location.search}${window.location.hash}`;
      const nextRoute = matchRoute(nextUrl);
      if (beforeLeave) {
        const allowed = await beforeLeave(currentRoute, nextRoute);
        if (!allowed) {
          window.history.pushState({ key: currentKey }, '', currentUrl);
          return;
        }
      }
      positions.set(currentKey, readScroll());
      currentKey = window.history.state?.key ?? newKey();
      currentUrl = nextUrl;
      currentRoute = nextRoute;
      await onRoute(currentRoute, { restoreScroll: positions.get(currentKey) ?? 0 });
    } finally {
      navigating = false;
    }
  }

  window.addEventListener('popstate', onPopState);

  return {
    current: () => currentRoute,
    currentUrl: () => currentUrl,
    navigate: (url, opts) => go(url, { ...opts, replace: false }),
    replace: (url, opts) => go(url, { ...opts, replace: true }),
    destroy: () => window.removeEventListener('popstate', onPopState),
  };
}
