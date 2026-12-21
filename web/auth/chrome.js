/**
 * Shared chrome for pre-authentication screens (setup, sign-in, invite, signed-out, expired).
 */

import { el, envBadgeClass } from '../core/dom.js';
import { t, getLocale, localeDisplayName, supportedLocales } from '../core/i18n.js';

export function renderAuthShell({ state, onChangeLocale, cardChildren, testId }) {
  const ctx = state.context ?? { instance: '—', env: '', origin: window.location.origin };
  const title = state.setup?.branding?.title || t('ui.brand.name');
  const locales = supportedLocales();

  const langSelect = el('select', {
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

  return el('main', {
    id: 'main-content',
    className: 'auth-page',
    tabindex: '-1',
    'data-testid': testId,
  }, [
    el('div', { className: 'auth-topbar' }, [
      el('div', { className: 'brand-link' }, [
        el('img', {
          src: '/ui/assets/logo.png',
          className: 'brand-logo',
          alt: '',
          width: '28',
          height: '28',
          'data-testid': 'brand-logo',
        }),
        el('span', { text: title }),
      ]),
      langSelect,
    ]),
    el('section', { className: 'auth-card' }, [
      el('div', { className: 'context-strip', 'data-testid': 'auth-context-strip' }, [
        el('strong', { text: ctx.instance || '—' }),
        el('span', {
          className: envBadgeClass(ctx.env),
          'data-testid': 'auth-env-badge',
          text: ctx.env || t('ui.common.unknown'),
        }),
        el('span', { className: 'mono', text: ctx.origin || window.location.origin }),
      ]),
      ...cardChildren,
    ]),
  ]);
}
