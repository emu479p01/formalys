/**
 * Pure metadata helpers for the Formalys 1.0.0 Designer (all 27 artifact kinds).
 * Mirrors the exact prefix, layer, canonical extension name, and schema conventions
 * implemented in src/meta/types.rs and EMU-schema.json.
 */

import { t } from '../core/i18n.js';

export const LAYERS = ['SYS', 'ISV', 'LOC', 'DEV', 'CUS'];

export const LAYER_ORDER = Object.fromEntries(LAYERS.map((l, i) => [l, i]));

export const VALID_FIELD_NAME_RE = /^[A-Za-z_][A-Za-z0-9_.-]*$/;

export const ICON_NAMES = [
  'app',
  'grid',
  'users',
  'settings',
  'database',
  'table',
  'chart',
  'shield',
  'wrench',
  'file',
];

export const FIELD_TYPES = [
  'string',
  'int',
  'real',
  'boolean',
  'date',
  'datetime',
  'enum',
  'reference',
];

export const ON_DELETE_ACTIONS = ['restrict', 'cascade', 'setNull'];

export const SYSTEM_FIELDS = [
  'id',
  'createdAt',
  'createdBy',
  'modifiedAt',
  'modifiedBy',
];

export const CHART_TYPES = ['bar', 'line', 'pie', 'donut', 'kpi'];

export const EXECUTION_MODES = ['transactional', 'async'];

export const REPORT_BAND_KINDS = [
  'pageHeader',
  'header',
  'detail',
  'footer',
  'pageFooter',
];

export const BASE_KINDS = [
  'app',
  'table',
  'enum',
  'form',
  'menu',
  'privilege',
  'duty',
  'role',
  'translation',
  'dataEntity',
  'script',
  'function',
  'view',
  'chart',
  'report',
];

export const EXTENSION_KINDS = [
  'tableExtension',
  'enumExtension',
  'formExtension',
  'menuExtension',
  'privilegeExtension',
  'dutyExtension',
  'roleExtension',
  'dataEntityExtension',
  'scriptExtension',
  'functionExtension',
  'viewExtension',
  'chartExtension',
];

export const ARTIFACT_KINDS = [...BASE_KINDS, ...EXTENSION_KINDS];

/**
 * 6 plain-language categories for creating any of the 26 non-app artifact kinds.
 */
export const KIND_GROUPS = [
  {
    id: 'data',
    labelKey: 'ui.designer.kindGroup.data',
    base: ['table', 'enum', 'view', 'dataEntity'],
    extensions: ['tableExtension', 'enumExtension', 'viewExtension', 'dataEntityExtension'],
  },
  {
    id: 'pages',
    labelKey: 'ui.designer.kindGroup.pages',
    base: ['form'],
    extensions: ['formExtension'],
  },
  {
    id: 'navigation',
    labelKey: 'ui.designer.kindGroup.navigation',
    base: ['menu'],
    extensions: ['menuExtension'],
  },
  {
    id: 'access',
    labelKey: 'ui.designer.kindGroup.access',
    base: ['role', 'duty', 'privilege'],
    extensions: ['roleExtension', 'dutyExtension', 'privilegeExtension'],
  },
  {
    id: 'logic',
    labelKey: 'ui.designer.kindGroup.logic',
    base: ['function', 'script', 'translation'],
    extensions: ['functionExtension', 'scriptExtension'],
  },
  {
    id: 'reports',
    labelKey: 'ui.designer.kindGroup.reports',
    base: ['report', 'chart'],
    extensions: ['chartExtension'],
  },
];

export const EXECUTABLE_KINDS = new Set([
  'script',
  'scriptExtension',
  'function',
  'functionExtension',
]);

export const SECURITY_KINDS = new Set([
  'role',
  'duty',
  'privilege',
  'roleExtension',
  'dutyExtension',
  'privilegeExtension',
]);

export const EXT_TARGET_FIELD = {
  tableExtension: 'table',
  enumExtension: 'enum',
  formExtension: 'form',
  menuExtension: 'menu',
  privilegeExtension: 'privilege',
  dutyExtension: 'duty',
  roleExtension: 'role',
  dataEntityExtension: 'dataEntity',
  scriptExtension: 'script',
  functionExtension: 'function',
  viewExtension: 'view',
  chartExtension: 'chart',
};

