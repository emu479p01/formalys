/**
 * System Settings shell and My Account / Change Password mounting.
 * Keeps all administrative settings cleanly separated from the Designer.
 */

import { el } from '../core/dom.js';
import { t } from '../core/i18n.js';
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

const ALL_SECTIONS = [
  { id: 'users', href: '/settings/users', labelKey: 'ui.settings.tabUsers', mount: mountUsersSection },
  { id: 'invites', href: '/settings/invites', labelKey: 'ui.settings.tabInvites', mount: mountInvitesSection },
  { id: 'roles', href: '/settings/roles', labelKey: 'ui.settings.tabRoles', mount: mountRolesSection },
  { id: 'sign-in', href: '/settings/sign-in', labelKey: 'ui.settings.tabSignIn', mount: mountSignInSection, masterAdminOnly: true },
  { id: 'mail', href: '/settings/mail', labelKey: 'ui.settings.tabMail', mount: mountMailSection, masterAdminOnly: true },
  { id: 'data', href: '/settings/data', labelKey: 'ui.settings.tabData', mount: mountDataSection, masterAdminOnly: true },
  { id: 'applications', href: '/settings/applications', labelKey: 'ui.settings.tabApplications', mount: mountApplicationsSection },
  { id: 'instance', href: '/settings/instance', labelKey: 'ui.settings.tabInstance', mount: mountInstanceSection },
  { id: 'view-tokens', href: '/settings/view-tokens', labelKey: 'ui.settings.tabViewTokens', mount: mountViewTokensSection, masterAdminOnly: true },
  { id: 'backups', href: '/settings/backups', labelKey: 'ui.settings.tabBackups', mount: mountBackupsSection, masterAdminOnly: true },
  { id: 'updates', href: '/settings/updates', labelKey: 'ui.settings.tabUpdates', mount: mountUpdatesSection },
  { id: 'ai', href: '/settings/ai', labelKey: 'ui.settings.tabAi', mount: mountAiSettingsSection, masterAdminOnly: true },
  { id: 'ai-data', href: '/settings/ai-data', labelKey: 'ui.settings.tabAiData', mount: mountAiDataSection, masterAdminOnly: true },
];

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

  const isMasterAdmin = Boolean(context.state.user?.isMasterAdmin);
  const visibleSections = ALL_SECTIONS.filter((sec) => !sec.masterAdminOnly || isMasterAdmin);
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
  const current = tabs.querySelector?.('[aria-current="page"]');
  if (current) tabs.scrollLeft = current.offsetLeft - (tabs.clientWidth - current.offsetWidth) / 2;
  const cleanup = active.mount(panelHost, context);
  return typeof cleanup === 'function' ? cleanup : undefined;
}
