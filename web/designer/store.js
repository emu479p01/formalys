/**
 * Designer API client and live workspace state store.
 * Every call targets the real /api/designer/* endpoints.
 */

import { api } from '../core/api.js';

export function createDesignerStore() {
  const store = {
    loaded: false,
    loading: false,
    loadError: null,
    revision: '',
    apps: [],
    artifacts: [],
    catalog: emptyCatalog(),
    capabilities: null,
    artifactSchemas: new Map(),
    orphanTables: [],

    async load() {
      store.loading = true;
      store.loadError = null;
      try {
        const [artRes, capRes] = await Promise.all([
          api.get('/api/designer/artifacts?limit=5000'),
          api.get('/api/designer/capabilities').catch(() => null),
        ]);
        store.artifacts = Array.isArray(artRes?.artifacts) ? artRes.artifacts : [];
        store.apps = Array.isArray(artRes?.apps) ? artRes.apps : [];
        store.catalog = artRes?.catalog || emptyCatalog();
        store.revision = artRes?.revision || capRes?.revision || '';
        store.capabilities = capRes;
        store.artifactSchemas = indexSchemas(capRes?.schemas?.artifact);
        store.loaded = true;
        return store;
      } catch (err) {
        store.loadError = err;
        throw err;
      } finally {
        store.loading = false;
      }
    },

    getArtifact(kind, name, app = null, model = null) {
      return store.artifacts.find((entry) => {
        if (entry.kind !== kind || entry.name !== name) return false;
        if (kind === 'app') return true;
        if (app && entry.artifact?.app && entry.artifact.app !== app) return false;
        if (model && entry.artifact?.model && entry.artifact.model !== model) return false;
        return true;
      }) || null;
    },

    getSchemaForKind(kind) {
      return store.artifactSchemas.get(kind) || null;
    },

    canChangeExecutables() {
      return store.capabilities?.executableChanges === true;
    },

    async snapshot(app = '') {
      const qs = app ? `?app=${encodeURIComponent(app)}` : '';
      return api.get(`/api/designer/snapshot${qs}`);
    },

    async customization(baseKind, targetName, app) {
      const params = new URLSearchParams();
      if (app) params.set('app', app);
      const qs = params.toString() ? `?${params.toString()}` : '';
      return api.get(
        `/api/designer/customization/${encodeURIComponent(baseKind)}/${encodeURIComponent(targetName)}${qs}`,
      );
    },

    async validateChangeSet(changeSet) {
      return api.post('/api/designer/change-sets/validate', changeSet);
    },

    async applyChangeSet(previewId, { confirmHighRisk = false, confirmOlderVersion = false } = {}) {
      const res = await api.post('/api/designer/change-sets/apply', {
        previewId,
        confirmation: true,
        confirmHighRisk: Boolean(confirmHighRisk),
        ...(confirmOlderVersion ? { confirmOlderVersion: true } : {}),
      });
      await store.load();
      return res;
    },

    async saveModel(app, model, body) {
      const res = await api.put(
        `/api/designer/artifacts/model/${encodeURIComponent(app)}/${encodeURIComponent(model)}`,
        body,
      );
      await store.load();
      return res;
    },

    async deleteModel(app, model) {
      const res = await api.delete(
        `/api/designer/artifacts/model/${encodeURIComponent(app)}/${encodeURIComponent(model)}`,
      );
      await store.load();
      return res;
    },

    async purgeOrphan(table, confirmation) {
      const res = await api.post(
        `/api/designer/orphans/${encodeURIComponent(table)}/purge`,
        { confirmation },
      );
      store.orphanTables = store.orphanTables.filter((t) => t !== table);
      return res;
    },

    async reload() {
      const res = await api.post('/api/designer/reload', {});
      await store.load();
      return res;
    },

    async translationDiagnostics() {
      return api.get('/api/designer/translations/diagnostics');
    },

    async validateReport(artifact) {
      return api.post('/api/designer/reports/validate', { artifact });
    },

    rememberOrphansFromEffects(effects) {
      for (const eff of effects || []) {
        if (eff?.type === 'orphan-table' && eff.target) {
          if (!store.orphanTables.includes(eff.target)) {
            store.orphanTables.push(eff.target);
          }
        }
        if (eff?.type === 'create-table' && eff.target) {
          store.orphanTables = store.orphanTables.filter((t) => t !== eff.target);
        }
      }
    },
  };
  return store;
}

function emptyCatalog() {
  return {
    tables: [],
    enums: [],
    forms: [],
    menus: [],
    privileges: [],
    duties: [],
    roles: [],
    scripts: [],
    functions: [],
    reports: [],
    views: [],
    charts: [],
    dataEntities: [],
    translations: [],
  };
}

function indexSchemas(artifactSchema) {
  const map = new Map();
  const variants = artifactSchema?.anyOf || artifactSchema?.oneOf || [];
  for (const variant of variants) {
    const kind = variant?.properties?.kind?.const;
    if (kind) map.set(kind, variant);
  }
  return map;
}
