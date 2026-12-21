/**
 * System Settings shell and Change Password screen.
 * Keeps all administrative settings cleanly separated from the Designer.
 */

import { el, renderBanner, clearNode } from '../core/dom.js';
import { t } from '../core/i18n.js';
import { api, ApiError } from '../core/api.js';
import { mountUsersSection } from './users.js';
import { mountInvitesSection } from './invites.js';
import { mountRolesSection } from './roles.js';
import { mountApplicationsSection } from './applications.js';
import { mountInstanceSection } from './instance.js';
import { mountUpdatesSection } from './updates.js';

const SECTIONS = [
  { id: 'users', href: '/settings/users', labelKey: 'ui.settings.tabUsers', mount: mountUsersSection },
  { id: 'invites', href: '/settings/invites', labelKey: 'ui.settings.tabInvites', mount: mountInvitesSection },
  { id: 'roles', href: '/settings/roles', labelKey: 'ui.settings.tabRoles', mount: mountRolesSection },
  { id: 'applications', href: '/settings/applications', labelKey: 'ui.settings.tabApplications', mount: mountApplicationsSection },
  { id: 'instance', href: '/settings/instance', labelKey: 'ui.settings.tabInstance', mount: mountInstanceSection },
  { id: 'updates', href: '/settings/updates', labelKey: 'ui.settings.tabUpdates', mount: mountUpdatesSection },
];

export function renderChangePasswordView({ notify, state }) {
  const errorHost = el('div');
  const setErr = (msg) => {
    clearNode(errorHost);
    if (msg) errorHost.appendChild(renderBanner({ type: 'error', text: msg }));
  };

  const currentInput = el('input', {
    id: 'cp-current',
    type: 'password',
    className: 'input',
    autocomplete: 'current-password',
    required: true,
    'data-testid': 'cp-current',
  });
  const nextInput = el('input', {
    id: 'cp-next',
    type: 'password',
    className: 'input',
    autocomplete: 'new-password',
    minlength: '12',
    required: true,
    'data-testid': 'cp-next',
  });
  const confirmInput = el('input', {
    id: 'cp-confirm',
    type: 'password',
    className: 'input',
    autocomplete: 'new-password',
    minlength: '12',
    required: true,
    'data-testid': 'cp-confirm',
  });
  const submitBtn = el('button', {
    type: 'submit',
    className: 'btn btn-primary',
    'data-testid': 'cp-submit',
    text: t('ui.common.save'),
  });

  const markDirty = () => {
    const dirty = Boolean(currentInput.value || nextInput.value || confirmInput.value);
    state.scoped.setDirty({ app: '_settings', model: 'account', object: 'password' }, dirty, t('ui.auth.changePasswordTitle'));
  };
  currentInput.addEventListener('input', markDirty);
  nextInput.addEventListener('input', markDirty);
  confirmInput.addEventListener('input', markDirty);

  const form = el('form', {
    className: 'form-stack',
    novalidate: true,
    onSubmit: async (event) => {
      event.preventDefault();
      setErr('');
      if (nextInput.value.length < 12) {
        setErr(t('ui.auth.passwordTooShort'));
        return;
      }
      if (nextInput.value !== confirmInput.value) {
        setErr(t('ui.auth.passwordMismatch'));
        return;
      }
      submitBtn.disabled = true;
      try {
        await api.post('/api/account/change-password', {
          currentPassword: currentInput.value,
          newPassword: nextInput.value,
        });
        currentInput.value = '';
        nextInput.value = '';
        confirmInput.value = '';
        state.scoped.clearDirtyFor({ app: '_settings', model: 'account', object: 'password' });
        notify('success', t('ui.auth.changePasswordSaved'));
      } catch (err) {
        setErr(err instanceof ApiError ? err.message : String(err));
      } finally {
        submitBtn.disabled = false;
      }
    },
  }, [
    errorHost,
    el('div', { className: 'field' }, [
      el('label', { for: 'cp-current', text: t('ui.auth.currentPassword') }),
      currentInput,
    ]),
    el('div', { className: 'field' }, [
      el('label', { for: 'cp-next', text: t('ui.auth.newPassword') }),
      nextInput,
    ]),
    el('div', { className: 'field' }, [
      el('label', { for: 'cp-confirm', text: t('ui.auth.confirmPassword') }),
      confirmInput,
    ]),
    el('div', { className: 'row-actions' }, [submitBtn]),
  ]);

  return el('div', { 'data-testid': 'view-change-password' }, [
    el('div', { className: 'page-header' }, [
      el('div', null, [
        el('p', { className: 'page-eyebrow', text: t('ui.settings.eyebrow') }),
        el('h1', { className: 'page-title', text: t('ui.auth.changePasswordTitle') }),
        el('p', { className: 'page-subtitle', text: t('ui.auth.changePasswordSubtitle') }),
      ]),
    ]),
    el('section', { className: 'card' }, [form]),
  ]);
}

export function mountSettingsView(container, context) {
  const sectionId = context.route.params.section || 'users';
  if (sectionId === 'password') {
    container.appendChild(renderChangePasswordView(context));
    return () => {
      context.state.scoped.clearDirtyFor({ app: '_settings', model: 'account', object: 'password' });
    };
  }

  const active = SECTIONS.find((s) => s.id === sectionId) || SECTIONS[0];

  const tabs = el('nav', {
    className: 'settings-tabs',
    'aria-label': t('ui.a11y.settingsNav'),
    'data-testid': 'settings-tabs',
  }, SECTIONS.map((sec) => el('a', {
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
        el('p', { className: 'page-eyebrow', text: t('ui.settings.eyebrow') }),
        el('h1', { className: 'page-title', text: t('ui.settings.title') }),
        el('p', { className: 'page-subtitle', text: t('ui.settings.subtitle') }),
      ]),
    ]),
    tabs,
    panelHost,
  ]);

  container.appendChild(wrapper);
  const cleanup = active.mount(panelHost, context);
  return typeof cleanup === 'function' ? cleanup : undefined;
}
