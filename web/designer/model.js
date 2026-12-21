/**
 * Pure metadata helpers for the Formalys 1.0.0 Designer (all 27 artifact kinds).
 * Mirrors the exact prefix, layer, canonical extension name, and schema conventions
 * implemented in src/meta/types.rs and EMU-schema.json.
 */

export const LAYERS = ['SYS', 'ISV', 'LOC', 'DEV', 'CUS'];

export const LAYER_ORDER = Object.fromEntries(LAYERS.map((l, i) => [l, i]));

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

export const EXECUTABLE_KINDS = new Set([
  'script',
  'scriptExtension',
  'function',
  'functionExtension',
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

export function isExtensionKind(kind) {
  return Object.prototype.hasOwnProperty.call(EXT_TARGET_FIELD, kind);
}

export function isExecutableKind(kind) {
  return EXECUTABLE_KINDS.has(kind);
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
  const prefix = namePrefix(app);
  const placement = kind === 'app' ? {} : { app, model, layer };
  const extName = isExtensionKind(kind) && target ? canonicalExtensionName(app, model, target) : prefix;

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
        name: prefix,
        ...placement,
        label: '',
        titleField: 'name',
        fields: [{ name: 'name', type: 'string', label: 'Name', mandatory: true }],
        indexes: [],
      };
    case 'enum':
      return {
        kind: 'enum',
        name: prefix,
        ...placement,
        label: '',
        values: [{ name: 'Draft', value: 0, label: 'Draft' }],
      };
    case 'form':
      return {
        kind: 'form',
        name: prefix,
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
        name: prefix,
        ...placement,
        label: '',
        items: [],
      };
    case 'privilege':
      return {
        kind: 'privilege',
        name: prefix,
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
        name: prefix,
        ...placement,
        label: '',
        privileges: [],
      };
    case 'role':
      return {
        kind: 'role',
        name: prefix,
        ...placement,
        label: '',
        duties: [],
        privileges: [],
      };
    case 'translation':
      return {
        kind: 'translation',
        name: prefix,
        ...placement,
        label: '',
        locale: 'en',
        resources: {},
      };
    case 'dataEntity':
      return {
        kind: 'dataEntity',
        name: prefix,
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
        name: prefix,
        ...placement,
        label: '',
        code: '// Register table hooks and events\n// kernel.events.on("TABLE", "onInserting", (e) => {});\n',
      };
    case 'function':
      return {
        kind: 'function',
        name: prefix,
        ...placement,
        label: '',
        executionMode: 'transactional',
        privileges: [],
        code: '// Function body: (ctx, args, kernel, services)\nreturn { ok: true };\n',
      };
    case 'view':
      return {
        kind: 'view',
        name: prefix,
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
        name: prefix,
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
        name: prefix,
        ...placement,
        label: '',
        dataSource: '',
        defaultFont: 'NotoSansThai',
        layoutVersion: 2,
        designUnit: 'cm',
        page: { size: 'A4', orientation: 'portrait', margins: [20, 20, 20, 20] },
        bands: [
          { kind: 'header', height: 24, elements: [{ id: stableId('el'), type: 'text', text: 'Report Title', x: 0, y: 0, width: 120, height: 10 }] },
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
      return { kind, name: extName, ...placement, label: '', dataEntity: target, fields: [], lines: [], lineExtensions: [] };
    case 'scriptExtension':
      return { kind, name: extName, ...placement, label: '', script: target, code: '// Extension script\n' };
    case 'functionExtension':
      return { kind, name: extName, ...placement, label: '', function: target, code: 'return next(args);\n' };
    case 'viewExtension':
      return { kind, name: extName, ...placement, label: '', view: target, joins: [], columns: [], filters: [], orderBy: [], columnOverrides: [] };
    case 'chartExtension':
      return { kind, name: extName, ...placement, label: '', chart: target, measures: [], measureOverrides: [] };
    default:
      return { kind, name: prefix, ...placement };
  }
}

/**
 * Cleans empty optional fields and guarantees explicit app/model/layer placement
 * before submitting to /api/designer/change-sets/validate.
 */
export function prepareArtifactForSave(raw, { app, model, layer }) {
  const copy = JSON.parse(JSON.stringify(raw));
  if (copy.kind === 'app') {
    delete copy.app;
    delete copy.model;
    delete copy.layer;
    if (!Array.isArray(copy.models)) copy.models = [];
    if (copy.defaultLocale === '') delete copy.defaultLocale;
    if (copy.icon === '') delete copy.icon;
    if (Array.isArray(copy.dependsOn) && copy.dependsOn.length === 0) delete copy.dependsOn;
  } else {
    copy.app = app || copy.app || '';
    copy.model = model || copy.model || '';
    copy.layer = layer || copy.layer || 'DEV';
  }
  if (copy.label === '') delete copy.label;
  if (copy.titleField === '') delete copy.titleField;
  if (copy.businessDateField === '') delete copy.businessDateField;
  if (copy.defaultFont === '') delete copy.defaultFont;
  if (copy.dimension === '' && copy.kind === 'chart' && copy.type === 'kpi') {
    delete copy.dimension;
  }

  // Strip undefined/empty optional keys on table fields so JSON schema validation is strict and clean
  if ((copy.kind === 'table' || copy.kind === 'tableExtension') && Array.isArray(copy.fields)) {
    copy.fields = copy.fields.map((f) => {
      const clean = { name: f.name, type: f.type };
      if (f.label) clean.label = f.label;
      if (f.mandatory === true) clean.mandatory = true;
      if (f.readOnly === true) clean.readOnly = true;
      if (f.allowEdit === false) clean.allowEdit = false;
      if (f.allowEditOnCreate === false) clean.allowEditOnCreate = false;
      if (f.maxLength !== undefined && f.maxLength !== '' && f.maxLength !== null) {
        clean.maxLength = Number(f.maxLength);
      }
      if (f.multiline === true) clean.multiline = true;
      if (f.encrypted === true) clean.encrypted = true;
      if (f.type === 'enum' && f.enumName) clean.enumName = f.enumName;
      if (f.type === 'reference' && f.reference && f.reference.table) {
        const ref = { table: f.reference.table };
        if (f.reference.displayField) ref.displayField = f.reference.displayField;
        if (Array.isArray(f.reference.displayFields) && f.reference.displayFields.length) {
          ref.displayFields = f.reference.displayFields;
        }
        if (f.reference.onDelete) ref.onDelete = f.reference.onDelete;
        if (Array.isArray(f.reference.copyFields) && f.reference.copyFields.length) {
          ref.copyFields = f.reference.copyFields;
        }
        if (Array.isArray(f.reference.filters) && f.reference.filters.length) {
          ref.filters = f.reference.filters;
        }
        clean.reference = ref;
      }
      if (f.default !== undefined && f.default !== '') clean.default = f.default;
      return clean;
    });
  }

  if (copy.kind === 'enum' || copy.kind === 'enumExtension') {
    if (Array.isArray(copy.values)) {
      copy.values = copy.values.map((v) => {
        const out = { name: v.name, value: Number(v.value) };
        if (v.label) out.label = v.label;
        return out;
      });
    }
  }

  if ((copy.kind === 'chart' || copy.kind === 'chartExtension') && Array.isArray(copy.measures)) {
    copy.measures = copy.measures.map((m) => {
      const out = { field: m.field };
      if (m.label) out.label = m.label;
      if (m.color) out.color = m.color;
      return out;
    });
  }

  if (copy.kind === 'dataEntityExtension') {
    if (Array.isArray(copy.fields) && copy.fields.length === 0) delete copy.fields;
    if (Array.isArray(copy.lines) && copy.lines.length === 0) delete copy.lines;
    if (Array.isArray(copy.lineExtensions) && copy.lineExtensions.length === 0) delete copy.lineExtensions;
  }

  if (copy.kind === 'function') {
    if (!copy.imageInput || !copy.imageInput.table) delete copy.imageInput;
    if (Array.isArray(copy.privileges) && copy.privileges.length === 0) delete copy.privileges;
  }

  if ((copy.kind === 'view' || copy.kind === 'viewExtension') && Array.isArray(copy.columns)) {
    copy.columns = copy.columns.map((c) => {
      const out = { name: c.name, expression: c.expression };
      if (c.label) out.label = c.label;
      return out;
    });
  }

  return copy;
}

/**
 * Builds the 1–4 artifacts for the Create-Application Wizard.
 * Supports both full starter apps (App + Table + Form + Menu) and empty apps (App + Model only).
 * Never generates sample records.
 */
export function buildWizardArtifacts(wizard) {
  const appName = String(wizard.appName || '').trim().toLowerCase();
  const appLabel = String(wizard.appLabel || '').trim() || appName;
  const modelName = String(wizard.modelName || '').trim() || 'core';
  const modelLabel = String(wizard.modelLabel || '').trim() || modelName;
  const layer = wizard.modelLayer || 'DEV';
  const prefix = namePrefix(appName);

  const appArtifact = {
    kind: 'app',
    name: appName,
    label: appLabel,
    defaultLocale: wizard.defaultLocale || 'en',
    icon: wizard.appIcon || 'app',
    models: [{ name: modelName, label: modelLabel, layer }],
  };

  if (wizard.emptyApp) {
    return [appArtifact];
  }

  const cleanEntity = metadataNamePart(wizard.entityName || 'Item') || 'Item';
  const entityLabel = String(wizard.entityLabel || '').trim() || cleanEntity;
  const tableName = `${prefix}${cleanEntity}`;
  const formName = `${tableName}Form`;
  const menuName = `${prefix}MainMenu`;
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

  return [
    appArtifact,
    {
      kind: 'table',
      name: tableName,
      ...common,
      label: entityLabel,
      titleField: fieldNames[0] || undefined,
      fields,
    },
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
  ];
}
