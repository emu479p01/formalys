/**
 * Documented extension point for pluggable shell areas (P11 Work, P12 Designer).
 *
 * Extension contract:
 *   registerArea('work' | 'designer', {
 *     /**
 *      * Mount the area inside `container`.
 *      * @param {HTMLElement} container
 *      * @param {{
 *      *   route: { name: string, area: string, path: string, params: Record<string, string>, query: URLSearchParams },
 *      *   state: ReturnType<import('./state.js').createAppState>,
 *      *   api: typeof import('./api.js').api,
 *      *   i18n: { t: Function, getLocale: Function },
 *      *   router: { navigate: Function, replace: Function },
 *      *   scoped: import('./state.js').ScopedStateStore,
 *      *   app: object | null,
 *      *   notify: (type: 'info'|'success'|'warning'|'error', text: string) => void,
 *      *   reloadMetadata: () => Promise<void>,
 *      * }} context
 *      * @returns {void | (() => void) | Promise<void | (() => void)>} optional cleanup function
 *      *\/
 *     mount(container, context) { ... },
 *
 *     /**
 *      * Optional hook called before leaving this area. Return false to block navigation.
 *      *\/
 *     canLeave(nextRoute) { return true; }
 *   })
 *
 * Unregistered areas render an honest "not available yet" state — never fake data.
 */

import { el } from './dom.js';
import { t } from './i18n.js';

const areas = new Map();

export function registerArea(name, handler) {
  if (typeof name !== 'string' || !name.trim()) {
    throw new Error('Area name must be a non-empty string.');
  }
  if (!handler || typeof handler.mount !== 'function') {
    throw new Error(`Area '${name}' must provide a mount(container, context) function.`);
  }
  areas.set(name, handler);
}

export function unregisterArea(name) {
  areas.delete(name);
}

export function getArea(name) {
  return areas.get(name) ?? null;
}

export function listAreas() {
  return [...areas.keys()];
}

export function renderUnavailableArea(areaName, context) {
  const isDesigner = areaName === 'designer';
  const title = isDesigner ? t('ui.area.designerTitle') : t('ui.area.workTitle');
  const desc = isDesigner
    ? t('ui.area.designerNotAvailableDesc')
    : t('ui.area.workNotAvailableDesc');

  const actions = [
    el('a', {
      href: '/',
      className: 'btn btn-primary',
      'data-nav': 'true',
      'data-testid': 'unavailable-back-home',
      text: t('ui.area.backHome'),
    }),
  ];

  const canSettings = Boolean(
    context.state.user?.isMasterAdmin ||
    context.state.user?.capabilities?.securityAdmin ||
    context.state.user?.capabilities?.maintenance ||
    context.state.meta?.capabilities?.securityAdmin ||
    context.state.meta?.capabilities?.maintenance,
  );
  if (canSettings) {
    actions.push(
      el('a', {
        href: '/settings',
        className: 'btn',
        'data-nav': 'true',
        text: t('ui.area.openSettings'),
      }),
    );
  }

  return el('section', {
    className: 'state-panel',
    'data-testid': `area-unavailable-${areaName}`,
    'aria-labelledby': 'unavailable-area-heading',
  }, [
    el('p', { className: 'page-eyebrow', text: title }),
    el('h1', { id: 'unavailable-area-heading', text: t('ui.area.notAvailableTitle') }),
    el('p', { text: desc }),
    el('p', { className: 'muted-text mono', text: `${t('ui.area.requestedTarget')}: ${context.route.path}` }),
    el('div', { className: 'state-panel-actions' }, actions),
  ]);
}