export const BASE_KIND_FOR_EXT = {
  tableExtension: 'table',
  enumExtension: 'enum',
  formExtension: 'form',
  menuExtension: 'menu',
  privilegeExtension: 'privilege',
  dutyExtension: 'duty',
  roleExtension: 'role',
  dataEntityExtension: 'dataEntity',
  scriptExtension: 'script',
  functionExtension: 'function',
  viewExtension: 'view',
  chartExtension: 'chart',
};

export const CATALOG_KEY_FOR_KIND = {
  table: 'tables',
  enum: 'enums',
  form: 'forms',
  menu: 'menus',
  privilege: 'privileges',
  duty: 'duties',
  role: 'roles',
  script: 'scripts',
  function: 'functions',
  report: 'reports',
  view: 'views',
  chart: 'charts',
  dataEntity: 'dataEntities',
  translation: 'translations',
};

export const KIND_BADGE_MAP = {
  app: 'APP',
  table: 'TBL',
  enum: 'ENM',
  form: 'FRM',
  menu: 'MNU',
  privilege: 'PRV',
  duty: 'DTY',
  role: 'ROL',
  translation: 'TRN',
  dataEntity: 'ENT',
  script: 'SCR',
  function: 'FNC',
  view: 'VIW',
  chart: 'CHT',
  report: 'RPT',
  tableExtension: '+TBL',
  enumExtension: '+ENM',
  formExtension: '+FRM',
  menuExtension: '+MNU',
  privilegeExtension: '+PRV',
  dutyExtension: '+DTY',
  roleExtension: '+ROL',
  dataEntityExtension: '+ENT',
  scriptExtension: '+SCR',
  functionExtension: '+FNC',
  viewExtension: '+VIW',
  chartExtension: '+CHT',
};

export function kindLabel(kind, translateFn) {
  const key = `ui.designer.kind.${kind}`;
  const resolved = translateFn(key);
  return resolved === key ? String(kind || '') : resolved;
}

export function isExtensionKind(kind) {
  return Object.prototype.hasOwnProperty.call(EXT_TARGET_FIELD, kind);
}

export function isExecutableKind(kind) {
  return EXECUTABLE_KINDS.has(kind);
}

export function isSecurityKind(kind) {
  return SECURITY_KINDS.has(kind);
}

export function isValidFieldName(name) {
  return VALID_FIELD_NAME_RE.test(String(name || '').trim());
}

export function metadataNamePart(value) {
  return String(value || '').replace(/[^a-zA-Z0-9]/g, '');
}

/**
 * Matches Rust `app_name_prefix`: "system" -> "FW", otherwise alphanumeric root segment uppercased.
 */
export function appPrefix(app) {
  if (app === 'system') return 'FW';
  const root = String(app || '').split('.')[0] || '';
  return metadataNamePart(root).toUpperCase();
}

export function namePrefix(app) {
  const p = appPrefix(app);
  return p ? `${p}_` : '';
}

/**
 * Ensures a technical artifact name carries the app prefix without ever double-prefixing.
 */
export function ensureAppPrefix(app, rawName) {
  const trimmed = String(rawName || '').trim();
  const prefix = namePrefix(app);
  if (!trimmed || !prefix) return trimmed;
  if (trimmed.startsWith(prefix)) return trimmed;
  return `${prefix}${trimmed}`;
}

/**
 * Canonical extension name: `{APP}_{cleanModel}_{target}_Extension`.
 */
export function canonicalExtensionName(app, model, target) {
  if (!app || !model || !target) return '';
  return `${appPrefix(app)}_${metadataNamePart(model)}_${target}_Extension`;
}

export function canExtendLayer(sourceLayer, targetLayer) {
  const src = LAYER_ORDER[sourceLayer] ?? 0;
  const tgt = LAYER_ORDER[targetLayer || 'SYS'] ?? 0;
  return src > tgt;
}

/**
 * Converts a human label into a PascalCase ASCII identifier stem.
 */
export function labelToPascal(label) {
  const words = String(label || '')
    .normalize('NFKD')
    .replace(/[\u0300-\u036f]/g, '')
    .split(/[^a-zA-Z0-9]+/)
    .filter(Boolean);
  if (words.length === 0) return '';
  const joined = words
    .map((w) => w.charAt(0).toUpperCase() + w.slice(1))
    .join('');
  return /^[0-9]/.test(joined) ? `Item${joined}` : joined;
}

