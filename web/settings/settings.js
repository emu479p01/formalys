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
  updates: mountUpdatesSection,
  ai: mountAiSettingsSection,
  'ai-data': mountAiDataSection,
};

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
  // On a phone the tabs are one row that scrolls: the open one is brought into view.
  // The page joins the document after this call, so the row has no size yet.
  const current = tabs.querySelector?.('[aria-current="page"]');
  if (current) {
    globalThis.requestAnimationFrame?.(() => {
      tabs.scrollLeft = current.offsetLeft - (tabs.clientWidth - current.offsetWidth) / 2;
    });
  }
  const cleanup = MOUNTS[active.id](panelHost, context);
  return typeof cleanup === 'function' ? cleanup : undefined;
}
