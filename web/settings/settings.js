/**
 * System Settings shell and My Account / Change Password mounting.
 * Keeps all administrative settings cleanly separated from the Designer.
 */

import { el } from '../core/dom.js';
import { t } from '../core/i18n.js';
import { visibleSettingsSections } from '../core/nav.js';
import { mountUsersSection } from './users.js';
import { mountInvitesSection } from './invites.js';
import { mountRolesSection } from './roles.js';
import { mountSignInSection } from './signIn.js';
import { mountMailSection } from './mail.js';
import { mountDataSection } from './data.js';
import { mountApplicationsSection } from './applications.js';
import { mountInstanceSection } from './instance.js';
import { mountBackupsSection } from './backups.js';
import { mountUpdatesSection } from './updates.js';
import { mountAiSettingsSection } from './ai.js';
import { mountAiDataSection } from './aiData.js';
import { mountViewTokensSection } from './viewTokens.js';
import { mountFunctionTokensSection } from './functionTokens.js';
import { mountMyAccountView } from './account.js';
import { mountAiToolsView } from './aiTools.js';

const MOUNTS = {
  users: mountUsersSection,
  invites: mountInvitesSection,
  roles: mountRolesSection,
  'sign-in': mountSignInSection,
  mail: mountMailSection,
  data: mountDataSection,
  applications: mountApplicationsSection,
  instance: mountInstanceSection,
  backups: mountBackupsSection,
  'view-tokens': mountViewTokensSection,
  'function-tokens': mountFunctionTokensSection,
  updates: mountUpdatesSection,
  ai: mountAiSettingsSection,
  'ai-data': mountAiDataSection,
};

/** The width of the fade on the tab row; web/shell.css draws the same. */
const TAB_FADE = 32;

/** Which sides of a sideways scrolling tab row hide some of it. */
export function hiddenTabSides(row) {
  return {
    left: row.scrollLeft > 1,
    right: row.scrollWidth - row.clientWidth - row.scrollLeft > 1,
  };
}

/** The scroll position that shows `tab` clear of both fades. */
export function scrollForFocusedTab(row, tab, fade) {
  const least = tab.offsetLeft + tab.offsetWidth + fade - row.clientWidth;
  return Math.min(tab.offsetLeft - fade, Math.max(least, row.scrollLeft));
}

/** Fades the sides that hide tabs and keeps the open and the focused tab in view. */
function watchTabRow(tabs) {
  const update = () => {
    const hidden = hiddenTabSides(tabs);
    tabs.toggleAttribute?.('data-more-left', hidden.left);
    tabs.toggleAttribute?.('data-more-right', hidden.right);
  };
  const onFocus = (event) => {
    const tab = event.target.closest?.('.settings-tab');
    // A pressed tab stays under the pointer, or the click would miss it.
    if (tab?.matches(':focus-visible')) tabs.scrollLeft = scrollForFocusedTab(tabs, tab, TAB_FADE);
    update();
  };
  let placed = null;
  const showCurrent = () => {
    const current = tabs.querySelector?.('[aria-current="page"]');
    if (!current) return;
    tabs.scrollLeft = current.offsetLeft - (tabs.clientWidth - current.offsetWidth) / 2;
    placed = tabs.scrollLeft;
    update();
  };
  const observer = globalThis.ResizeObserver ? new globalThis.ResizeObserver(update) : null;
  observer?.observe(tabs);
  for (const tab of tabs.children || []) observer?.observe(tab);
  tabs.addEventListener?.('scroll', update, { passive: true });
  tabs.addEventListener?.('focusin', onFocus);
  // The page joins the document after this call, so the row has no size yet.
  globalThis.requestAnimationFrame?.(() => {
    showCurrent();
    // Late fonts change the tab widths. A row the person has moved stays where it is.
    globalThis.document?.fonts?.ready?.then(() => {
      if (tabs.scrollLeft === placed) showCurrent();
    });
  });
  return () => {
    observer?.disconnect();
    tabs.removeEventListener?.('scroll', update);
    tabs.removeEventListener?.('focusin', onFocus);
  };
}

export function mountSettingsView(container, context) {
  const sectionId = context.route.params.section || 'users';
  if (sectionId === 'account' || sectionId === 'password') {
    return mountMyAccountView(container, {
      ...context,
      focusPassword: sectionId === 'password',
    });
  }
  if (sectionId === 'ai-tools') {
    return mountAiToolsView(container, context);
  }

  const visibleSections = visibleSettingsSections(context.state.user, context.state.meta);
  const active = visibleSections.find((s) => s.id === sectionId) || visibleSections[0];
  context.setTitle?.(t(active.labelKey));

  const tabs = el('nav', {
    className: 'settings-tabs',
    'aria-label': t('ui.a11y.settingsNav'),
    'data-testid': 'settings-tabs',
  }, visibleSections.map((sec) => el('a', {
    href: sec.href,
    className: sec.id === active.id ? 'settings-tab active' : 'settings-tab',
    'aria-current': sec.id === active.id ? 'page' : null,
    'data-nav': 'true',
    'data-testid': `settings-tab-${sec.id}`,
    text: t(sec.labelKey),
  })));

  const panelHost = el('div', { 'data-testid': `settings-panel-${active.id}` });

  const wrapper = el('div', { 'data-testid': 'view-settings' }, [
    el('div', { className: 'page-header' }, [
      el('div', null, [
        el('p', { className: 'page-eyebrow', text: t('ui.settings.title') }),
        el('h1', { className: 'page-title', text: t(active.labelKey) }),
      ]),
    ]),
    tabs,
    panelHost,
  ]);

  container.appendChild(wrapper);
  // On a phone the tabs are one row that scrolls.
  const stopWatching = watchTabRow(tabs);
  const cleanup = MOUNTS[active.id](panelHost, context);
  const leave = () => {
    stopWatching();
    if (typeof cleanup === 'function') cleanup();
  };
  // A section may ask before it is left.
  if (cleanup?.canLeave) leave.canLeave = cleanup.canLeave;
  return leave;
}