/**
 * Suggests a valid lowercase app slug from a human display name.
 */
export function suggestSlugFromLabel(label) {
  const slug = String(label || '')
    .normalize('NFKD')
    .replace(/[\u0300-\u036f]/g, '')
    .toLowerCase()
    .replace(/[^a-z0-9]+/g, '-')
    .replace(/^-+|-+$/g, '')
    .slice(0, 40);
  if (!slug) return '';
  return /^[a-z]/.test(slug) ? slug : `app-${slug}`;
}

/**
 * Suggests a valid camelCase technical field name from a human field label.
 */
export function suggestFieldNameFromLabel(label) {
  const pascal = labelToPascal(label);
  if (!pascal) return '';
  const camel = pascal.charAt(0).toLowerCase() + pascal.slice(1);
  return VALID_FIELD_NAME_RE.test(camel) ? camel : '';
}

const KIND_DEFAULT_SUFFIX = {
  form: 'Form',
  menu: 'Menu',
  view: 'View',
  chart: 'Chart',
  report: 'Report',
  dataEntity: 'Entity',
  privilege: 'Privilege',
  duty: 'Duty',
  role: 'Role',
  script: 'Script',
};

/**
 * Suggests a valid prefixed technical name from a business label (C9).
 * Never requires the user to type the app prefix manually.
 */
export function suggestTechnicalNameFromLabel(kind, label, app, model = '', target = '') {
  if (kind === 'app') return suggestSlugFromLabel(label);
  if (isExtensionKind(kind)) {
    return target ? canonicalExtensionName(app, model, target) : namePrefix(app);
  }
  const stem = labelToPascal(label);
  const prefix = namePrefix(app);
  if (!stem) return '';
  const suffix = KIND_DEFAULT_SUFFIX[kind] || '';
  const withSuffix = suffix && !stem.toLowerCase().endsWith(suffix.toLowerCase())
    ? `${stem}${suffix}`
    : stem;
  return `${prefix}${withSuffix}`;
}

export function suggestArtifactName(kind, app, model = '', target = '') {
  if (kind === 'app') return '';
  if (isExtensionKind(kind)) {
    return target ? canonicalExtensionName(app, model, target) : namePrefix(app);
  }
  return namePrefix(app);
}

export function stableId(prefix = 'el') {
  return `${prefix}-${Date.now().toString(36)}-${Math.random().toString(36).slice(2, 6)}`;
}

/**
 * Creates a schema-valid starter draft for any of the 27 artifact kinds.
 */
