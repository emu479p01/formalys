/**
 * System Settings -> Email (SMTP).
 * Uses the 4 backend routes:
 *  - GET  /api/system/integrations/smtp
 *  - PUT  /api/system/integrations/smtp
 *  - POST /api/system/integrations/smtp/verify
 *  - POST /api/system/integrations/smtp/test
 */

import { el, clearNode, renderBanner } from '../core/dom.js';
import { t } from '../core/i18n.js';
import { api, ApiError } from '../core/api.js';

export function mountMailSection(container, { notify }) {
  let cancelled = false;
  const statusHost = el('div');
  const formHost = el('div', { className: 'form-stack' });

  const setBanner = (type, text) => {
    clearNode(statusHost);
    if (text) statusHost.appendChild(renderBanner({ type, text }));
  };

  function renderForm(data = {}) {
    clearNode(formHost);

    const hostInput = el('input', {
      id: 'mail-host',
      type: 'text',
      className: 'input',
      value: data.host || '',
      placeholder: t('ui.settings.mail.hostPlaceholder'),
      'data-testid': 'mail-host',
    });
    const portInput = el('input', {
      id: 'mail-port',
      type: 'number',
      min: '1',
      max: '65535',
      className: 'input',
      value: String(data.port || 587),
      'data-testid': 'mail-port',
    });
    const secureInput = el('input', {
      id: 'mail-secure',
      type: 'checkbox',
      checked: Boolean(data.secure),
      'data-testid': 'mail-secure',
    });
    const usernameInput = el('input', {
      id: 'mail-username',
      type: 'text',
      className: 'input',
      value: data.username || '',
      'data-testid': 'mail-username',
    });
    const passwordInput = el('input', {
      id: 'mail-password',
      type: 'password',
      className: 'input',
      autocomplete: 'new-password',
      placeholder: data.passwordConfigured
        ? t('ui.settings.mail.passwordSavedPlaceholder')
        : t('ui.settings.mail.passwordPlaceholder'),
      'data-testid': 'mail-password',
    });
    const fromAddrInput = el('input', {
      id: 'mail-from-address',
      type: 'email',
      className: 'input',
      value: data.fromAddress || '',
      placeholder: t('ui.settings.mail.fromAddressPlaceholder'),
      'data-testid': 'mail-from-address',
    });
    const fromNameInput = el('input', {
      id: 'mail-from-name',
      type: 'text',
      className: 'input',
      value: data.fromName || '',
      placeholder: t('ui.settings.mail.fromNamePlaceholder'),
      'data-testid': 'mail-from-name',
    });

    const saveBtn = el('button', {
      type: 'submit',
      className: 'btn btn-primary btn-sm',
      'data-testid': 'mail-save-btn',
      text: t('ui.common.save'),
    });

    const verifyBtn = el('button', {
      type: 'button',
      className: 'btn btn-sm',
      'data-testid': 'mail-verify-btn',
      text: t('ui.settings.mail.verifyBtn'),
      onClick: async () => {
        setBanner('', '');
        verifyBtn.disabled = true;
        try {
          await api.post('/api/system/integrations/smtp/verify', {});
          setBanner('success', t('ui.settings.mail.verifyOk'));
          notify?.('success', t('ui.settings.mail.verifyOk'));
        } catch (err) {
          setBanner('error', err instanceof ApiError ? err.message : String(err));
        } finally {
          verifyBtn.disabled = false;
        }
      },
    });

    const form = el('form', {
      className: 'form-stack',
      novalidate: true,
      onSubmit: async (event) => {
        event.preventDefault();
        setBanner('', '');
        const host = hostInput.value.trim();
        const fromAddress = fromAddrInput.value.trim();
        if (!host || !fromAddress) {
          setBanner('warning', t('ui.settings.mail.requiredFields'));
          return;
        }
        const portVal = Number(portInput.value || 587);
        const payload = {
          host,
          port: Number.isInteger(portVal) && portVal > 0 && portVal <= 65535 ? portVal : 587,
          secure: secureInput.checked,
          username: usernameInput.value.trim(),
          fromAddress,
          fromName: fromNameInput.value.trim(),
        };
        if (passwordInput.value) {
          payload.password = passwordInput.value;
        }
        saveBtn.disabled = true;
        try {
          const saved = await api.put('/api/system/integrations/smtp', payload);
          setBanner('success', t('ui.settings.mail.savedOk'));
          notify?.('success', t('ui.settings.mail.savedOk'));
          renderForm(saved || payload);
        } catch (err) {
          setBanner('error', err instanceof ApiError ? err.message : String(err));
          saveBtn.disabled = false;
        }
      },
    }, [
      el('div', { className: 'form-grid' }, [
        el('div', { className: 'field' }, [
          el('label', { for: 'mail-host', text: t('ui.settings.mail.hostLabel') }),
          hostInput,
        ]),
        el('div', { className: 'field' }, [
          el('label', { for: 'mail-port', text: t('ui.settings.mail.portLabel') }),
          portInput,
        ]),
      ]),
      el('label', { className: 'checkbox-row', for: 'mail-secure' }, [
        secureInput,
        el('span', { text: t('ui.settings.mail.secureLabel') }),
      ]),
      el('div', { className: 'form-grid' }, [
        el('div', { className: 'field' }, [
          el('label', { for: 'mail-username', text: t('ui.settings.mail.usernameLabel') }),
          usernameInput,
        ]),
        el('div', { className: 'field' }, [
          el('label', { for: 'mail-password', text: t('ui.settings.mail.passwordLabel') }),
          passwordInput,
        ]),
      ]),
      el('div', { className: 'form-grid' }, [
        el('div', { className: 'field' }, [
          el('label', { for: 'mail-from-address', text: t('ui.settings.mail.fromAddressLabel') }),
          fromAddrInput,
        ]),
        el('div', { className: 'field' }, [
          el('label', { for: 'mail-from-name', text: t('ui.settings.mail.fromNameLabel') }),
          fromNameInput,
        ]),
      ]),
      el('div', { className: 'row-actions' }, [saveBtn, verifyBtn]),
    ]);

    const testToInput = el('input', {
      id: 'mail-test-to',
      type: 'email',
      className: 'input',
      placeholder: t('ui.settings.mail.testToPlaceholder'),
      'data-testid': 'mail-test-to',
    });
    const testBtn = el('button', {
      type: 'button',
      className: 'btn btn-sm',
      'data-testid': 'mail-test-btn',
      text: t('ui.settings.mail.testBtn'),
      onClick: async () => {
        setBanner('', '');
        const to = testToInput.value.trim();
        if (!to) {
          setBanner('warning', t('ui.settings.mail.testToRequired'));
          return;
        }
        testBtn.disabled = true;
        try {
          await api.post('/api/system/integrations/smtp/test', { to });
          setBanner('success', t('ui.settings.mail.testOk'));
          notify?.('success', t('ui.settings.mail.testOk'));
        } catch (err) {
          setBanner('error', err instanceof ApiError ? err.message : String(err));
        } finally {
          testBtn.disabled = false;
        }
      },
    });

    formHost.appendChild(
      el('p', {
        className: 'muted-text',
        text: data.configured ? t('ui.settings.mail.statusConfigured') : t('ui.settings.mail.statusNotConfigured'),
      }),
    );
    formHost.appendChild(form);
    formHost.appendChild(el('hr', { className: 'section-divider' }));
    formHost.appendChild(
      el('div', { className: 'form-stack' }, [
        el('h3', { className: 'review-subheading', text: t('ui.settings.mail.testHeading') }),
        el('div', { className: 'field' }, [
          el('label', { for: 'mail-test-to', text: t('ui.settings.mail.testToLabel') }),
          testToInput,
        ]),
        el('div', { className: 'row-actions' }, [testBtn]),
      ]),
    );
  }

  async function load() {
    setBanner('', '');
    clearNode(formHost);
    formHost.appendChild(el('p', { className: 'muted-text', text: t('ui.common.loading') }));
    try {
      const data = await api.get('/api/system/integrations/smtp');
      if (cancelled) return;
      renderForm(data || {});
    } catch (err) {
      if (cancelled) return;
      clearNode(formHost);
      setBanner('error', err instanceof ApiError ? err.message : String(err));
    }
  }

  container.appendChild(
    el('section', { className: 'card', 'data-testid': 'settings-mail-card' }, [
      el('div', { className: 'page-header' }, [
        el('div', null, [
          el('h2', { className: 'card-title', text: t('ui.settings.mail.title') }),
          el('p', { className: 'card-desc', text: t('ui.settings.mail.desc') }),
        ]),
        el('button', { type: 'button', className: 'btn btn-sm', text: t('ui.common.refresh'), onClick: load }),
      ]),
      statusHost,
      formHost,
    ]),
  );

  void load();
  return () => { cancelled = true; };
}
