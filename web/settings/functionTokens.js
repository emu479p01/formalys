/**
 * System Settings -> Function Tokens (/settings/function-tokens, Master Admin only).
 * The View Tokens section with functions and a run-as account.
 * Uses GET and POST /api/system/function-tokens and POST /api/system/function-tokens/{id}/revoke.
 */

import { el, renderBanner } from '../core/dom.js';
import { t } from '../core/i18n.js';
import { mountTokenSection } from './viewTokens.js';

/** Words that differ from View Tokens; the rest is shared. */
const OWN = new Set([
  'intro', 'ownerOnly', 'createTitle', 'rights', 'search', 'noItems', 'noMatch',
  'colFunctions', 'colRunAs',
]);

/** The run-as account, with nothing chosen at first. */
function runAsField(listed) {
  const accounts = listed?.accounts ?? [];
  const warning = el('div', { hidden: true, 'data-testid': 'token-run-as-warning' }, [
    renderBanner({ type: 'warning', text: t('ui.settings.functionTokens.runAsSelfWarning') }),
  ]);
  const select = el('select', {
    id: 'token-run-as', className: 'select', 'data-testid': 'token-run-as',
    onChange: () => {
      warning.hidden = !accounts.some((a) => a.self && String(a.id) === select.value);
    },
  }, [
    el('option', { value: '', text: t('ui.settings.functionTokens.runAsChoose') }),
    ...accounts.map((a) => el('option', {
      value: String(a.id),
      text: a.self ? t('ui.settings.functionTokens.runAsSelf', { email: a.email }) : a.email,
    })),
  ]);
  select.value = '';
  return {
    node: el('div', { className: 'field' }, [
      el('label', { for: 'token-run-as', text: t('ui.settings.functionTokens.runAs') }),
      select,
      warning,
    ]),
    missing: () => (select.value ? '' : t('ui.settings.functionTokens.runAsRequired')),
    body: () => ({ runAs: Number(select.value) }),
  };
}

const FUNCTION_TOKENS = {
  url: '/api/system/function-tokens',
  slug: 'function-tokens',
  titleKey: 'ui.settings.tabFunctionTokens',
  item: 'function',
  field: 'functions',
  words: (name) => `ui.settings.${OWN.has(name) ? 'functionTokens' : 'viewTokens'}.${name}`,
  columns: ['colFunctions', 'colRunAs'],
  cells: (token) => [token.runAs?.email ?? '—'],
  // The choices come with the list.
  waits: true,
  items: ({ listed }) => listed?.functions ?? [],
  extra: runAsField,
};

export function mountFunctionTokensSection(container, context) {
  return mountTokenSection(FUNCTION_TOKENS, container, context);
}