export function blankArtifact(kind, { app = '', model = '', layer = 'DEV', target = '' } = {}) {
  const placement = kind === 'app' ? {} : { app, model, layer };
  const extName = isExtensionKind(kind) && target ? canonicalExtensionName(app, model, target) : '';

  switch (kind) {
    case 'app':
      return {
        kind: 'app',
        name: '',
        label: '',
        defaultLocale: 'en',
        icon: 'app',
        dependsOn: [],
        models: [{ name: 'core', label: 'Core', layer: 'DEV' }],
      };
    case 'table':
      return {
        kind: 'table',
        name: '',
        ...placement,
        label: '',
        titleField: 'name',
        fields: [{ name: 'name', type: 'string', label: 'Name', mandatory: true }],
        indexes: [],
      };
    case 'enum':
      return {
        kind: 'enum',
        name: '',
        ...placement,
        label: '',
        values: [{ name: 'Draft', value: 0, label: 'Draft' }],
      };
    case 'form':
      return {
        kind: 'form',
        name: '',
        ...placement,
        label: '',
        table: '',
        listFields: [],
        filterFields: [],
        groups: [{ id: stableId('grp'), label: 'Details', fields: [] }],
        actions: [],
        charts: [],
        lines: [],
      };
    case 'menu':
      return {
        kind: 'menu',
        name: '',
        ...placement,
        label: '',
        items: [],
      };
    case 'privilege':
      return {
        kind: 'privilege',
        name: '',
        ...placement,
        label: '',
        tablePermissions: [],
        forms: [],
        functions: [],
        reports: [],
        views: [],
      };
    case 'duty':
      return {
        kind: 'duty',
        name: '',
        ...placement,
        label: '',
        privileges: [],
      };
    case 'role':
      return {
        kind: 'role',
        name: '',
        ...placement,
        label: '',
        duties: [],
        privileges: [],
      };
    case 'translation':
      return {
        kind: 'translation',
        name: '',
        ...placement,
        label: '',
        locale: 'en',
        resources: {},
      };
    case 'dataEntity':
      return {
        kind: 'dataEntity',
        name: '',
        ...placement,
        label: '',
        rootTable: '',
        businessKey: [],
        fields: [],
        lines: [],
        archiveEligible: false,
      };
    case 'script':
      return {
        kind: 'script',
        name: '',
        ...placement,
        label: '',
        code: '// Register table hooks and events\n// kernel.events.on("TABLE", "onInserting", (e) => {});\n',
      };
    case 'function':
      return {
        kind: 'function',
        name: '',
        ...placement,
        label: '',
        executionMode: 'transactional',
        privileges: [],
        code: '// Function body: (ctx, args, kernel, services)\nreturn { ok: true };\n',
      };
    case 'view':
      return {
        kind: 'view',
        name: '',
        ...placement,
        label: '',
        source: { table: '', alias: 't' },
        joins: [],
        columns: [{ name: 'id', label: 'ID', expression: { type: 'field', ref: 't.id' } }],
        parameters: [],
        filters: [],
        groupBy: [],
        orderBy: [],
      };
    case 'chart':
      return {
        kind: 'chart',
        name: '',
        ...placement,
        label: '',
        type: 'bar',
        view: '',
        dimension: '',
        measures: [{ field: '', label: '' }],
        legend: true,
        stacked: false,
      };
    case 'report':
      return {
        kind: 'report',
        name: '',
        ...placement,
        label: '',
        dataSource: '',
        defaultFont: 'NotoSansThai',
        layoutVersion: 2,
        designUnit: 'cm',
        page: { size: 'A4', orientation: 'portrait', margins: [20, 20, 20, 20] },
        bands: [
          { kind: 'header', height: 24, elements: [{ id: stableId('el'), type: 'text', text: t('ui.designer.kind.report'), x: 0, y: 0, width: 120, height: 10 }] },
          { kind: 'detail', height: 12, elements: [] },
        ],
        lineSources: [],
        parameters: [],
        privileges: [],
      };
    case 'tableExtension':
      return { kind, name: extName, ...placement, label: '', table: target, fields: [], indexes: [], fieldOverrides: [] };
    case 'enumExtension':
      return { kind, name: extName, ...placement, label: '', enum: target, values: [], valueOverrides: [] };
    case 'formExtension':
      return { kind, name: extName, ...placement, label: '', form: target, listFields: [], filterFields: [], groups: [], charts: [], actions: [], lines: [], lineOverrides: [], elementOverrides: [] };
    case 'menuExtension':
      return { kind, name: extName, ...placement, label: '', menu: target, items: [], insertions: [], itemOverrides: [] };
    case 'privilegeExtension':
      return { kind, name: extName, ...placement, label: '', privilege: target, tablePermissions: [], forms: [], functions: [], reports: [], views: [] };
    case 'dutyExtension':
      return { kind, name: extName, ...placement, label: '', duty: target, privileges: [] };
    case 'roleExtension':
      return { kind, name: extName, ...placement, label: '', role: target, duties: [], privileges: [] };
    case 'dataEntityExtension':
      return { kind, name: extName, ...placement, label: '', dataEntity: target };
    case 'scriptExtension':
      return { kind, name: extName, ...placement, label: '', script: target, code: '// Extension script\n' };
    case 'functionExtension':
      return { kind, name: extName, ...placement, label: '', function: target, code: 'return next(args);\n' };
    case 'viewExtension':
      return { kind, name: extName, ...placement, label: '', view: target, joins: [], columns: [], filters: [], orderBy: [], columnOverrides: [] };
    case 'chartExtension':
      return { kind, name: extName, ...placement, label: '', chart: target, measures: [], measureOverrides: [] };
    default:
      return { kind, name: '', ...placement };
  }
}

