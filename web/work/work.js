/**
 * Formalys Work area registration (`registerArea('work', ...)`).
 * Routes:
 *   /app/:app                  -> app overview (menus, recent, favourites)
 *   /app/:app/form/:form       -> list page
 *   /app/:app/form/:form/:id   -> form page (`new` or numeric ID)
 *   /action/:name              -> Part 2 function action page
 *   /report/:name              -> Part 2 report launch page
 */

import { registerArea } from '../core/registry.js';
import { el } from '../core/dom.js';
import { t } from '../core/i18n.js';
import { flattenMenuLeaves } from '../core/nav.js';
import { mountListPage } from './listPage.js';
import { mountFormPage } from './formPage.js';
import { renderActionPage, renderReportLaunchPage } from './part2.js';

function renderAppOverview(container, context) {
  const { route, state } = context;
  const appName = route.params.app;
  const app = (state.meta?.apps || []).find((a) => a && a.name === appName) || null;
  if (!app) {
    container.appendChild(
      el('section', { className: 'state-panel', role: 'alert', 'data-testid': 'work-state-no-permission' }, [
        el('h1', { text: t('ui.work.states.noPermissionTitle') }),
        el('p', { text: t('ui.work.states.noPermissionDesc') }),
        el('div', { className: 'state-panel-actions' }, [
          el('a', { href: '/', className: 'btn btn-primary', 'data-nav': 'true', text: t('ui.area.backHome') }),
        ]),
      ]),
    );
    return;
  }

  const leaves = flattenMenuLeaves(app);
  const root = el('div', { className: 'form-stack', 'data-testid': 'view-work-app' }, [
    el('div', { className: 'page-header' }, [
      el('div', null, [
        el('p', { className: 'page-eyebrow', text: t('ui.area.workTitle') }),
        el('h1', { className: 'page-title', text: app.label || app.name }),
      ]),
    ]),
  ]);

  if (leaves.length === 0) {
    const isMasterAdmin = Boolean(state.user?.isMasterAdmin);
    root.appendChild(
      el('section', {
        className: 'state-panel',
        'data-testid': isMasterAdmin ? 'work-app-empty' : 'work-app-no-role-screen',
      }, [
        el('h2', {
          text: isMasterAdmin
            ? t('ui.work.states.noMenusTitle')
            : t('ui.work.states.noRoleScreenTitle'),
        }),
        el('p', {
          text: isMasterAdmin
            ? t('ui.work.states.noMenusDesc')
            : t('ui.work.states.noRoleScreenDesc'),
        }),
      ]),
    );
  } else {
    root.appendChild(
      el('div', { className: 'app-grid' }, leaves.map((leaf) =>
        el('a', {
          href: leaf.href,
          className: 'app-card work-menu-card',
          'data-nav': 'true',
          'data-testid': `work-menu-item-${leaf.itemId}`,
        }, [
          el('h2', { className: 'app-card-title', text: leaf.label }),
        ]),
      )),
    );
  }

  container.appendChild(root);
}

registerArea('work', {
  mount(container, context) {
    const { route, state, notify } = context;
    if (route.name === 'work-app') {
      renderAppOverview(container, context);
      return;
    }
    if (route.name === 'work-form') {
      return mountListPage(container, context);
    }
    if (route.name === 'work-record') {
      return mountFormPage(container, context);
    }
    if (route.name === 'work-action') {
      container.appendChild(
        renderActionPage({
          functionName: route.params.name,
          tables: state.meta?.tables || [],
          enums: state.meta?.enums || [],
        }),
      );
      return;
    }
    if (route.name === 'work-report') {
      container.appendChild(
        renderReportLaunchPage({
          reportName: route.params.name,
          reports: state.meta?.reports || [],
          tables: state.meta?.tables || [],
          enums: state.meta?.enums || [],
          query: route.query,
        }),
      );
      return;
    }
    renderAppOverview(container, context);
  },
});