/**
 * Non-mutating render proxy so Design editors can read rendering defaults for missing
 * optional arrays/objects WITHOUT writing those defaults into the underlying draft.
 * Only when a user action mutates a lazy array (push/splice/etc.) or assigns a property
 * is that key materialized on `rawDraft` (Finding 3).
 */
const ARRAY_MUTATORS = new Set(['push', 'pop', 'shift', 'unshift', 'splice', 'sort', 'reverse', 'fill', 'copyWithin']);

export function createRenderDraft(rawDraft, { arrays = [], objects = {} } = {}) {
  if (!rawDraft || typeof rawDraft !== 'object') return rawDraft;
  const arraySet = new Set(arrays);
  const lazyArrays = new Map();
  const lazyObjects = new Map();

  function makeLazyArray(prop) {
    if (lazyArrays.has(prop)) return lazyArrays.get(prop);
    const backing = [];
    const arrProxy = new Proxy(backing, {
      get(target, key, receiver) {
        if (typeof key === 'string' && ARRAY_MUTATORS.has(key)) {
          return (...args) => {
            if (!Array.isArray(rawDraft[prop])) rawDraft[prop] = [];
            return Array.prototype[key].apply(rawDraft[prop], args);
          };
        }
        if (Array.isArray(rawDraft[prop])) {
          return Reflect.get(rawDraft[prop], key, rawDraft[prop]);
        }
        return Reflect.get(target, key, receiver);
      },
      set(target, key, value) {
        if (!Array.isArray(rawDraft[prop])) rawDraft[prop] = [];
        return Reflect.set(rawDraft[prop], key, value);
      },
    });
    lazyArrays.set(prop, arrProxy);
    return arrProxy;
  }

  function makeLazyObject(prop, defaultFactory) {
    if (lazyObjects.has(prop)) return lazyObjects.get(prop);
    const fallback = typeof defaultFactory === 'function' ? defaultFactory() : JSON.parse(JSON.stringify(defaultFactory));
    const objProxy = new Proxy(fallback, {
      get(target, key) {
        const active = rawDraft[prop] && typeof rawDraft[prop] === 'object' ? rawDraft[prop] : target;
        return Reflect.get(active, key, active);
      },
      set(target, key, value) {
        if (!rawDraft[prop] || typeof rawDraft[prop] !== 'object') {
          rawDraft[prop] = typeof defaultFactory === 'function' ? defaultFactory() : JSON.parse(JSON.stringify(defaultFactory));
        }
        return Reflect.set(rawDraft[prop], key, value);
      },
    });
    lazyObjects.set(prop, objProxy);
    return objProxy;
  }

  return new Proxy(rawDraft, {
    get(target, prop, receiver) {
      if (prop === '__rawDraft') return rawDraft;
      if (arraySet.has(prop) && !Array.isArray(target[prop])) {
        return makeLazyArray(prop);
      }
      if (Object.prototype.hasOwnProperty.call(objects, prop) && (!target[prop] || typeof target[prop] !== 'object')) {
        return makeLazyObject(prop, objects[prop]);
      }
      return Reflect.get(target, prop, receiver);
    },
    set(target, prop, value, receiver) {
      return Reflect.set(target, prop, value, receiver);
    },
  });
}

/**
 * Prepares a draft for `/api/designer/change-sets/validate` WITHOUT stripping or
 * altering any untouched valid properties (Finding 3 + P12 #2 invariant).
 */
export function prepareArtifactForSave(raw, { app, model, layer, isNew = false } = {}) {
  const source = raw?.__rawDraft || raw;
  const copy = JSON.parse(JSON.stringify(source));

  if (copy.kind === 'app') {
    delete copy.app;
    delete copy.model;
    delete copy.layer;
    if (isNew && !Array.isArray(copy.models)) copy.models = [];
    if (isNew && copy.defaultLocale === '') delete copy.defaultLocale;
    if (isNew && copy.icon === '') delete copy.icon;
    if (isNew && Array.isArray(copy.dependsOn) && copy.dependsOn.length === 0) {
      delete copy.dependsOn;
    }
  } else {
    if (!copy.app && app) copy.app = app;
    if (!copy.model && model) copy.model = model;
    if (!copy.layer && layer) copy.layer = layer;
    if (isNew && copy.name && !isExtensionKind(copy.kind) && copy.app) {
      copy.name = ensureAppPrefix(copy.app, copy.name);
    }
  }

  // Finding 3: Never strip explicit empty strings (such as field `default: ""`) or
  // untouched optional properties when saving an existing artifact.
  if (isNew) {
    if (copy.label === '') delete copy.label;
    if (copy.titleField === '') delete copy.titleField;
    if (copy.businessDateField === '') delete copy.businessDateField;
    if (copy.defaultFont === '') delete copy.defaultFont;
    if (copy.dimension === '' && copy.kind === 'chart' && copy.type === 'kpi') {
      delete copy.dimension;
    }

    if ((copy.kind === 'table' || copy.kind === 'tableExtension') && Array.isArray(copy.fields)) {
      copy.fields = copy.fields.map((f) => {
        const clean = { ...f };
        if (clean.label === '') delete clean.label;
        if (clean.maxLength === '' || clean.maxLength === null) delete clean.maxLength;
        else if (clean.maxLength !== undefined) clean.maxLength = Number(clean.maxLength);
        if (clean.type !== 'enum') delete clean.enumName;
        if (clean.type !== 'reference') {
          delete clean.reference;
        } else if (clean.reference && typeof clean.reference === 'object') {
          const ref = { ...clean.reference };
          if (ref.displayField === '') delete ref.displayField;
          clean.reference = ref;
        }
        return clean;
      });
    }

    if ((copy.kind === 'enum' || copy.kind === 'enumExtension') && Array.isArray(copy.values)) {
      copy.values = copy.values.map((v) => {
        const out = { ...v, value: Number(v.value) };
        if (out.label === '') delete out.label;
        return out;
      });
    }

    if ((copy.kind === 'chart' || copy.kind === 'chartExtension') && Array.isArray(copy.measures)) {
      copy.measures = copy.measures.map((m) => {
        const out = { ...m };
        if (out.label === '') delete out.label;
        if (out.color === '') delete out.color;
        return out;
      });
    }

    if ((copy.kind === 'view' || copy.kind === 'viewExtension') && Array.isArray(copy.columns)) {
      copy.columns = copy.columns.map((c) => {
        const out = { ...c };
        if (out.label === '') delete out.label;
        return out;
      });
    }

    if (copy.kind === 'dataEntityExtension') {
      if (Array.isArray(copy.fields) && copy.fields.length === 0) delete copy.fields;
      if (Array.isArray(copy.lines) && copy.lines.length === 0) delete copy.lines;
      if (Array.isArray(copy.lineExtensions) && copy.lineExtensions.length === 0) delete copy.lineExtensions;
    }

    if (copy.kind === 'function') {
      if (copy.imageInput && !copy.imageInput.table) delete copy.imageInput;
    }
  }

  return copy;
}

/**
 * Pure helper: produces a cloned app manifest artifact with the given model created or updated.
 * Used so model create/edit goes through the same revision-bound change-set review flow (Finding 2).
 */
export function buildModelManifestUpdate(appArtifact, modelName, body) {
  const manifest = JSON.parse(JSON.stringify(appArtifact || { kind: 'app', models: [] }));
  const models = Array.isArray(manifest.models) ? manifest.models : [];
  const nextModels = models.map((m) => (m && typeof m === 'object' ? { ...m } : m));
  const idx = nextModels.findIndex((m) => m && m.name === modelName);
  if (idx >= 0) {
    const updated = { ...nextModels[idx], label: body.label, layer: body.layer };
    if (body.layer === 'ISV' && body.license?.vendor) {
      updated.license = { ...(updated.license || {}), vendor: body.license.vendor };
    }
    // Not given: kept. Empty: removed.
    // Shown as text: a stored value that was not edited stays as it is.
    if (body.version !== undefined && body.version !== String(updated.version ?? '').trim()) {
      if (body.version) updated.version = body.version;
      else delete updated.version;
    }
    nextModels[idx] = updated;
  } else {
    const created = { name: modelName, label: body.label, layer: body.layer };
    if (body.layer === 'ISV' && body.license?.vendor) {
      created.license = { vendor: body.license.vendor };
    }
    if (body.version) created.version = body.version;
    nextModels.push(created);
  }
  manifest.models = nextModels;
  return manifest;
}

/**
 * Builds the 1–4 artifacts for the Create-Application Wizard.
 * Supports both full starter apps (App + Table + Form + Menu) and empty apps (App + Model only).
 * Never generates sample records. Picks a string-like field for titleField (never boolean, P12 #16).
 */
export function findWizardNameCollisions(wizard) {
  if (!wizard || wizard.emptyApp) return [];
  const appName = String(wizard.appName || '').trim().toLowerCase();
  const prefix = namePrefix(appName);
  const cleanEntity = metadataNamePart(wizard.entityName || '');
  if (!cleanEntity) return [];
  const tableName = `${prefix}${cleanEntity}`;
  const derivedNames = [
    appName,
    tableName,
    `${tableName}Form`,
    `${prefix}MainMenu`,
    `${prefix}${cleanEntity}Use`,
    `${prefix}User`,
  ].filter(Boolean);
  const seen = new Map();
  const collisions = [];
  for (const n of derivedNames) {
    const key = n.toLowerCase();
    if (seen.has(key)) {
      if (!collisions.includes(n)) collisions.push(n);
    } else {
      seen.set(key, n);
    }
  }
  return collisions;
}

export function buildWizardArtifacts(wizard) {
  const appName = String(wizard.appName || '').trim().toLowerCase();
  const appLabel = String(wizard.appLabel || '').trim() || appName;
  const modelName = String(wizard.modelName || '').trim() || 'core';
  const modelLabel = String(wizard.modelLabel || '').trim() || modelName;
  const layer = wizard.modelLayer || 'DEV';
  const version = String(wizard.modelVersion || '').trim();
  const prefix = namePrefix(appName);

  const appArtifact = {
    kind: 'app',
    name: appName,
    label: appLabel,
    defaultLocale: wizard.defaultLocale || 'en',
    icon: wizard.appIcon || 'app',
    models: [{ name: modelName, label: modelLabel, layer, ...(version ? { version } : {}) }],
  };

  if (wizard.emptyApp) {
    return [appArtifact];
  }

  const cleanEntity = metadataNamePart(wizard.entityName || 'Item') || 'Item';
  const entityLabel = String(wizard.entityLabel || '').trim() || cleanEntity;
  const tableName = `${prefix}${cleanEntity}`;
  const formName = `${tableName}Form`;
  const menuName = `${prefix}MainMenu`;
  const privilegeName = `${prefix}${cleanEntity}Use`;
  const roleName = `${prefix}User`;
  const common = { app: appName, model: modelName, layer };

  const fields = (wizard.fields || [])
    .filter((f) => String(f.name || '').trim())
    .map((f) => {
      const entry = {
        name: String(f.name).trim(),
        type: f.type || 'string',
        label: String(f.label || f.name).trim(),
      };
      if (f.mandatory && entry.type !== 'enum') entry.mandatory = true;
      return entry;
    });

  const fieldNames = fields.map((f) => f.name);
  const titleCandidate =
    fields.find((f) => f.type === 'string') ||
    fields.find((f) => f.type !== 'boolean');

  const tableArtifact = {
    kind: 'table',
    name: tableName,
    ...common,
    label: entityLabel,
    fields,
  };
  if (titleCandidate) {
    tableArtifact.titleField = titleCandidate.name;
  }

  return [
    appArtifact,
    tableArtifact,
    {
      kind: 'form',
      name: formName,
      ...common,
      label: String(wizard.pageLabel || '').trim() || entityLabel,
      table: tableName,
      listFields: fieldNames,
      filterFields: fieldNames.slice(0, 3),
      groups: [{ id: 'grp-details', label: 'Details', fields: fieldNames }],
    },
    {
      kind: 'menu',
      name: menuName,
      ...common,
      label: 'Navigation',
      items: [
        {
          id: 'nav-main',
          label: String(wizard.navigationLabel || '').trim() || entityLabel,
          icon: wizard.navigationIcon || 'table',
          visible: true,
          target: { type: 'form', name: formName },
        },
      ],
    },
    {
      kind: 'privilege',
      name: privilegeName,
      ...common,
      label: `Use ${entityLabel}`,
      tablePermissions: [
        {
          table: tableName,
          read: true,
          create: true,
          update: true,
          delete: false,
        },
      ],
      forms: [formName],
    },
    {
      kind: 'role',
      name: roleName,
      ...common,
      label: `${appLabel} User`,
      privileges: [privilegeName],
    },
  ];
}
