const fs = require("fs"),
  { JSDOM } = require("jsdom"),
  assert = require("assert/strict");
const dom = new JSDOM(fs.readFileSync("web/index.html", "utf8"), {
  url: "https://demo.test:8443",
  runScripts: "outside-only",
  pretendToBeVisual: true,
});
const w = dom.window,
  d = w.document,
  $ = (id) => d.getElementById(id);
// JSDOM does not fetch linked stylesheets; apply the served CSS so
// computed-style assertions see the real rules (the page itself has none inline).
assert(!fs.readFileSync("web/index.html", "utf8").includes("<style"));
for (const sheet of ["web/style.css", "web/records.css"]) {
  const tag = d.createElement("style");
  tag.textContent = fs.readFileSync(sheet, "utf8");
  d.head.append(tag);
}
w.structuredClone = structuredClone;
w.confirm = () => true;
let revokeCalls = 0;
let csvDownloadCount = 0;
let lastCsvDownload = null;
let lastReportCsvQ = null;
w.URL.createObjectURL = () => "blob:test";
w.URL.revokeObjectURL = () => {
  revokeCalls++;
};
w.openCalls = 0;
w.open = () => {
  w.openCalls++;
  return null;
};
const nativeCreate = d.createElement.bind(d);
d.createElement = function (tag, options) {
  const node = nativeCreate(tag, options);
  if (String(tag).toLowerCase() === "a") {
    node.click = () => {
      lastCsvDownload = { href: node.href, download: node.download };
      csvDownloadCount++;
    };
  }
  return node;
};
let rows = [],
  grant = false,
  exportHits = 0,
  importCommitted = false;
let membersManageable = true;
let membersList = [{ user: "bob", role: "viewer", editor: false }];
let memberManageNextError = null;
let memberKeySeq = 0;
let csvImportCommitted = false;
let csvImportPreviewHits = 0;
let csvImportNextError = null;
let auditHits = 0;
const setInputFiles = (input, files) => {
  Object.defineProperty(input, "files", { configurable: true, value: files });
};
const dataButton = async (label) => {
  const button = [...d.querySelectorAll("#data-pane button")].find(
    (b) => b.textContent === label,
  );
  assert(button, "Missing " + label);
  button.click();
  await tick();
};
const reportButton = () => {
  const button = [...d.querySelectorAll("#data-pane button")].find(
    (b) => b.textContent === "Report",
  );
  assert(button, "Missing Report");
  return button;
};
let sessionRole = "designer",
  restoreHits = 0,
  restoreAttempts = 0,
  historyPagesRequested = [];
const historySnapshots = () =>
  Array.from({ length: 25 }, (_, i) => {
    const revision = 25 - i;
    return {
      revision,
      title: revision === 1 ? "Inventory" : "Title " + revision,
      user: "alice",
      at: 1_700_000_000 + revision,
      restored_from: revision === 3 ? 1 : null,
      fields:
        revision === 1
          ? [{ label: "Item", kind: "text", required: true }]
          : [
              { label: "Item", kind: "text", required: true },
              { label: "Batch " + revision, kind: "text", required: false },
            ],
    };
  });
let historyStore = historySnapshots();
let historyDetailFailRevision = null;
let historyListDelay = null;
let historyDetailDelay = null;
let reportHits = 0;
let reportDelay = null;
let reportLimit = 250;
let summaryHits = 0;
let summaryDelay = null;
let summaryForceError = null;
let lastSummaryRequestQ = null;
let lastSummaryRequest = null;
const summaryScanCap = 10000;
let reportCsvHits = 0;
let reportCsvDelay = null;
let reportCsvDisposition = null;
let reportCsvForceError = null;
let lastReportRequestQ = null;
let lastReportRequestSort = null;
let lastReportRequestFilter = null;
let lastReportCsvFilter = null;
let lastSummaryRequestFilter = null;
let lastRecordsRequest = null;
let recordsGetHits = 0;
let recordsDelay = null;
let recordsCanWrite = null;
let recordsListCanWriteOverride = null;
let importNextError = null;
const recordSearchMatch = (values, fields, q) => {
  if (!q) return true;
  const needle = q.toLowerCase();
  return values.some((value, i) => {
    const field = fields[i];
    let text = "";
    if (value === null || value === undefined) text = "";
    else if (field?.kind === "checkbox") text = value ? "true" : "false";
    else text = String(value);
    return text.toLowerCase().includes(needle);
  });
};
const compareFieldValues = (a, b, field) => {
  const nullish = (v) => v === null || v === undefined;
  if (nullish(a)) return nullish(b) ? 0 : 1;
  if (nullish(b)) return -1;
  if (field?.kind === "number" || field?.kind === "reference")
    return Number(a) - Number(b);
  if (field?.kind === "checkbox") return (a === b ? 0 : a ? 1 : -1);
  if (field?.kind === "date") return String(a).localeCompare(String(b));
  const al = String(a).toLowerCase();
  const bl = String(b).toLowerCase();
  if (al !== bl) return al.localeCompare(bl);
  return String(a).localeCompare(String(b));
};
const sortMatchingRows = (matched, by, dir) => {
  const mul = dir === "asc" ? 1 : -1;
  return [...matched].sort((left, right) => {
    let cmp = 0;
    if (by === "id") cmp = left.id - right.id;
    else cmp = compareFieldValues(left.values[by], right.values[by], form.fields[by]);
    if (cmp === 0) cmp = left.id - right.id;
    return cmp * mul;
  });
};
const parseListSort = (url) => {
  const sortKey = url.searchParams.get("sort");
  const dirKey = url.searchParams.get("dir");
  if (sortKey === null && dirKey === null)
    return { by: "id", dir: "desc", params: false };
  if (sortKey === null || dirKey === null) return { invalid: true };
  if (dirKey !== "asc" && dirKey !== "desc") return { invalid: true };
  if (sortKey === "id") return { by: "id", dir: dirKey, params: true };
  if (!/^(0|[1-9][0-9]*)$/.test(sortKey)) return { invalid: true };
  const index = Number(sortKey);
  if (index >= form.fields.length) return { invalid: true };
  return { by: index, dir: dirKey, params: true };
};
const LIST_FILTER_KEYS = new Set(["field", "value", "blank"]);
const parseListFilter = (url) => {
  const present = [...url.searchParams.keys()].filter((k) =>
    LIST_FILTER_KEYS.has(k),
  );
  if (!present.length) return { filter: null, params: false };
  const fieldRaw = url.searchParams.get("field");
  const hasValue = url.searchParams.has("value");
  const hasBlank = url.searchParams.has("blank");
  if (
    fieldRaw === null ||
    (hasValue && hasBlank) ||
    (!hasValue && !hasBlank) ||
    (hasBlank && url.searchParams.get("blank") !== "true") ||
    (hasValue && url.searchParams.get("value") === "")
  )
    return { invalid: true };
  if (!/^(0|[1-9][0-9]*)$/.test(fieldRaw)) return { invalid: true };
  const field = Number(fieldRaw);
  const kind = form.fields[field]?.kind;
  if (field >= form.fields.length || !["choice", "checkbox"].includes(kind))
    return { invalid: true };
  if (hasBlank) return { filter: { field, blank: true }, params: true };
  const valueRaw = url.searchParams.get("value");
  if (kind === "checkbox") {
    if (valueRaw !== "true" && valueRaw !== "false") return { invalid: true };
    return {
      filter: { field, value: valueRaw === "true" },
      params: true,
    };
  }
  const options = form.fields[field].options ?? [];
  if (!options.includes(valueRaw)) return { invalid: true };
  return { filter: { field, value: valueRaw }, params: true };
};
const filterResponseBody = (filter) => {
  if (!filter) return null;
  if (filter.blank) return { field: filter.field, blank: true };
  return { field: filter.field, value: filter.value };
};
const rowMatchesFieldFilter = (row, filter) => {
  if (!filter) return true;
  const value = row.values[filter.field];
  if (filter.blank) return value === null || value === undefined;
  return value === filter.value;
};
const matchingReportRows = (
  q,
  sort = { by: "id", dir: "desc" },
  filter = null,
) => {
  const matched = rows.filter(
    (row) =>
      recordSearchMatch(row.values, form.fields, q) &&
      rowMatchesFieldFilter(row, filter),
  );
  return sortMatchingRows(matched, sort.by, sort.dir);
};
const reportPayload = (
  q,
  sort = { by: "id", dir: "desc" },
  filter = null,
) => {
  const matched = matchingReportRows(q, sort, filter);
  if (matched.length > reportLimit)
    return {
      ok: false,
      status: 413,
      body: {
        error:
          "Too many matching records for one report. Narrow your search and try again.",
      },
    };
  return {
    ok: true,
    status: 200,
    body: {
      app: form.app,
      title: form.title,
      revision: form.revision,
      fields: structuredClone(form.fields),
      sort: { by: sort.by, dir: sort.dir },
      rows: matched.map((row) => ({
        id: row.id,
        values: structuredClone(row.values),
      })),
      filter: filterResponseBody(filter),
    },
  };
};
const summaryPayload = (q, filter = null) => {
  const matched = matchingReportRows(q, { by: "id", dir: "desc" }, filter);
  if (matched.length > summaryScanCap)
    return {
      ok: false,
      status: 413,
      body: { error: "Too many matching records to summarise." },
    };
  const fields = [];
  form.fields.forEach((field, index) => {
    if (field.kind !== "choice" && field.kind !== "checkbox") return;
    const counts = [];
    if (field.kind === "choice") {
      const options = field.options ?? [];
      for (const option of options)
        counts.push({
          value: option,
          count: matched.filter((row) => row.values[index] === option).length,
        });
      const other = matched.filter((row) => {
        const value = row.values[index];
        return (
          value !== null &&
          value !== undefined &&
          !options.includes(value)
        );
      }).length;
      if (other) counts.push({ value: "(other)", count: other });
      const blank = matched.filter(
        (row) =>
          row.values[index] === null || row.values[index] === undefined,
      ).length;
      if (blank) counts.push({ value: null, count: blank });
    } else {
      counts.push({
        value: true,
        count: matched.filter((row) => row.values[index] === true).length,
      });
      counts.push({
        value: false,
        count: matched.filter((row) => row.values[index] === false).length,
      });
      const blank = matched.filter(
        (row) =>
          row.values[index] === null || row.values[index] === undefined,
      ).length;
      if (blank) counts.push({ value: null, count: blank });
    }
    fields.push({
      index,
      label: field.label,
      kind: field.kind,
      counts,
    });
  });
  return {
    ok: true,
    status: 200,
    body: {
      app: form.app,
      title: form.title,
      revision: form.revision,
      total: matched.length,
      fields,
      filter: filterResponseBody(filter),
    },
  };
};
const savedFieldsHaveIds = (fields) =>
  fields.length > 0 && fields.every((f) => typeof f.id === "string" && f.id);
const fieldsEvolveCompatibleLegacy = (current, next) => {
  if (next.fields.length < current.fields.length) return false;
  for (let i = 0; i < current.fields.length; i++) {
    const c = current.fields[i];
    const n = next.fields[i];
    if (!n || n.kind !== c.kind) return false;
    if (n.required && !c.required) return false;
    if (c.kind === "choice") {
      const co = c.options || [];
      const no = n.options || [];
      if (no.length < co.length) return false;
      for (let j = 0; j < co.length; j++) if (no[j] !== co[j]) return false;
    }
  }
  for (let i = current.fields.length; i < next.fields.length; i++)
    if (next.fields[i].required) return false;
  return true;
};
const fieldsEvolveCompatibleById = (current, next) => {
  const curById = new Map(
    current.fields.filter((f) => f.id).map((f) => [f.id, f]),
  );
  for (const [id, c] of curById) {
    const n = next.fields.find((f) => f.id === id);
    if (!n || n.kind !== c.kind) return false;
    if (n.required && !c.required) return false;
    if (c.kind === "choice") {
      const co = c.options || [];
      const no = n.options || [];
      if (no.length < co.length) return false;
      for (let j = 0; j < co.length; j++) if (no[j] !== co[j]) return false;
    }
  }
  for (const n of next.fields) {
    if (n.id) continue;
    if (n.required) return false;
  }
  return true;
};
const fieldsEvolveCompatible = (current, next) => {
  if (!rows.length) return true;
  if (savedFieldsHaveIds(current.fields))
    return fieldsEvolveCompatibleById(current, next);
  return fieldsEvolveCompatibleLegacy(current, next);
};
const projectRowValues = (prevFields, nextFields, values) => {
  if (savedFieldsHaveIds(prevFields)) {
    const byId = new Map();
    prevFields.forEach((f, i) => byId.set(f.id, values[i]));
    return nextFields.map((f) =>
      f.id && byId.has(f.id) ? byId.get(f.id) : null,
    );
  }
  const pad = nextFields.length - prevFields.length;
  if (pad > 0) return [...values, ...Array(pad).fill(null)];
  return values.slice(0, nextFields.length);
};
let nextIssuedFieldId = 1;
const issueFieldIds = (fields) => {
  const used = new Set(fields.filter((f) => f.id).map((f) => f.id));
  for (const field of fields) {
    if (field.id) continue;
    let id;
    do {
      id = "isv.field-" + nextIssuedFieldId++;
    } while (used.has(id));
    field.id = id;
    used.add(id);
  }
};
let formSaveForceLocked = false;
let contextEnv = "DEV";
let savedViews = [];
let savedViewsNextId = 1;
let viewsListHits = 0;
let viewsPostHits = 0;
let lastViewsPost = null;
let viewsPostError = null;
const DESIGNER_LAYERS = ["ISV", "LOC", "DEV", "CUS"];
const layerRank = (name) => DESIGNER_LAYERS.indexOf(name);
let formBoundLayers = null;
let formLayerTitles = { ISV: null, LOC: null, DEV: null, CUS: null };
let lastFormGetLayer = null;
let formLayerGetLog = [];
let lastFormPostLayer = null;
let lastFormPostBody = null;
let formPostCount = 0;
let devLabelOverrides = {};
let formLayerSaveError = null;
let formLayerSaveConflictOnce = null;
let formComposedGetErrorOnce = null;
let formComposedGetAheadOnce = false;
let coreReviewRequests = [];
let coreReviewVersions = [1, 2, 3];
let coreReviewListDelay = null;
let coreReviewImpactDelay = null;
let coreReviewListError = null;
let coreReviewImpactError = null;
let coreReviewFixture = null;
let fieldProvenanceRequests = [];
let fieldProvenanceFixture = null;
let fieldProvenanceDelay = null;
let fieldProvenanceNextError = null;
let layerLabelOverridesRequests = [];
let layerLabelOverridesDelay = null;
let formComposedGetDelay = null;
let layerLabelOverridesNextError = null;
let layerLabelOverridesFixture = null;
let myAccessRequests = [];
let myAccessDeferred = null;
let myAccessNextError = null;
let myAccessFixture = null;
let mySessionsRequests = [];
let mySessionsDeferred = null;
let mySessionsNextError = null;
let mySessionsFixture = null;
let mySessionsSignOutRequests = [];
let mySessionsSignOutDeferred = null;
let mySessionsSignOutNextError = null;
const buildMySessionsResponse = (overrides = {}) => ({
  expires_at: 1_800_000_000,
  expires_in_seconds: 1795,
  other_active_sessions: 2,
  ...overrides,
});
const buildMyAccessResponse = () => {
  const dev = contextEnv === "DEV";
  const admin = !!form.is_admin;
  const role = sessionRole === "designer" && !admin ? "designer" : "viewer";
  const editor =
    !admin &&
    role === "viewer" &&
    (recordsCanWrite === true || form.editor === true);
  const designer_edit = role === "designer" && dev;
  const designer_history = role === "designer";
  const record_write = dev && !admin && (designer_edit || editor);
  const app_admin_view = admin;
  const app_admin_manage = admin && dev;
  const layered = !!formBoundLayers;
  const payload = {
    user: form.user,
    app: form.app,
    instance: "demo",
    env: contextEnv,
    role,
    editor,
    app_admin: admin,
    access: {
      designer_edit,
      designer_history,
      record_write,
      app_admin_view,
      app_admin_manage,
      sso_linked: false,
    },
    layered,
    core: null,
    layers: [],
  };
  if (layered) {
    const allowed = new Set(formBoundLayers.editable || []);
    payload.core = {
      name: formBoundLayers.core,
      version: formBoundLayers.version,
    };
    payload.layers = DESIGNER_LAYERS.map((layer) => {
      if (layer === "ISV")
        return { layer, editable: false, reason: "operator_only" };
      if (layer === "DEV") {
        if (designer_edit)
          return { layer, editable: true, reason: "designer_dev" };
        if (designer_history)
          return { layer, editable: false, reason: "read_only_env" };
        return { layer, editable: false, reason: "not_designer" };
      }
      if (designer_edit && allowed.has(layer))
        return { layer, editable: true, reason: "granted" };
      if (designer_edit)
        return { layer, editable: false, reason: "no_grant" };
      if (designer_history)
        return { layer, editable: false, reason: "read_only_env" };
      return { layer, editable: false, reason: "not_designer" };
    });
  }
  return payload;
};
const isvFieldBaseLabels = {
  "isv.item": "Product",
  "isv.color": "Color",
};
let locLabelOverrides = {};
let cusLabelOverrides = {};
const buildLayerLabelOverridesResponse = (layer) => {
  const rank = layerRank(layer);
  const overrides = [];
  const source =
    layer === "DEV"
      ? devLabelOverrides
      : layer === "LOC"
        ? locLabelOverrides
        : layer === "CUS"
          ? cusLabelOverrides
          : {};
  for (const [id, current_label] of Object.entries(source)) {
    if (current_label == null || current_label === "") continue;
    const row = form.fields.find((f) => f.id === id);
    if (!row) continue;
    const owner = formBoundLayers.owners[id] || "ISV";
    if (layerRank(owner) >= rank || owner === layer) continue;
    const inherited_label = {
      label: isvFieldBaseLabels[id] || row.label,
      layer: owner,
    };
    overrides.push({
      field: {
        id,
        owner,
        kind: row.kind,
        required: !!row.required,
      },
      current_label,
      inherited_label,
      redundant: current_label === inherited_label.label,
    });
  }
  return {
    ok: true,
    app: form.app,
    revision: form.revision,
    core: formBoundLayers.core,
    version: formBoundLayers.version,
    layer,
    saved_state: true,
    overrides,
  };
};
const defaultCoreReviewLayers = () => [
  { layer: "LOC", fields: 0, patches: 0, touched: [], conflict: false },
  {
    layer: "DEV",
    fields: 1,
    patches: 0,
    touched: ["dev.notes"],
    conflict: false,
  },
  { layer: "CUS", fields: 0, patches: 0, touched: [], conflict: false },
];
const buildCoreReviewAssessment = (version, current_version) => {
  const direction =
    version > current_version
      ? "upgrade"
      : version < current_version
        ? "rollback"
        : "unchanged";
  if (coreReviewFixture?.assessment)
    return structuredClone(coreReviewFixture.assessment);
  return {
    version,
    from_version: current_version,
    app_revision: form.revision,
    direction,
    outcome: "safe",
    blockers: [],
    layers: defaultCoreReviewLayers(),
  };
};
const buildCoreReviewImpact = (version, current_version, core) => {
  if (coreReviewFixture && Object.prototype.hasOwnProperty.call(coreReviewFixture, "impact"))
    return coreReviewFixture.impact
      ? structuredClone(coreReviewFixture.impact)
      : null;
  return {
    app: form.app,
    core,
    from_version: current_version,
    to_version: version,
    app_revision: form.revision,
    records: rows.length,
    title: form.title,
    added: [
      {
        id: "isv.new",
        label: "New shelf",
        kind: "text",
        required: false,
      },
    ],
    relabelled: [{ id: "isv.item", from: "Product", to: "SKU" }],
    options_added: [],
    removed: [],
    options_removed: [],
  };
};
let auth = false,
  formDesigner = true,
  editable = true,
  form = {
    user: "alice",
    app: "inventory",
    revision: 1,
    title: "Inventory",
    fields: [{ label: "Item", kind: "text", required: true }],
  };
let catalog = {
  revision: 1,
  name: "Inventory app",
  description: "",
  menu: [
    { id: "records", label: "Rows" },
    { id: "designer", label: "Studio" },
    { id: "members", label: "People" },
  ],
};
w.fetch = async (path, opts) => {
  const send = (obj, status = 200) => ({
    ok: status === 200,
    status,
    json: async () => structuredClone(obj),
  });
  const sendCsv = (body, status = 200, hdrs = {}) => ({
    ok: status >= 200 && status < 300,
    status,
    headers: {
      get: (name) => {
        const hit = Object.entries(hdrs).find(
          ([k]) => k.toLowerCase() === name.toLowerCase(),
        );
        return hit ? hit[1] : null;
      },
    },
    json: async () =>
      body && typeof body === "object" && !(body instanceof w.Blob)
        ? structuredClone(body)
        : { error: "Unexpected server reply. Please retry." },
    blob: async () =>
      body instanceof w.Blob
        ? body
        : new w.Blob([String(body)], { type: "text/csv; charset=utf-8" }),
  });
  if (path === "/api/context")
    return send({
      env: contextEnv,
      instance: "demo",
      origin: w.location.origin,
    });
  if (path === "/api/login") {
    auth = true;
    return send({ ok: true });
  }
  if (!auth) return send({ error: "no" }, 401);
  const expectedRevision = opts?.headers["X-Formalys-Form-Revision"];
  if (expectedRevision && Number(expectedRevision) !== form.revision)
    return send({ error: "form changed, reload before using records" }, 409);
  if (path === "/api/logout") {
    auth = false;
    return send({ ok: true });
  }
  if (path === "/api/catalog") {
    if (opts?.body) {
      const data = JSON.parse(opts.body);
      assert.equal(opts.headers["X-Formalys-Scope"], "alice/inventory");
      if (data.revision !== catalog.revision)
        return send({ error: "conflict" }, 409);
      catalog = { ...catalog, ...data, revision: catalog.revision + 1 };
    }
    return send(catalog);
  }
  if (path === "/api/export") {
    exportHits++;
    return send({
      format: "formalys.records.v1",
      app: form.app,
      fields: form.fields,
      rows: rows.map((r) => ({ id: r.id, values: r.values })),
    });
  }
  if (path === "/api/import") {
    if (importNextError) {
      const err = importNextError;
      importNextError = null;
      return send({ error: err.message }, err.status);
    }
    const data = JSON.parse(opts.body);
    if (data.token) {
      assert.equal(data.token, "tok-import");
      importCommitted = true;
      rows.push({ id: 99, version: 1, values: data.package.rows[0].values });
      return send({ ok: true, count: 1 });
    }
    return send({ token: "tok-import", count: data.package.rows.length });
  }
  if (path === "/api/import-csv") {
    const data = JSON.parse(opts.body);
    if (csvImportNextError) {
      const err = csvImportNextError;
      csvImportNextError = null;
      return send({ error: err.message }, err.status);
    }
    if (data.token) {
      assert.equal(data.token, "tok-csv");
      assert(data.csv);
      csvImportCommitted = true;
      const nextId = rows.reduce((max, row) => Math.max(max, row.id), 0) + 1;
      rows.push({
        id: nextId,
        version: 1,
        values: ["csv-row-one", null, null, null, null],
      });
      rows.push({
        id: nextId + 1,
        version: 1,
        values: ["csv-row-two", null, null, null, null],
      });
      return send({ ok: true, imported: 2, revision: form.revision });
    }
    csvImportPreviewHits++;
    assert(data.csv);
    if (data.csv === "BAD")
      return send({ error: "csv has no records" }, 422);
    return send({
      token: "tok-csv",
      count: 2,
      revision: form.revision,
      ignored_id_column: true,
    });
  }
  if (path.startsWith("/api/report?")) {
    reportHits++;
    const url = new URL(path, "https://demo.test");
    const unknown = [...url.searchParams.keys()].filter(
      (k) => !["q", "sort", "dir", ...LIST_FILTER_KEYS].includes(k),
    );
    if (unknown.length)
      return send({ error: "unknown query parameter" }, 422);
    const q = url.searchParams.get("q") ?? "";
    const sort = parseListSort(url);
    if (sort.invalid) return send({ error: "invalid sort" }, 422);
    const flt = parseListFilter(url);
    if (flt.invalid) return send({ error: "invalid filter" }, 422);
    lastReportRequestQ = q;
    lastReportRequestSort = sort;
    lastReportRequestFilter = flt.filter;
    if (q.length > 100 || /[\x00-\x1f\x7f-\x9f]/u.test(q))
      return send({ error: "invalid search" }, 422);
    if (reportDelay) await reportDelay();
    const payload = reportPayload(q, sort, flt.filter);
    if (!payload.ok) return send(payload.body, payload.status);
    return send(payload.body);
  }
  if (path.startsWith("/api/report/summary?")) {
    summaryHits++;
    const url = new URL(path, "https://demo.test");
    const unknown = [...url.searchParams.keys()].filter(
      (k) => k !== "q" && !LIST_FILTER_KEYS.has(k),
    );
    if (unknown.length)
      return send({ error: "unknown query parameter" }, 422);
    const q = url.searchParams.get("q") ?? "";
    const flt = parseListFilter(url);
    if (flt.invalid) return send({ error: "invalid filter" }, 422);
    lastSummaryRequestQ = q;
    lastSummaryRequest = url;
    lastSummaryRequestFilter = flt.filter;
    if (q.length > 100 || /[\x00-\x1f\x7f-\x9f]/u.test(q))
      return send({ error: "invalid search" }, 422);
    if (summaryDelay) await summaryDelay();
    if (summaryForceError)
      return send(summaryForceError.body, summaryForceError.status);
    const payload = summaryPayload(q, flt.filter);
    if (!payload.ok) return send(payload.body, payload.status);
    return send(payload.body);
  }
  if (path.startsWith("/api/report.csv?")) {
    reportCsvHits++;
    const url = new URL(path, "https://demo.test");
    const unknown = [...url.searchParams.keys()].filter(
      (k) => !["q", "sort", "dir", ...LIST_FILTER_KEYS].includes(k),
    );
    if (unknown.length)
      return sendCsv({ error: "unknown query parameter" }, 422);
    const q = url.searchParams.get("q") ?? "";
    const sort = parseListSort(url);
    if (sort.invalid) return sendCsv({ error: "invalid sort" }, 422);
    const flt = parseListFilter(url);
    if (flt.invalid) return sendCsv({ error: "invalid filter" }, 422);
    if (q.length > 100 || /[\x00-\x1f\x7f-\x9f]/u.test(q))
      return sendCsv({ error: "invalid search" }, 422);
    lastReportCsvQ = q;
    lastReportRequestSort = sort;
    lastReportCsvFilter = flt.filter;
    assert.equal(
      opts.headers["X-Formalys-Scope"],
      form.user + "/" + form.app,
    );
    if (reportCsvDelay) await reportCsvDelay();
    if (reportCsvForceError)
      return sendCsv(reportCsvForceError.body, reportCsvForceError.status);
    const payload = reportPayload(q, sort, flt.filter);
    if (!payload.ok) return sendCsv(payload.body, payload.status);
    const filename =
      reportCsvDisposition ??
      `attachment; filename="${form.app}-records-r${form.revision}.csv"`;
    return sendCsv("ID,Item\r\n\"1\",\"x\"", 200, {
      "Content-Type": "text/csv; charset=utf-8",
      "Content-Disposition": filename.includes("filename=")
        ? filename
        : `attachment; filename="${filename}"`,
    });
  }
  if (path.startsWith("/api/records?")) {
    const url = new URL(path, "https://demo.test");
    lastRecordsRequest = url;
    recordsGetHits++;
    if (recordsDelay) await recordsDelay();
    const page = Number(url.searchParams.get("page") || 1);
    const q = url.searchParams.get("q") ?? "";
    const sort = parseListSort(url);
    if (sort.invalid) return send({ error: "invalid sort" }, 422);
    const flt = parseListFilter(url);
    if (flt.invalid) return send({ error: "invalid filter" }, 422);
    const matched = matchingReportRows(q, sort, flt.filter);
    const total = matched.length;
    const pageSize = 20;
    const slice = matched.slice((page - 1) * pageSize, page * pageSize);
    return send({
      page,
      total,
      records: slice,
      can_write: recordsListCanWriteOverride ?? recordsCanWrite ?? editable,
      revision: form.revision,
      sort: { by: sort.by, dir: sort.dir },
      filter: filterResponseBody(flt.filter),
    });
  }
  if (path === "/api/records") {
    const data = JSON.parse(opts.body);
    assert.equal(data.revision, form.revision);
    if (data.op === "delete") {
      rows = rows.filter((row) => row.id !== data.id);
      return send({ ok: true, id: data.id, version: data.version });
    }
    if (data.op === "update") {
      const idx = rows.findIndex((row) => row.id === data.id);
      assert(idx >= 0, "update missing row");
      const version = data.version + 1;
      rows[idx] = { id: data.id, version, values: data.values };
      return send({ ok: true, id: data.id, version });
    }
    const nextId = rows.reduce((max, row) => Math.max(max, row.id), 0) + 1;
    rows.push({ id: nextId, version: 1, values: data.values });
    return send({ ok: true, id: nextId, version: 1 });
  }
  if (path === "/api/members/manage") {
    const data = JSON.parse(opts.body);
    if (!membersManageable)
      return send({ error: "permission denied" }, 403);
    if (memberManageNextError) {
      const err = memberManageNextError;
      memberManageNextError = null;
      return send({ error: err.message }, err.status);
    }
    if (data.op === "create") {
      const user = String(data.user ?? "").trim();
      if (!user || !/^[a-z][a-z0-9_-]{0,47}$/.test(user))
        return send({ error: "invalid user identifier" }, 422);
      if (membersList.some((m) => m.user === user))
        return send({ error: "user name is not available" }, 409);
      const key = "issued-key-" + ++memberKeySeq;
      membersList.push({
        user,
        role: "viewer",
        editor: !!data.editor,
      });
      return send({ ok: true, user, key });
    }
    if (data.op === "rotate") {
      const user = String(data.user ?? "");
      const target = membersList.find(
        (m) => m.user === user && m.role === "viewer",
      );
      if (!target) return send({ error: "permission denied" }, 403);
      const key = "rotated-key-" + ++memberKeySeq;
      return send({ ok: true, user, key });
    }
    if (data.op === "remove") {
      const user = String(data.user ?? "");
      const before = membersList.length;
      membersList = membersList.filter(
        (m) => !(m.user === user && m.role === "viewer"),
      );
      if (membersList.length === before)
        return send({ error: "permission denied" }, 403);
      return send({ ok: true, user });
    }
    return send({ error: "invalid member management request" }, 422);
  }
  if (path === "/api/members") {
    if (opts.body) {
      const body = JSON.parse(opts.body);
      grant = body.editor;
      const member = membersList.find((m) => m.user === body.user);
      if (member) member.editor = grant;
      return send({ ok: true });
    }
    const list = membersList.map((m) =>
      m.user === "bob" ? { ...m, editor: grant } : { ...m },
    );
    return send({
      manageable: membersManageable,
      members: list,
    });
  }
  if (path === "/api/audit") {
    auditHits++;
    return send({ events: [] });
  }
  if (path === "/api/views") {
    if (opts?.body) {
      viewsPostHits++;
      const data = JSON.parse(opts.body);
      lastViewsPost = data;
      assert.equal(opts.headers["X-Formalys-Scope"], form.user + "/" + form.app);
      if (!editable || contextEnv !== "DEV")
        return send({ error: "designers only in DEV" }, 403);
      if (viewsPostError) return send(viewsPostError.body, viewsPostError.status);
      if (data.op === "delete") {
        const idx = savedViews.findIndex((v) => v.id === data.id);
        if (idx < 0) return send({ error: "not found" }, 404);
        savedViews.splice(idx, 1);
        return send({ ok: true });
      }
      if (data.op === "create") {
        const name = String(data.name ?? "").trim();
        if (!name || name.length > 60 || /[\x00-\x1f\x7f-\x9f]/u.test(name))
          return send({ error: "invalid view name" }, 422);
        if (
          savedViews.some(
            (v) => v.name.toLowerCase() === name.toLowerCase(),
          )
        )
          return send({ error: "view name already exists" }, 409);
        const id = savedViewsNextId++;
        savedViews.push({
          id,
          name,
          q: data.q ?? "",
          sort: data.sort ?? { by: "id", dir: "desc" },
          filter: data.filter ?? null,
          revision: form.revision,
          valid: true,
        });
        savedViews.sort(
          (a, b) =>
            a.name.localeCompare(b.name, undefined, { sensitivity: "base" }) ||
            a.id - b.id,
        );
        return send({ ok: true, id });
      }
      return send({ error: "unknown op" }, 422);
    }
    viewsListHits++;
    return send({
      views: savedViews.map((v) => ({
        id: v.id,
        name: v.name,
        q: v.q ?? "",
        sort: v.sort ?? { by: "id", dir: "desc" },
        filter: v.filter ?? null,
        revision: v.revision ?? form.revision,
        valid: v.valid !== false,
      })),
    });
  }
  if (path.startsWith("/api/history?")) {
    if (sessionRole !== "designer")
      return send({ error: "designers only" }, 403);
    const url = new URL(path, "https://demo.test");
    const revision = url.searchParams.get("revision");
    if (revision) {
      if (historyDetailDelay) await historyDetailDelay();
      if (Number(revision) === historyDetailFailRevision)
        return send({ error: "missing revision" }, 404);
      const snap = historyStore.find(
        (row) => row.revision === Number(revision),
      );
      if (!snap) return send({ error: "missing revision" }, 404);
      return send({
        revision: snap.revision,
        title: snap.title,
        fields: structuredClone(snap.fields),
      });
    }
    const page = Number(url.searchParams.get("page") || 1);
    historyPagesRequested.push(page);
    if (historyListDelay) await historyListDelay();
    const sorted = [...historyStore].sort((a, b) => b.revision - a.revision);
    const pageSize = 20;
    const slice = sorted.slice((page - 1) * pageSize, page * pageSize);
    return send({
      page,
      more: page * pageSize < sorted.length,
      items: slice.map(
        ({ revision, title, user, at, restored_from }) => ({
          revision,
          title,
          user,
          at,
          restored_from,
        }),
      ),
    });
  }
  if (path.startsWith("/api/layer-label-overrides?")) {
    const url = new URL(path, "https://demo.test");
    const layer = url.searchParams.get("layer");
    layerLabelOverridesRequests.push({
      layer,
      revision: opts.headers["X-Formalys-Form-Revision"],
      scope: opts.headers["X-Formalys-Scope"],
    });
    assert.equal(opts.headers["X-Formalys-Scope"], form.user + "/" + form.app);
    const delay = layerLabelOverridesDelay;
    let body, status = 200;
    if (layerLabelOverridesNextError) {
      const err = layerLabelOverridesNextError;
      layerLabelOverridesNextError = null;
      body = err.body;
      status = err.status;
    } else if (!formBoundLayers) {
      body = { error: "form is not layered" };
      status = 409;
    } else if (sessionRole !== "designer") {
      body = { error: "designers only" };
      status = 403;
    } else {
      const revHdr = opts.headers["X-Formalys-Form-Revision"];
      if (revHdr != null && Number(revHdr) !== form.revision) {
        body = { error: "form changed, reload to see label overrides" };
        status = 409;
      } else if (layerLabelOverridesFixture) {
        body = structuredClone(layerLabelOverridesFixture);
      } else if (!DESIGNER_LAYERS.includes(layer)) {
        body = { error: "invalid query" };
        status = 422;
      } else {
        body = buildLayerLabelOverridesResponse(layer);
      }
    }
    if (delay) await delay();
    return send(body, status);
  }
  if (path.startsWith("/api/field-provenance?")) {
    const url = new URL(path, "https://demo.test");
    const layer = url.searchParams.get("layer");
    const fieldId = url.searchParams.get("field");
    fieldProvenanceRequests.push({
      layer,
      field: fieldId,
      revision: opts.headers["X-Formalys-Form-Revision"],
      scope: opts.headers["X-Formalys-Scope"],
    });
    assert.equal(opts.headers["X-Formalys-Scope"], form.user + "/" + form.app);
    if (fieldProvenanceDelay) await fieldProvenanceDelay();
    if (fieldProvenanceNextError) {
      const err = fieldProvenanceNextError;
      fieldProvenanceNextError = null;
      return send(err.body, err.status);
    }
    if (!formBoundLayers)
      return send({ error: "form is not layered" }, 409);
    if (fieldProvenanceFixture) return send(fieldProvenanceFixture);
    const owner = formBoundLayers.owners[fieldId] || "ISV";
    const row = form.fields.find((f) => f.id === fieldId);
    return send({
      ok: true,
      app: form.app,
      revision: form.revision,
      core: formBoundLayers.core,
      version: formBoundLayers.version,
      through: layer,
      field: {
        id: fieldId,
        owner,
        kind: row?.kind || "text",
        required: !!row?.required,
      },
      steps: [
        {
          layer: owner,
          contribution: "defined",
          defined: row
            ? {
                label: row.label,
                kind: row.kind,
                required: row.required,
                options:
                  row.kind === "choice" ? [...(row.options || [])] : null,
              }
            : null,
          label_override: null,
          options_appended: [],
          options_already_present: [],
          result: row
            ? {
                label: row.label,
                options:
                  row.kind === "choice" ? [...(row.options || [])] : null,
              }
            : { label: "—", options: null },
        },
      ],
      effective: {
        label: row?.label || "—",
        label_layer: owner,
        kind: row?.kind || "text",
        required: !!row?.required,
        options:
          row?.kind === "choice"
            ? (row.options || []).map((value) => ({ value, layer: owner }))
            : [],
      },
      saved_state: true,
    });
  }
  if (path === "/api/core-review") {
    assert.equal(opts.method, "POST");
    assert.equal(opts.headers["X-Formalys-Scope"], "alice/inventory");
    const body = JSON.parse(opts.body || "{}");
    coreReviewRequests.push(structuredClone(body));
    if (!formBoundLayers)
      return send({ error: "app is not bound to a core" }, 409);
    const core = formBoundLayers.core;
    const current_version = formBoundLayers.version;
    const finishList = (payload, status = 200) => {
      if (coreReviewListDelay)
        return new Promise((resolve) =>
          setTimeout(() => resolve(send(payload, status)), coreReviewListDelay),
        );
      return send(payload, status);
    };
    if (body.version === undefined) {
      if (coreReviewListError)
        return finishList({ error: coreReviewListError }, 422);
      return finishList({
        core,
        current_version,
        versions: [...coreReviewVersions],
      });
    }
    const version = Number(body.version);
    const finishImpact = (payload, status = 200) => {
      if (coreReviewImpactDelay)
        return new Promise((resolve) =>
          setTimeout(() => resolve(send(payload, status)), coreReviewImpactDelay),
        );
      return send(payload, status);
    };
    if (coreReviewImpactError)
      return finishImpact({ error: coreReviewImpactError }, 409);
    if (!coreReviewVersions.includes(version))
      return finishImpact({ error: "unknown core version" }, 404);
    const assessment = buildCoreReviewAssessment(version, current_version);
    const impact = buildCoreReviewImpact(version, current_version, core);
    const payload = {
      core,
      current_version,
      versions: [...coreReviewVersions],
      assessment,
    };
    if (impact) payload.impact = impact;
    return finishImpact(payload);
  }
  if (path === "/api/form" || path.startsWith("/api/form?")) {
    const url = new URL(path, "https://demo.test");
    const layer = url.searchParams.get("layer");
    const layersMeta = () =>
      formBoundLayers
        ? { ...structuredClone(formBoundLayers), history: formDesigner }
        : undefined;
    const sessionCanWrite = () => {
      if (form.is_admin) return false;
      if (contextEnv !== "DEV") return false;
      if (sessionRole === "designer" && editable) return true;
      if (recordsCanWrite === true || form.editor === true) return true;
      return !!form.can_write;
    };
    const effectivePayload = () => {
      const out = {
        ...form,
        editable,
        is_admin: !!form.is_admin,
        can_write: sessionCanWrite(),
      };
      const meta = layersMeta();
      if (meta) out.layers = meta;
      return out;
    };
    const layerView = (name) => {
      const rank = layerRank(name);
      const fields = form.fields.filter((f) => {
        if (!f.id) return true;
        const owner = formBoundLayers.owners[f.id] || "DEV";
        return layerRank(owner) <= rank;
      });
      const title = formLayerTitles[name] ?? form.title;
      return {
        ...form,
        title,
        fields: structuredClone(fields),
        editable,
        layers: layersMeta(),
      };
    };
    if (opts?.body) {
      assert.equal(opts.headers["X-Formalys-Scope"], "alice/inventory");
      lastFormPostLayer = layer;
      formPostCount++;
      const data = JSON.parse(opts.body);
      lastFormPostBody = structuredClone(data);
      if (data.revision !== form.revision)
        return send({ error: layer ? "form changed, reload before saving" : "conflict" }, 409);
      if (layer) {
        if (!formBoundLayers || !DESIGNER_LAYERS.includes(layer))
          return send({ error: "invalid layer" }, 422);
        if (!formBoundLayers.editable.includes(layer))
          return send({ error: "permission denied" }, 403);
        if (formLayerSaveConflictOnce) {
          const err = formLayerSaveConflictOnce;
          formLayerSaveConflictOnce = null;
          return send({ error: err }, 409);
        }
        if (formLayerSaveError) return send({ error: formLayerSaveError }, 409);
        if (Array.isArray(data.inherit_labels)) {
          for (const id of data.inherit_labels) {
            delete devLabelOverrides[id];
            const posted = data.fields.find((f) => f.id === id);
            const idx = form.fields.findIndex((f) => f.id === id);
            if (posted && idx >= 0) form.fields[idx].label = posted.label;
          }
        }
        if (data.fields) {
          if (formSaveForceLocked)
            return send({ error: "fields locked while records exist" }, 409);
          const rank = layerRank(layer);
          for (const field of data.fields) {
            const idx = form.fields.findIndex((f) => f.id === field.id);
            const owner = field.id
              ? formBoundLayers.owners[field.id] || "DEV"
              : layer;
            if (field.id && layerRank(owner) < rank) {
              if (idx < 0) continue;
              form.fields[idx].label = field.label;
              if (field.kind === "choice" && field.options) {
                const base = form.fields[idx].options || [];
                const next = field.options;
                if (next.length >= base.length && base.every((o, i) => o === next[i]))
                  form.fields[idx].options = [...next];
              }
              continue;
            }
            if (idx >= 0) {
              form.fields[idx] = { ...form.fields[idx], ...field };
            } else {
              const copy = structuredClone(field);
              issueFieldIds([copy]);
              formBoundLayers.owners[copy.id] = layer;
              form.fields.push(copy);
            }
          }
        }
        if (data.title) {
          formLayerTitles[layer] = data.title;
          if (layer === "CUS") form.title = data.title;
        }
        form.revision++;
        if (Array.isArray(data.inherit_labels) && data.inherit_labels.length)
          return send(layerView(layer));
        return send(effectivePayload());
      }
      if (data.fields) {
        if (formSaveForceLocked)
          return send({ error: "fields locked while records exist" }, 409);
        const beforeFields = structuredClone(form.fields);
        if (rows.length && !fieldsEvolveCompatible(form, data))
          return send({ error: "fields locked while records exist" }, 409);
        form = { ...form, ...data, revision: form.revision + 1 };
        if (rows.length) {
          issueFieldIds(form.fields);
          for (const row of rows)
            row.values = projectRowValues(
              beforeFields,
              form.fields,
              row.values,
            );
        } else issueFieldIds(form.fields);
      } else form = { ...form, ...data, revision: form.revision + 1 };
      return send(effectivePayload());
    }
    lastFormGetLayer = layer;
    formLayerGetLog.push(layer);
    if (layer) {
      if (!formBoundLayers || !DESIGNER_LAYERS.includes(layer))
        return send({ error: "invalid layer" }, 422);
      return send(layerView(layer));
    }
    if (formComposedGetDelay) {
      const delay = formComposedGetDelay;
      formComposedGetDelay = null;
      await delay();
    }
    if (formComposedGetErrorOnce) {
      const err = formComposedGetErrorOnce;
      formComposedGetErrorOnce = null;
      return send({ error: err }, 503);
    }
    if (formComposedGetAheadOnce) {
      formComposedGetAheadOnce = false;
      const payload = effectivePayload();
      return send({ ...payload, revision: payload.revision + 1 });
    }
    return send(effectivePayload());
  }
  if (path === "/api/restore") {
    restoreAttempts++;
    const data = JSON.parse(opts.body);
    if (data.revision !== form.revision)
      return send({ error: "stale current revision" }, 409);
    const snap = historyStore.find((row) => row.revision === data.source);
    if (!snap) return send({ error: "missing source" }, 404);
    restoreHits++;
    form = {
      ...form,
      title: snap.title,
      fields: structuredClone(snap.fields),
      revision: form.revision + 1,
    };
    historyStore.unshift({
      revision: form.revision,
      title: form.title,
      user: form.user,
      at: 1_800_000_000,
      restored_from: data.source,
      fields: structuredClone(form.fields),
    });
    return send({ ok: true, revision: form.revision });
  }
  if (path === "/api/my-access") {
    myAccessRequests.push({
      scope: opts.headers["X-Formalys-Scope"],
      cache: opts.cache,
    });
    assert.equal(opts.headers["X-Formalys-Scope"], form.user + "/" + form.app);
    assert.equal(opts.cache, "no-store");
    const finish = (body, status = 200) => {
      if (myAccessDeferred) {
        return new Promise((resolve) => {
          myAccessDeferred.push(() => resolve(send(body, status)));
        });
      }
      return send(body, status);
    };
    if (myAccessNextError) {
      const err = myAccessNextError;
      myAccessNextError = null;
      return finish({ error: err.message }, err.status);
    }
    if (myAccessFixture) return finish(structuredClone(myAccessFixture));
    return finish(buildMyAccessResponse());
  }
  if (path === "/api/my-sessions") {
    mySessionsRequests.push({
      scope: opts.headers["X-Formalys-Scope"],
      cache: opts.cache,
    });
    assert.equal(opts.headers["X-Formalys-Scope"], form.user + "/" + form.app);
    assert.equal(opts.cache, "no-store");
    const finish = (body, status = 200) => {
      if (mySessionsDeferred) {
        return new Promise((resolve) => {
          mySessionsDeferred.push(() => resolve(send(body, status)));
        });
      }
      return send(body, status);
    };
    if (mySessionsNextError) {
      const err = mySessionsNextError;
      mySessionsNextError = null;
      return finish({ error: err.message }, err.status);
    }
    if (mySessionsFixture) return finish(structuredClone(mySessionsFixture));
    return finish(buildMySessionsResponse());
  }
  if (path === "/api/my-sessions/sign-out-others") {
    assert.equal(opts.method, "POST");
    assert.equal(opts.headers["Content-Type"], "application/json");
    const body = JSON.parse(opts.body || "{}");
    mySessionsSignOutRequests.push({
      scope: opts.headers["X-Formalys-Scope"],
      body,
    });
    assert.equal(opts.headers["X-Formalys-Scope"], form.user + "/" + form.app);
    const finish = (payload, status = 200) => {
      if (mySessionsSignOutDeferred) {
        return new Promise((resolve) => {
          mySessionsSignOutDeferred.push(() => resolve(send(payload, status)));
        });
      }
      return send(payload, status);
    };
    if (mySessionsSignOutNextError) {
      const err = mySessionsSignOutNextError;
      mySessionsSignOutNextError = null;
      return finish({ error: err.message }, err.status);
    }
    const revoked =
      mySessionsFixture?.other_active_sessions ??
      buildMySessionsResponse().other_active_sessions;
    return finish({
      ok: true,
      revoked,
      expires_at: 1_800_000_000,
      expires_in_seconds: 1790,
      other_active_sessions: 0,
    });
  }
  throw new Error("Unhandled fetch path: " + path);
};
const tick = () => new Promise((r) => setImmediate(r));
const flush = async (n = 4) => {
  for (let i = 0; i < n; i++) await tick();
};
const click = async (id) => {
  $(id).click();
  await flush();
};
async function login() {
  $("key-input").value = "a".repeat(64);
  await click("btn-login-submit");
  assert.equal($("key-input").value, "");
  assert(!$("view-workspace").hidden);
}
function fill(el, value) {
  el.value = value;
  el.dispatchEvent(new w.Event("input"));
}
(async () => {
  w.eval(fs.readFileSync("web/app.js", "utf8"));
  await flush(24);
  assert(!$("view-login").hidden);
  assert($("catalog-panel"));
  assert(d.querySelector('link[href="/catalog.css"]'));
  await login();
  await flush(48);
  assert(d.querySelector(".history-panel"));
  assert(!$("history-panel").hidden);
  assert.equal($("history-list").children.length, 20);
  assert(!$("history-pager").hidden);
  assert(!$("btn-history-next").disabled, "history next should be enabled on page 1");
  await click("btn-history-next");
  await flush(12);
  assert(historyPagesRequested.includes(2), "expected history page 2 fetch, got " + historyPagesRequested);
  assert.equal($("history-pager-meta").textContent, "Page 2");
  assert.equal($("history-list").children.length, 5);
  $("history-list").firstElementChild.click();
  await flush();
  assert(!$("history-compare").hidden);
  assert(d.querySelector(".history-changed"));
  assert(!$("history-actions").hidden);
  assert($("btn-history-restore").hidden === false);
  assert($("history-list").firstElementChild.getAttribute("aria-current"));
  fill($("form-title-input"), "Draft before restore");
  $("history-list").lastElementChild.click();
  await flush();
  assert($("confirm-bar").hidden, "browsing history must not discard drafts");
  historyDetailFailRevision = 1;
  $("history-list").lastElementChild.click();
  await flush(12);
  assert($("history-compare").hidden);
  assert($("history-actions").hidden);
  assert(!$("history-error").hidden);
  assert($("history-error").textContent.includes("missing revision"));
  historyDetailFailRevision = null;
  $("history-list").firstElementChild.click();
  await flush();
  $("btn-history-restore").click();
  await flush();
  assert(!$("confirm-bar").hidden);
  assert(
    $("confirm-bar-message").textContent.includes(
      "unsaved editor and studio settings",
    ),
  );
  await click("btn-confirm-no");
  assert.equal($("form-title-input").value, "Draft before restore");
  $("btn-history-restore").click();
  await flush();
  await click("btn-confirm-yes");
  await flush(12);
  assert.equal(restoreHits, 1);
  assert.equal(form.revision, 2);
  assert.equal(form.title, "Title 5");
  assert.equal($("form-title-input").value, "Title 5");
  assert(!$("workspace-notice").hidden);
  assert(
    $("workspace-notice-text").textContent.includes(
      "Restored revision " + 5 + " as revision 2",
    ),
  );
  form.revision++;
  historyStore = historySnapshots();
  fill($("form-title-input"), "Stale draft");
  await click("btn-history-prev");
  $("history-list").firstElementChild.click();
  await flush(12);
  assert(!$("history-compare").hidden);
  assert(!$("btn-history-restore").disabled);
  await click("btn-history-restore");
  await flush(12);
  await click("btn-confirm-yes");
  await flush(12);
  assert.equal(restoreAttempts, 2, "expected a second restore attempt");
  assert.equal(restoreHits, 1, "stale restore must not commit");
  assert.equal($("form-title-input").value, "Stale draft");
  assert(!$("workspace-error").hidden);
  assert(
    $("workspace-error-text").textContent.includes("changed before restore"),
  );
  await click("btn-dismiss-error");
  form.revision = 1;
  form.title = "Inventory";
  form.fields = [{ label: "Item", kind: "text", required: true }];
  catalog.revision = 1;
  historyStore = historySnapshots();
  await click("btn-reload");
  await click("btn-confirm-yes");
  await flush(12);
  assert.equal($("tab-records").textContent, "Rows");
  historyListDelay = () => new Promise((r) => setTimeout(r, 80));
  await click("btn-logout");
  assert(!auth);
  await login();
  await flush(2);
  await click("btn-logout");
  assert(!auth);
  historyListDelay = null;
  await login();
  await flush(24);
  assert($("history-compare").hidden);
  assert.equal($("history-list").children.length, 20);
  assert.equal($("tab-designer").textContent, "Studio");
  const catalogName = d.querySelector("#catalog-form input");
  const styles = d.createElement("style");
  styles.textContent = fs.readFileSync("web/catalog.css", "utf8");
  d.head.append(styles);
  const description = d.querySelector("#catalog-form textarea");
  assert.notEqual(w.getComputedStyle(description).display, "none");
  fill(description, "Inventory demo");
  fill(catalogName, "Shelf tracker");
  await click("btn-save-catalog");
  assert.equal(catalog.revision, 2);
  assert.equal(catalog.name, "Shelf tracker");
  assert.equal(catalog.description, "Inventory demo");
  await click("btn-add-field-top");
  assert.equal($("field-list").children.length, 2);
  fill($("field-list").lastChild.querySelector("input"), "ภาษาไทย <img>");
  assert(!d.querySelector("img"));
  $("field-list").lastChild.querySelector("button").click();
  await click("btn-save");
  assert.equal(form.revision, 2);
  assert.equal(form.fields[0].label, "ภาษาไทย <img>");
  form.revision++;
  form.title = "Changed by someone else";
  fill($("form-title-input"), "My draft");
  await click("btn-save");
  assert(!$("conflict-panel").hidden);
  assert.equal($("form-title-input").value, "My draft");
  await click("btn-conflict-rebase");
  await click("btn-save");
  assert.equal(form.revision, 4);
  assert.equal(form.title, "My draft");
  fill($("form-title-input"), "Rescue me");
  auth = false;
  await click("btn-save");
  assert(!$("view-login").hidden);
  form.revision++;
  await login();
  assert.equal($("form-title-input").value, "Rescue me");
  assert(!$("conflict-panel").hidden);
  await click("btn-conflict-rebase");
  await click("btn-save");
  assert.equal(form.title, "Rescue me");
  fill(catalogName, "Held catalog");
  auth = false;
  await click("btn-save-catalog");
  form.user = "other";
  editable = false;
  await login();
  assert.notEqual(
    d.querySelector("#catalog-form input").value,
    "Held catalog",
  );
  fill($("form-title-input"), "Private draft");
  auth = false;
  await click("btn-save");
  form.user = "other";
  editable = false;
  await login();
  assert.equal($("form-title-input").value, "Rescue me");
  await click("btn-logout");
  assert(!auth);
  await login();
  assert($("btn-save").hidden);
  assert($("form-title-input").readOnly);
  assert($("btn-add-field-top").hidden);
  await click("tab-records");
  assert($("data-pane").textContent.includes("Read-only records"));
  assert($("tab-members").hidden);
  await click("btn-logout");
  sessionRole = "viewer";
  editable = true;
  form.user = "alice";
  await login();
  assert($("history-panel").hidden);
  await click("btn-logout");
  sessionRole = "designer";
  editable = true;
  form.user = "alice";
  form.fields = ["text", "number", "date", "checkbox"].map((kind) => ({
    label: kind,
    kind,
    required: true,
  }));
  await login();
  await click("tab-records");
  await dataButton("New record");
  const inputs = d.querySelectorAll(".data-form input");
  assert.equal(inputs.length, 4);
  for (const value of ["   ", "a".repeat(501)]) {
    fill(inputs[0], value);
    assert(!inputs[0].checkValidity());
  }
  fill(inputs[0], "มะนาว <img>");
  fill(inputs[1], "12.5");
  fill(inputs[2], "2028-02-29");
  inputs[3].click();
  await dataButton("Save record");
  assert.deepEqual(rows[0].values, ["มะนาว <img>", 12.5, "2028-02-29", true]);
  assert(!d.querySelector("img"));
  await dataButton("Edit");
  fill(d.querySelector(".data-form input"), "Updated");
  await dataButton("Save record");
  assert.equal(rows[0].version, 2);
  await dataButton("Delete");
  assert.equal(rows.length, 0);
  await click("btn-logout");
  form.user = "carol";
  editable = false;
  form.is_admin = true;
  await login();
  assert(!$("tab-members").hidden);
  await click("tab-members");
  await dataButton("Grant editing");
  assert(grant);
  await dataButton("Revoke editing");
  assert(!grant);
  membersList = [
    { user: "bob", role: "viewer", editor: grant },
    { user: "alice", role: "designer", editor: true },
    { user: "dave", role: "app-admin", editor: false },
  ];
  await dataButton("Refresh");
  await flush();
  const rowButtons = (user) => {
    const row = [...d.querySelectorAll(".data-table tbody tr")].find((tr) =>
      tr.cells[0].textContent.includes(user),
    );
    assert(row, "row " + user);
    return [...row.querySelectorAll("button")].map((b) => b.textContent);
  };
  assert(rowButtons("bob").includes("Rotate key"));
  assert(rowButtons("bob").includes("Remove"));
  assert(!rowButtons("alice").includes("Rotate key"));
  assert(!rowButtons("alice").includes("Remove"));
  assert(!rowButtons("dave").includes("Rotate key"));
  assert(!rowButtons("dave").includes("Remove"));
  fill($("member-user"), "jane");
  await dataButton("Add viewer");
  await flush(8);
  const keyBox = d.querySelector(".member-key-box");
  assert(keyBox);
  const keyValue = d.querySelector(".member-key-value");
  assert.equal(keyValue.textContent, "issued-key-1");
  assert(keyBox.textContent.includes("jane"));
  assert(keyBox.textContent.includes("created"));
  await dataButton("Dismiss");
  assert(!d.querySelector(".member-key-box"));
  memberManageNextError = {
    status: 409,
    message: "user name is not available",
  };
  fill($("member-user"), "jane");
  await dataButton("Add viewer");
  await flush(8);
  const inline409 = d.querySelector(".member-error");
  assert(!inline409.hidden);
  assert.equal(inline409.textContent, "user name is not available");
  memberManageNextError = {
    status: 422,
    message: "invalid user identifier",
  };
  fill($("member-user"), "Bad");
  await dataButton("Add viewer");
  await flush(8);
  assert.equal(
    d.querySelector(".member-error").textContent,
    "invalid user identifier",
  );
  await dataButton("Rotate key");
  await flush();
  assert(!$("confirm-bar").hidden);
  await click("btn-confirm-yes");
  await flush(8);
  assert.equal(d.querySelector(".member-key-value").textContent, "rotated-key-2");
  assert(d.querySelector(".member-key-box").textContent.includes("rotated"));
  await dataButton("Remove");
  await flush();
  await click("btn-confirm-yes");
  await flush(8);
  assert(
    ![...d.querySelectorAll(".data-table tbody tr")].some((tr) =>
      tr.cells[0].textContent.includes("bob"),
    ),
  );
  assert(!$("workspace-notice").hidden);
  assert($("workspace-notice-text").textContent.includes('Removed viewer "bob"'));
  assert(!d.querySelector(".member-key-box"), "removing the viewer clears its shown key");
  fill($("member-user"), "newbie");
  await dataButton("Add viewer");
  await flush(8);
  assert(d.querySelector(".member-key-box"));
  await click("tab-records");
  await flush();
  assert(!d.querySelector(".member-key-box"));
  await click("tab-members");
  await flush(8);
  membersManageable = false;
  await dataButton("Refresh");
  await flush(8);
  assert(!d.querySelector(".member-create-form"));
  assert(
    ![...d.querySelectorAll("#data-pane button")].some(
      (b) => b.textContent === "Rotate key" || b.textContent === "Remove",
    ),
  );
  membersManageable = true;
  membersList = [{ user: "bob", role: "viewer", editor: false }];
  grant = false;
  await click("btn-logout");
  form.user = "alice";
  editable = true;
  form.is_admin = false;
  await login();
  await click("tab-designer");
  const kindSelect = $("field-list").firstElementChild.querySelector(
    "select.select-input",
  );
  kindSelect.value = "choice";
  kindSelect.dispatchEvent(new w.Event("change", { bubbles: true }));
  await flush();
  const options = d.querySelector(".choice-options");
  assert(options);
  fill(options, "Red\nBlue");
  await click("btn-save");
  assert.equal(form.fields[0].kind, "choice");
  assert.deepEqual(form.fields[0].options, ["Red", "Blue"]);
  assert(d.querySelector("#preview-fields select"));
  await click("tab-records");
  form.fields.push({
    label: "Parent",
    kind: "reference",
    required: false,
  });
  const baseValues = () => {
    const values = Array(form.fields.length).fill(null);
    values[0] = "Red";
    values[1] = 1;
    values[2] = "2020-01-01";
    values[3] = true;
    return values;
  };
  rows = Array.from({ length: 25 }, (_, i) => {
    const id = i + 1;
    const values = baseValues();
    if (id === 4) values[4] = 3;
    return { id, version: 1, values };
  });
  await click("tab-records");
  await flush(8);
  const sortHeader = (label) =>
    [...d.querySelectorAll(".data-table thead .sort-button")].find(
      (b) => b.textContent === label,
    );
  const reportMetaValue = (term) => {
    const dt = [...d.querySelectorAll(".report-meta dt")].find(
      (node) => node.textContent === term,
    );
    assert(dt, "meta " + term);
    return dt.nextElementSibling;
  };
  assert(sortHeader("ID"));
  assert.equal(lastRecordsRequest.searchParams.get("sort"), null);
  assert.equal(lastRecordsRequest.searchParams.get("dir"), null);
  assert.equal(sortHeader("ID").closest("th").getAttribute("aria-sort"), "descending");
  sortHeader("text").click();
  await flush(8);
  assert.equal(lastRecordsRequest.searchParams.get("sort"), "0");
  assert.equal(lastRecordsRequest.searchParams.get("dir"), "asc");
  assert.equal(lastRecordsRequest.searchParams.get("page"), "1");
  assert.equal(
    sortHeader("text").closest("th").getAttribute("aria-sort"),
    "ascending",
  );
  sortHeader("text").click();
  await flush(8);
  assert.equal(lastRecordsRequest.searchParams.get("dir"), "desc");
  sortHeader("ID").click();
  await flush(8);
  assert.equal(lastRecordsRequest.searchParams.get("sort"), "id");
  assert.equal(lastRecordsRequest.searchParams.get("dir"), "asc");
  assert.equal(sortHeader("ID").closest("th").getAttribute("aria-sort"), "ascending");
  form.fields[0].label = "<img onerror=x>";
  await click("tab-records");
  await flush(8);
  assert.equal(sortHeader("<img onerror=x>").textContent, "<img onerror=x>");
  assert(!d.querySelector(".data-table thead img"));
  assert.equal(lastRecordsRequest.searchParams.get("sort"), null);
  assert.equal(sortHeader("ID").closest("th").getAttribute("aria-sort"), "descending");
  sortHeader("ID").click();
  await flush(8);
  assert.equal(lastRecordsRequest.searchParams.get("sort"), "id");
  assert.equal(lastRecordsRequest.searchParams.get("dir"), "asc");
  const listPager = d.querySelector("#data-pane > .data-pager");
  assert(listPager);
  listPager.querySelectorAll("button")[1].click();
  await flush(8);
  assert.equal(lastRecordsRequest.searchParams.get("sort"), "id");
  assert.equal(lastRecordsRequest.searchParams.get("dir"), "asc");
  assert.equal(lastRecordsRequest.searchParams.get("page"), "2");
  const recordsSearch = d.querySelector('#data-pane input[type="search"]');
  fill(recordsSearch, "Red");
  recordsSearch.form.requestSubmit();
  await flush(8);
  assert.equal(lastRecordsRequest.searchParams.get("q"), "Red");
  assert.equal(lastRecordsRequest.searchParams.get("sort"), "id");
  fill(recordsSearch, "");
  recordsSearch.form.requestSubmit();
  await flush(8);
  sortHeader("ID").click();
  await flush(8);
  assert.equal(lastRecordsRequest.searchParams.get("sort"), null);
  assert.equal(lastRecordsRequest.searchParams.get("dir"), null);
  assert.equal(sortHeader("ID").closest("th").getAttribute("aria-sort"), "descending");
  d.querySelector("#data-pane > .data-pager")
    .querySelectorAll("button")[1]
    .click();
  await flush(8);
  assert.equal(lastRecordsRequest.searchParams.get("page"), "2");
  const row4 = [...d.querySelectorAll(".data-table tbody tr")].find(
    (tr) => tr.cells[0].textContent === "4",
  );
  assert(row4, "record #4 on page 2");
  row4.querySelector("button").click();
  await flush();
  const refInput = d.querySelector(".data-form .reference-picker input");
  assert(refInput);
  assert.equal(refInput.value, "3");
  const datalist = d.querySelector(".data-form datalist");
  assert(
    [...datalist.options].some((opt) => opt.value === "3"),
    "saved reference id kept when not on page 1",
  );
  const suggestPager = d.querySelector(".reference-suggest-pager");
  assert(suggestPager);
  suggestPager.querySelectorAll("button")[1].click();
  await flush();
  assert(
  [...datalist.options].some((opt) => opt.value === "5"),
    "reference suggestions page forward",
  );
  fill(refInput, "25");
  await dataButton("Save record");
  assert.equal(rows.find((row) => row.id === 4).values[4], 25);
  await dataButton("Download export");
  assert.equal(exportHits, 1);
  const importPkg = {
    format: "formalys.records.v1",
    app: form.app,
    fields: form.fields,
    rows: [{ id: 7, values: ["imported", null, null, null, 5] }],
  };
  const fileInput = d.querySelector('.transfer-panel input[type="file"]');
  const pick = new w.File([JSON.stringify(importPkg)], "pkg.json", {
    type: "application/json",
  });
  setInputFiles(fileInput, [pick]);
  await dataButton("Preview import");
  await flush(12);
  const importPreview = d.querySelector(".transfer-import-preview");
  assert(importPreview && importPreview.textContent.includes("1"));
  await dataButton("Confirm import");
  assert(importCommitted);
  const csvFileInput = d.querySelector(
    '.csv-import-controls input[aria-label="Import records CSV"]',
  );
  assert(csvFileInput, "CSV import file input");
  await dataButton("Preview CSV import");
  const csvErrNoFile = d.querySelector(".csv-import-error");
  assert.equal(csvErrNoFile.textContent, "Choose a CSV file first.");
  assert(!csvErrNoFile.hidden);
  const csvPick = new w.File(["ID,Item\r\n1,Alpha\r\n2,Beta"], "rows.csv", {
    type: "text/csv",
  });
  setInputFiles(csvFileInput, [csvPick]);
  const auditBeforeCsvApply = auditHits;
  const recordsGetsBeforeCsvApply = recordsGetHits;
  const csvPreviewHitsBefore = csvImportPreviewHits;
  await dataButton("Preview CSV import");
  assert.equal(csvImportPreviewHits, csvPreviewHitsBefore + 1);
  const csvPreview = d.querySelector(".csv-import-preview");
  assert(
    csvPreview.textContent.includes("2 records to add"),
    "CSV preview count",
  );
  assert(
    csvPreview.textContent.includes("ID column ignored"),
    "CSV preview ignored ID column",
  );
  csvImportNextError = {
    status: 422,
    message: "csv row failed form validation",
  };
  await dataButton("Preview CSV import");
  assert.equal(
    d.querySelector(".csv-import-error").textContent,
    "csv row failed form validation",
  );
  csvImportNextError = null;
  setInputFiles(csvFileInput, [csvPick]);
  await dataButton("Preview CSV import");
  csvImportNextError = {
    status: 409,
    message: "preview expired or changed, preview again",
  };
  await dataButton("Apply CSV import");
  assert.equal(
    d.querySelector(".csv-import-error").textContent,
    "preview expired or changed, preview again",
  );
  assert(
    !d.querySelector(".csv-import-preview").textContent.includes("CSV ready"),
    "409 apply clears CSV preview",
  );
  setInputFiles(csvFileInput, [csvPick]);
  await dataButton("Preview CSV import");
  csvImportNextError = null;
  assert(
    d.querySelector(".csv-import-preview").textContent.includes("2 records"),
  );
  await click("tab-designer");
  await flush();
  assert(!$("confirm-bar").hidden, "csv import preview guarded on tab change");
  await click("btn-confirm-no");
  await flush();
  assert(
    d.querySelector(".csv-import-preview").textContent.includes("2 records"),
    "csv import preview kept after tab change cancel",
  );
  [...d.querySelectorAll(".csv-import-preview button")]
    .find((b) => b.textContent === "Cancel CSV import")
    .click();
  await flush();
  assert(
    !d.querySelector(".csv-import-preview").textContent.includes("CSV ready"),
  );
  setInputFiles(csvFileInput, [csvPick]);
  await dataButton("Preview CSV import");
  await dataButton("Apply CSV import");
  assert(csvImportCommitted);
  assert.equal(recordsGetHits, recordsGetsBeforeCsvApply + 1);
  assert.equal(auditHits, auditBeforeCsvApply + 1);
  assert(
    rows.some((r) => r.values[0] === "csv-row-one"),
    "CSV import appended rows",
  );
  assert(
    !d.querySelector(".csv-import-preview").textContent.includes("CSV ready"),
    "CSV preview cleared after apply",
  );
  assert($("record-report"));
  assert.equal($("record-report").parentElement, d.body);
  rows.push({
    id: 26,
    version: 1,
    values: ["XSS <img onerror=alert(1)>", null, null, null, null],
  });
  await click("tab-records");
  await flush(8);
  sortHeader("ID").click();
  await flush(8);
  assert.equal(lastRecordsRequest.searchParams.get("dir"), "asc");
  const reportBtn = reportButton();
  reportBtn.focus();
  await reportBtn.click();
  await flush(8);
  assert.equal(lastReportRequestSort.by, "id");
  assert.equal(lastReportRequestSort.dir, "asc");
  assert(!lastSummaryRequest.searchParams.has("sort"));
  assert(!lastSummaryRequest.searchParams.has("dir"));
  assert.equal(reportMetaValue("Sort").textContent, "Sorted by ID (ascending)");
  assert(d.body.classList.contains("report-open"));
  assert(!$("record-report").hidden);
  const shell = d.querySelector(".app-shell");
  assert.equal(w.getComputedStyle(shell).display, "none");
  assert(!$("btn-report-print").disabled);
  assert(!$("btn-report-csv").disabled);
  assert.equal(d.querySelector(".report-meta dd").textContent, "inventory");
  assert(d.querySelector(".report-table"));
  const xssCell = [...d.querySelectorAll(".report-table td")].find((td) =>
    td.textContent.includes("<img"),
  );
  assert(xssCell, "report row rendered");
  assert(!d.querySelector("#record-report img"));
  assert.equal(xssCell.dataset.label, "<img onerror=x>");
  assert.equal(summaryHits, 1);
  const firstSummary = d.querySelector(".report-summary");
  assert(firstSummary, "summary with choice/checkbox fields");
  assert.equal(
    firstSummary.querySelector(".summary-total").textContent,
    matchingReportRows("").length + " matching records",
  );
  assert(firstSummary.querySelector(".summary-bars[aria-label]"));
  assert.equal(firstSummary.querySelectorAll("[style]").length, 0);
  rows.push({
    id: 27,
    version: 1,
    values: ["Purple", 1, "2020-01-01", false, null],
  });
  rows.push({
    id: 28,
    version: 1,
    values: [null, 1, "2020-01-01", false, null],
  });
  $("btn-report-close").click();
  await flush();
  const openReportForFilter = reportButton();
  openReportForFilter.focus();
  openReportForFilter.click();
  await flush(8);
  const summaryForFilter = d.querySelector(".report-summary");
  const otherItem = [...summaryForFilter.querySelectorAll(".summary-item")].find(
    (li) =>
      li.querySelector(".summary-value")?.textContent === "Other" ||
      (!li.querySelector(".summary-filter") &&
        li.textContent.includes("Other")),
  );
  assert(otherItem, "Other legend row");
  assert(!otherItem.querySelector(".summary-filter"), "Other is not clickable");
  const blankFilter = [
    ...summaryForFilter.querySelectorAll(".summary-filter"),
  ].find((b) => b.textContent === "Blank");
  assert(blankFilter, "blank filter control");
  blankFilter.click();
  await flush(16);
  assert.equal(lastRecordsRequest.searchParams.get("page"), "1");
  assert.equal(lastRecordsRequest.searchParams.get("sort"), "id");
  assert.equal(lastRecordsRequest.searchParams.get("dir"), "asc");
  assert.equal(lastRecordsRequest.searchParams.get("blank"), "true");
  assert.equal(lastRecordsRequest.searchParams.get("field"), "0");
  assert.deepEqual(lastReportRequestFilter, { field: 0, blank: true });
  assert.deepEqual(lastSummaryRequestFilter, { field: 0, blank: true });
  assert(!lastSummaryRequest.searchParams.has("sort"));
  assert(!lastSummaryRequest.searchParams.has("dir"));
  assert.equal(
    reportMetaValue("Field filter").textContent,
    form.fields[0].label + ": Blank",
  );
  const yesFilter = [
    ...d.querySelector(".report-summary").querySelectorAll(".summary-filter"),
  ].find((b) => b.textContent === "Yes");
  assert(yesFilter, "checkbox yes filter");
  yesFilter.click();
  await flush(16);
  assert.equal(lastRecordsRequest.searchParams.get("field"), "3");
  assert.equal(lastRecordsRequest.searchParams.get("value"), "true");
  assert.equal(
    reportMetaValue("Field filter").textContent,
    form.fields[3].label + ": Yes",
  );
  const csvHitsBeforeFilter = reportCsvHits;
  $("btn-report-csv").click();
  await flush(8);
  assert.equal(reportCsvHits, csvHitsBeforeFilter + 1);
  assert.deepEqual(lastReportCsvFilter, { field: 3, value: true });
  const redFilter = [
    ...d.querySelector(".report-summary").querySelectorAll(".summary-filter"),
  ].find((b) => b.textContent === "Red");
  assert(redFilter, "choice filter control");
  const reportHitsBeforeFilter = reportHits;
  redFilter.click();
  await flush(16);
  assert.equal(lastRecordsRequest.searchParams.get("field"), "0");
  assert.equal(lastRecordsRequest.searchParams.get("value"), "Red");
  assert.equal(reportHits, reportHitsBeforeFilter + 1);
  const redPressed = [
    ...d.querySelector(".report-summary").querySelectorAll(".summary-filter"),
  ].find((b) => b.textContent === "Red");
  assert.equal(redPressed.getAttribute("aria-pressed"), "true");
  assert.equal(
    reportMetaValue("Field filter").textContent,
    form.fields[0].label + ": Red",
  );
  const filterChip = d.querySelector(".records-filter");
  assert(filterChip);
  assert.equal(
    filterChip.querySelector("span").textContent,
    form.fields[0].label + ": Red",
  );
  d.querySelector(".records-filter button").click();
  await flush(16);
  assert.equal(lastRecordsRequest.searchParams.get("field"), null);
  assert.equal(
    reportMetaValue("Field filter").textContent,
    "None",
  );
  assert(!d.querySelector(".records-filter"));
  d.dispatchEvent(
    new w.KeyboardEvent("keydown", { key: "Escape", bubbles: true }),
  );
  await flush();
  assert($("record-report").hidden);
  assert(!d.body.classList.contains("report-open"));
  assert.equal(d.activeElement, reportButton(), "focus returns to Report");
  const search = d.querySelector('#data-pane input[type="search"]');
  fill(search, "nomatch-filter-xyz");
  search.form.requestSubmit();
  await flush(8);
  const reportHitsBeforeNomatch = reportHits;
  reportButton().click();
  await flush(8);
  assert.equal(reportHits, reportHitsBeforeNomatch + 1);
  assert(d.querySelector(".report-empty"));
  fill(search, "");
  search.form.requestSubmit();
  await flush(8);
  reportButton().click();
  await flush(8);
  assert.equal(reportHits, reportHitsBeforeNomatch + 2);
  $("btn-report-close").click();
  await flush();
  const draftReportBtn = reportButton();
  await click("tab-designer");
  fill($("form-title-input"), "Studio draft");
  await click("tab-records");
  await flush(8);
  draftReportBtn.click();
  await flush(8);
  assert.equal($("form-title-input").value, "Studio draft");
  $("btn-report-close").click();
  await flush();
  await click("tab-records");
  if (!$("confirm-bar").hidden) await click("btn-confirm-yes");
  await flush(8);
  sortHeader("date").click();
  await flush(8);
  assert.equal(lastRecordsRequest.searchParams.get("sort"), "2");
  // Re-sorting inside the open report re-sorts the Records list too, so the
  // list, the report and the CSV keep one applied sort.
  reportButton().click();
  await flush(8);
  assert.deepEqual(
    [lastReportRequestSort.by, lastReportRequestSort.dir],
    [2, "asc"],
  );
  const reportSortHeader = (label) =>
    [...d.querySelectorAll(".report-table thead .sort-button")].find(
      (b) => b.textContent === label,
    );
  const firstLabel = form.fields[0].label;
  reportSortHeader(firstLabel).click();
  await flush(12);
  assert.equal(lastRecordsRequest.searchParams.get("sort"), "0");
  assert.equal(lastRecordsRequest.searchParams.get("dir"), "asc");
  assert.equal(lastRecordsRequest.searchParams.get("page"), "1");
  assert.deepEqual(
    [lastReportRequestSort.by, lastReportRequestSort.dir],
    [0, "asc"],
  );
  assert.equal(
    reportSortHeader(firstLabel).closest("th").getAttribute("aria-sort"),
    "ascending",
  );
  assert.equal(
    reportMetaValue("Sort").textContent,
    "Sorted by " + firstLabel + " (ascending)",
  );
  $("btn-report-csv").click();
  await flush(8);
  assert.deepEqual(
    [lastReportRequestSort.by, lastReportRequestSort.dir],
    [0, "asc"],
  );
  $("btn-report-close").click();
  await flush();
  assert.equal(
    sortHeader(firstLabel).closest("th").getAttribute("aria-sort"),
    "ascending",
    "list follows a sort chosen in the report",
  );
  assert.equal(sortHeader("date").closest("th").getAttribute("aria-sort"), "none");
  reportButton().click();
  await flush(8);
  assert.deepEqual(
    [lastReportRequestSort.by, lastReportRequestSort.dir],
    [0, "asc"],
  );
  $("btn-report-close").click();
  await flush();
  // An unsaved record edit blocks re-sorting from the report instead of
  // being silently discarded by the list reload.
  await dataButton("New record");
  const draftInput = d.querySelector(".data-form input");
  draftInput.value = draftInput.type === "number" ? "7" : "unsaved draft";
  const draftValue = draftInput.value;
  assert(draftValue);
  draftInput.dispatchEvent(new w.Event("input", { bubbles: true }));
  reportButton().click();
  await flush(8);
  const recordsBefore = lastRecordsRequest.href;
  reportSortHeader(firstLabel).click();
  await flush(12);
  assert.equal(lastRecordsRequest.href, recordsBefore, "no list reload");
  assert.match($("report-status").textContent, /Save or discard/);
  const noFilterBtn = [...d.querySelectorAll(".summary-filter")].find(
    (b) => b.textContent === "No",
  );
  assert(noFilterBtn, "checkbox filter while draft open");
  noFilterBtn.click();
  await flush(12);
  assert.equal(lastRecordsRequest.href, recordsBefore, "no list reload for filter");
  assert.match($("report-status").textContent, /Save or discard/);
  assert.equal(
    reportSortHeader(firstLabel).closest("th").getAttribute("aria-sort"),
    "ascending",
  );
  $("btn-report-close").click();
  await flush();
  assert(draftInput.isConnected, "draft editor still open");
  assert.equal(draftInput.value, draftValue);
  await dataButton("Cancel");
  if (!$("confirm-bar").hidden) await click("btn-confirm-yes");
  await flush();
  await click("btn-logout");
  form.user = "alice";
  await login();
  await click("tab-records");
  if (!$("confirm-bar").hidden) await click("btn-confirm-yes");
  await flush(12);
  assert.equal(
    sortHeader("ID").closest("th").getAttribute("aria-sort"),
    "descending",
    "sort resets to default after sign-out",
  );
  reportButton().click();
  await flush(8);
  assert.equal(reportMetaValue("Sort").textContent, "Newest first");
  assert.equal(reportMetaValue("Field filter").textContent, "None");
  assert.equal(lastRecordsRequest.searchParams.get("field"), null);
  $("btn-report-close").click();
  await flush();
  reportDelay = () => new Promise((r) => setTimeout(r, 80));
  const hitsBeforeStale = reportHits;
  reportButton().click();
  await flush(2);
  await click("btn-logout");
  form.user = "other";
  await login();
  await new Promise((r) => setTimeout(r, 120));
  assert($("record-report").hidden, "stale report must not open after account change");
  reportDelay = null;
  assert.equal(reportHits, hitsBeforeStale + 1);
  await click("tab-records");
  await flush(8);
  reportLimit = 2;
  reportButton().click();
  await flush(8);
  assert(!$("record-report").hidden);
  assert($("btn-report-print").disabled);
  assert($("btn-report-csv").disabled);
  const limitMsg = d.querySelector("#record-report .report-empty");
  assert(limitMsg, "expected 413 limit message in report");
  assert(limitMsg.textContent.includes("Too many"));
  const summaryOn413 = d.querySelector(".report-summary");
  assert(summaryOn413, "summary visible when report is 413");
  assert.equal(
    summaryOn413.querySelector(".summary-total").textContent,
    matchingReportRows("").length + " matching records",
    "summary total not capped at report limit",
  );
  reportLimit = 250;
  $("btn-report-close").click();
  await flush();
  form.user = "alice";
  await click("btn-logout");
  await login();
  await click("tab-records");
  await flush(8);
  const searchBox = d.querySelector('#data-pane input[type="search"]');
  fill(searchBox, "nomatch-filter-xyz");
  searchBox.form.requestSubmit();
  await flush(16);
  const csvRevokeBefore = revokeCalls;
  reportDelay = () => new Promise((r) => setTimeout(r, 50));
  reportButton().click();
  await flush(2);
  assert($("btn-report-csv").disabled, "CSV disabled until report ready");
  await new Promise((r) => setTimeout(r, 70));
  reportDelay = null;
  assert(!$("btn-report-csv").disabled);
  const csvHitsBefore = reportCsvHits;
  $("btn-report-csv").click();
  await flush(8);
  assert.equal(reportCsvHits, csvHitsBefore + 1);
  assert.equal(lastReportRequestQ, "nomatch-filter-xyz");
  assert.equal(lastReportCsvQ, "nomatch-filter-xyz");
  assert.equal(lastReportRequestSort.dir, "desc");
  assert.equal(lastReportRequestSort.by, "id");
  assert.equal(
    lastCsvDownload.download,
    `${form.app}-records-r${form.revision}.csv`,
  );
  assert.equal(revokeCalls, csvRevokeBefore + 1);
  assert.equal(w.openCalls, 0);
  reportCsvDisposition = 'attachment; filename="BAD NAME.csv"';
  $("btn-report-csv").click();
  await flush(8);
  assert.equal(lastCsvDownload.download, "records.csv");
  reportCsvDisposition = null;
  assert(d.querySelector(".report-empty"));
  assert(!$("btn-report-csv").disabled);
  reportCsvForceError = {
    status: 413,
    body: {
      error:
        "Too many matching records for one report. Narrow your search and try again.",
    },
  };
  $("btn-report-csv").click();
  await flush(8);
  assert(d.querySelector(".report-empty"), "JSON report kept on CSV 413");
  assert($("report-status").textContent.includes("Too many"));
  assert(!$("btn-report-csv").disabled);
  reportCsvForceError = null;
  reportCsvDelay = () => new Promise((r) => setTimeout(r, 80));
  const staleDlBefore = csvDownloadCount;
  const staleRevokeBefore = revokeCalls;
  $("btn-report-csv").click();
  await flush(2);
  $("btn-report-close").click();
  await flush();
  assert($("btn-report-csv").disabled);
  await new Promise((r) => setTimeout(r, 120));
  assert.equal(csvDownloadCount, staleDlBefore, "stale CSV after close");
  assert.equal(revokeCalls, staleRevokeBefore, "no revoke for stale CSV");
  reportCsvDelay = null;
  const searchAgain = d.querySelector('#data-pane input[type="search"]');
  fill(searchAgain, "");
  searchAgain.form.requestSubmit();
  await flush(16);
  reportButton().click();
  await flush(8);
  reportCsvDelay = () => new Promise((r) => setTimeout(r, 80));
  const staleSessionDl = csvDownloadCount;
  $("btn-report-csv").click();
  await flush(2);
  await click("btn-logout");
  form.user = "other";
  await login();
  await new Promise((r) => setTimeout(r, 120));
  assert.equal(
    csvDownloadCount,
    staleSessionDl,
    "stale CSV after session change",
  );
  reportCsvDelay = null;
  form.user = "alice";
  await click("tab-records");
  await flush(8);
  $("btn-report-close").click();
  await flush();
  form.fields[0].label = "<img onerror=x>";
  rows[0].values[0] = null;
  rows[1].values[0] = "Green";
  const expectedSummary = summaryPayload("").body;
  summaryHits = 0;
  reportButton().click();
  await flush(8);
  assert.equal(summaryHits, 1);
  assert.equal(lastSummaryRequestQ, "");
  const summaryBlock = d.querySelector(".report-summary");
  assert(summaryBlock);
  assert.equal(
    summaryBlock.querySelector(".summary-label").textContent,
    "<img onerror=x>",
  );
  assert(!summaryBlock.querySelector("img"));
  assert.equal(summaryBlock.querySelectorAll("[style]").length, 0);
  const choiceField = expectedSummary.fields.find((f) => f.kind === "choice");
  for (const entry of choiceField.counts) {
    const label =
      entry.value === null
        ? "Blank"
        : entry.value === "(other)"
          ? "Other"
          : String(entry.value);
    const pct =
      expectedSummary.total === 0
        ? 0
        : Math.round((entry.count * 100) / expectedSummary.total);
    const item = [...summaryBlock.querySelectorAll(".summary-item")].find(
      (li) => {
        const valueNode = li.querySelector(".summary-value, .summary-filter");
        return valueNode && valueNode.textContent === label;
      },
    );
    assert(item, "summary row for " + label);
    assert.equal(
      item.querySelector(".summary-count").textContent,
      entry.count + " · " + pct + "%",
    );
    if (entry.value === null || entry.value === "(other)")
      assert(item.classList.contains("summary-item--muted"));
  }
  assert(summaryBlock.querySelector(".summary-fill--muted"));
  $("btn-report-close").click();
  await flush();
  const textOnlyFields = form.fields.filter((f) => f.kind === "text");
  form.fields = structuredClone(textOnlyFields);
  rows = [{ id: 1, version: 1, values: ["only text"] }];
  summaryHits = 0;
  reportButton().click();
  await flush(8);
  assert(!d.querySelector(".report-summary"), "no summary without choice/checkbox");
  $("btn-report-close").click();
  await flush();
  form.fields = [
    {
      label: "choice",
      kind: "choice",
      options: ["Red", "Blue", "<script>x</script>"],
      required: true,
    },
    ...textOnlyFields.slice(1),
  ];
  rows = Array.from({ length: 3 }, (_, i) => ({
    id: i + 1,
    version: 1,
    values: ["Red", 1, "2020-01-01", true, null],
  }));
  summaryForceError = {
    status: 500,
    body: { error: "Summary unavailable." },
  };
  reportButton().click();
  await flush(8);
  assert(d.querySelector(".report-table"), "report kept on summary error");
  assert.equal(
    d.querySelector(".summary-error").textContent,
    "Summary unavailable.",
  );
  summaryForceError = null;
  $("btn-report-close").click();
  await flush();
  reportButton().click();
  await flush(8);
  const xssOptionBtn = [...d.querySelectorAll(".summary-filter")].find(
    (b) => b.textContent === "<script>x</script>",
  );
  assert(xssOptionBtn, "option label rendered as text in filter control");
  assert(!d.querySelector(".report-summary script"));
  $("btn-report-close").click();
  await flush();
  summaryDelay = () => new Promise((r) => setTimeout(r, 80));
  const summaryHitsBeforeStale = summaryHits;
  reportButton().click();
  await flush(2);
  $("btn-report-close").click();
  await flush();
  await new Promise((r) => setTimeout(r, 120));
  assert(!d.querySelector(".report-summary"), "stale summary discarded after close");
  assert.equal(summaryHits, summaryHitsBeforeStale + 1);
  summaryDelay = null;
  await click("tab-records");
  await flush(8);
  savedViews = [
    {
      id: 1,
      name: "Find Red",
      q: "Red",
      sort: { by: "id", dir: "asc" },
      filter: null,
      revision: form.revision,
      valid: true,
    },
    {
      id: 2,
      name: "Broken",
      q: "",
      sort: { by: "id", dir: "desc" },
      filter: null,
      revision: form.revision,
      valid: false,
    },
    {
      id: 3,
      name: "<script>x</script>",
      q: "",
      sort: { by: 0, dir: "asc" },
      filter: { field: 0, value: "Red" },
      revision: form.revision,
      valid: true,
    },
  ];
  savedViewsNextId = 4;
  viewsListHits = 0;
  await click("tab-designer");
  await click("tab-records");
  if (!$("confirm-bar").hidden) await click("btn-confirm-yes");
  await flush(8);
  const viewSelect = $("records-view");
  assert(viewSelect, "records view select");
  assert(d.querySelector(".records-views"));
  const staleOpt = [...viewSelect.options].find((o) =>
    o.textContent.endsWith("(needs update)"),
  );
  assert(staleOpt, "needs-update option");
  assert(staleOpt.disabled);
  $("records-view").value = "1";
  $("records-view").dispatchEvent(new w.Event("change", { bubbles: true }));
  await flush(16);
  assert.equal(lastRecordsRequest.searchParams.get("page"), "1");
  assert.equal(lastRecordsRequest.searchParams.get("q"), "Red");
  assert.equal(lastRecordsRequest.searchParams.get("sort"), "id");
  assert.equal(lastRecordsRequest.searchParams.get("dir"), "asc");
  const recordsSearchForView = d.querySelector('#data-pane input[type="search"]');
  assert.equal(recordsSearchForView.value, "Red");
  assert.equal($("records-view").value, "1");
  await dataButton("New record");
  const draftControl = d.querySelector(".data-form .select-input");
  assert(draftControl, "new record form control");
  draftControl.value = "Blue";
  draftControl.dispatchEvent(new w.Event("input", { bubbles: true }));
  $("records-view").value = "3";
  $("records-view").dispatchEvent(new w.Event("change", { bubbles: true }));
  await flush();
  assert(!$("confirm-bar").hidden);
  await click("btn-confirm-no");
  await flush();
  assert(d.querySelector(".data-form"));
  await click("btn-confirm-yes");
  await flush(16);
  assert(!d.querySelector(".data-form"));
  assert.equal($("records-view").value, "3");
  assert.equal(lastRecordsRequest.searchParams.get("field"), "0");
  $("records-view").value = "";
  $("records-view").dispatchEvent(new w.Event("change", { bubbles: true }));
  await flush(16);
  assert.equal($("records-view").value, "", "All records selected");
  assert.equal(lastRecordsRequest.searchParams.get("page"), "1");
  assert.equal(lastRecordsRequest.searchParams.get("q") ?? "", "");
  assert.equal(lastRecordsRequest.searchParams.get("sort"), null);
  assert.equal(lastRecordsRequest.searchParams.get("field"), null);
  assert(!d.querySelector(".records-filter"), "All records clears the filter chip");
  $("records-view").value = "3";
  $("records-view").dispatchEvent(new w.Event("change", { bubbles: true }));
  await flush(16);
  assert.equal($("records-view").value, "3");
  $("records-view").value = "1";
  $("records-view").dispatchEvent(new w.Event("change", { bubbles: true }));
  await flush(16);
  assert.equal($("records-view").value, "1");
  sortHeader("ID").click();
  await flush(8);
  assert.equal($("records-view").value, "");
  await dataButton("New record");
  await flush(8);
  const holdDraft = d.querySelector(".data-form .select-input");
  assert(holdDraft, "record edit for view UI");
  holdDraft.value = "Hold";
  holdDraft.dispatchEvent(new w.Event("input", { bubbles: true }));
  const findSaveViewBtn = () =>
    [...d.querySelectorAll(".records-views .btn")].find(
      (b) => b.textContent === "Save view",
    );
  const saveViewBtn = findSaveViewBtn();
  assert(saveViewBtn, "save view for DEV designer");
  const recordsGetsWithEdit = recordsGetHits;
  saveViewBtn.click();
  assert.equal(d.activeElement, $("view-name"), "view-name receives focus");
  await flush(8);
  assert.equal(
    recordsGetHits,
    recordsGetsWithEdit,
    "Save view open does not reload records",
  );
  assert(d.querySelector(".data-form"), "record edit kept on Save view");
  let saveForm = d.querySelector(".view-save-form");
  assert(saveForm);
  assert.equal(saveForm.closest("form"), saveForm, "view-save-form not nested");
  assert.equal($("view-name").autocomplete, "off");
  d.querySelector(".view-save-form button.btn-secondary").click();
  await flush(8);
  assert.equal(
    recordsGetHits,
    recordsGetsWithEdit,
    "Cancel view save does not reload records",
  );
  assert(d.querySelector(".data-form"), "record edit kept after Cancel");
  findSaveViewBtn().click();
  await flush(8);
  assert.equal(d.activeElement, $("view-name"), "view-name receives focus on reopen");
  fill($("view-name"), "Hold draft view");
  const viewsPostBeforeDraft = viewsPostHits;
  d.querySelector(".view-save-form").requestSubmit();
  await flush(8);
  assert.equal(viewsPostHits, viewsPostBeforeDraft + 1);
  assert.equal(
    recordsGetHits,
    recordsGetsWithEdit,
    "view create does not reload records",
  );
  assert(d.querySelector(".data-form"), "record edit kept after view create");
  const holdViewId = String(savedViewsNextId - 1);
  assert.equal($("records-view").value, holdViewId);
  const delHoldBtn = [...d.querySelectorAll(".records-views .btn")].find(
    (b) => b.textContent === "Delete view",
  );
  delHoldBtn.click();
  await flush();
  await click("btn-confirm-yes");
  await flush(8);
  assert.equal(
    recordsGetHits,
    recordsGetsWithEdit,
    "view delete does not reload records",
  );
  assert(d.querySelector(".data-form"), "record edit kept after view delete");
  d.querySelector(".data-form .data-actions button.btn-secondary").click();
  await flush(8);
  if (!$("confirm-bar").hidden) await click("btn-confirm-yes");
  await flush(8);
  const importPkgPreview = {
    format: "formalys.records.v1",
    app: form.app,
    fields: form.fields,
    rows: [{ id: 99, values: ["preview-only", null, null, null, null] }],
  };
  $("records-view").value = "1";
  $("records-view").dispatchEvent(new w.Event("change", { bubbles: true }));
  await flush(16);
  assert.equal($("records-view").value, "1");
  const previewFileInput = d.querySelector('.transfer-panel input[type="file"]');
  const previewPick = new w.File(
    [JSON.stringify(importPkgPreview)],
    "pkg-preview.json",
    { type: "application/json" },
  );
  setInputFiles(previewFileInput, [previewPick]);
  await dataButton("New record");
  await flush(8);
  assert(d.querySelector(".data-form"), "unmodified record form opens");
  await dataButton("Preview import");
  assert(d.querySelector(".transfer-import-preview").textContent.includes("1"));
  d.querySelector(".data-form .data-actions button.btn-secondary").click();
  await flush();
  assert(
    $("confirm-bar").hidden,
    "Cancel on unmodified record form does not prompt for import preview",
  );
  assert(!d.querySelector(".data-form"), "unmodified record form closed");
  assert(
    d.querySelector(".transfer-import-preview").textContent.includes("1"),
    "import preview still open after unmodified record form Cancel",
  );
  $("records-view").value = "";
  $("records-view").dispatchEvent(new w.Event("change", { bubbles: true }));
  await flush();
  assert(!$("confirm-bar").hidden, "import preview guarded on All records");
  await click("btn-confirm-no");
  await flush();
  assert(
    d.querySelector(".transfer-import-preview").textContent.includes("1"),
    "import preview kept after All records cancel",
  );
  $("records-view").value = "3";
  $("records-view").dispatchEvent(new w.Event("change", { bubbles: true }));
  await flush();
  assert(!$("confirm-bar").hidden, "import preview guarded on view change");
  await click("btn-confirm-no");
  await flush();
  assert(
    d.querySelector(".transfer-import-preview").textContent.includes("1"),
    "import preview kept on cancel",
  );
  [...d.querySelectorAll(".transfer-import-preview button")]
    .find((b) => b.textContent === "Cancel import")
    .click();
  await flush();
  $("records-view").value = "3";
  $("records-view").dispatchEvent(new w.Event("change", { bubbles: true }));
  await flush(16);
  assert.equal($("records-view").value, "3");
  assert(d.querySelector(".records-filter"), "filter chip active from view 3");
  findSaveViewBtn().click();
  await flush(8);
  const toolbarKids = [...d.querySelector(".data-toolbar").children];
  assert(
    toolbarKids.indexOf(d.querySelector(".records-views")) <
      toolbarKids.indexOf(d.querySelector(".records-filter")),
    "records-views stays before records-filter after Save view",
  );
  d.querySelector(".view-save-form button.btn-secondary").click();
  await flush(8);
  const searchInputFiltered = d.querySelector('#data-pane input[type="search"]');
  fill(searchInputFiltered, "Red");
  searchInputFiltered.closest("form").requestSubmit();
  await flush(16);
  assert.equal(
    lastRecordsRequest.searchParams.get("field"),
    "0",
    "search preserves active field filter",
  );
  assert.equal(
    lastRecordsRequest.searchParams.get("value"),
    "Red",
    "search preserves active filter value",
  );
  assert(
    d.querySelector(".records-filter"),
    "filter chip stays visible after search",
  );
  assert.equal(
    $("records-view").value,
    "",
    "search resets applied view select to All records",
  );
  findSaveViewBtn().click();
  await flush(8);
  const viewNameInput = $("view-name");
  assert(viewNameInput);
  fill(viewNameInput, "Chip filter");
  const viewsPostBefore = viewsPostHits;
  d.querySelector(".view-save-form").requestSubmit();
  await flush(8);
  assert.equal(viewsPostHits, viewsPostBefore + 1);
  assert.equal(lastViewsPost.name, "Chip filter");
  assert.equal($("records-view").value, String(savedViewsNextId - 1));
  viewsPostError = {
    status: 409,
    body: { error: "view name already exists" },
  };
  findSaveViewBtn().click();
  await flush(8);
  fill($("view-name"), "Chip filter");
  d.querySelector(".view-save-form").requestSubmit();
  await flush(8);
  const saveErr = d.querySelector(".view-save-form .view-error");
  assert(saveErr);
  assert.equal(saveErr.textContent, "view name already exists");
  assert(!saveErr.hidden);
  viewsPostError = {
    status: 422,
    body: { error: "invalid filter" },
  };
  fill($("view-name"), "Other name");
  d.querySelector(".view-save-form").requestSubmit();
  await flush(8);
  assert.equal(saveErr.textContent, "invalid filter");
  viewsPostError = null;
  d.querySelector(".view-save-form button.btn-secondary").click();
  await flush(8);
  assert(!d.querySelector(".view-save-form"));
  $("records-view").value = "3";
  $("records-view").dispatchEvent(new w.Event("change", { bubbles: true }));
  await flush(16);
  assert.equal($("records-view").value, "3");
  const xssOpt = [...$("records-view").options].find(
    (o) => o.textContent === "<script>x</script>",
  );
  assert(xssOpt, "xss view name as text in option");
  assert(!d.querySelector(".records-views script"));
  const delViewBtn = [...d.querySelectorAll(".records-views .btn")].find(
    (b) => b.textContent === "Delete view",
  );
  assert(!delViewBtn.disabled);
  delViewBtn.click();
  await flush();
  assert(!$("confirm-bar").hidden);
  await click("btn-confirm-yes");
  await flush(8);
  assert(!savedViews.some((v) => v.id === 3));
  assert.equal($("records-view").value, "");
  reportButton().click();
  await flush(8);
  assert.equal(reportMetaValue("View").textContent, "None");
  $("records-view").value = "1";
  $("records-view").dispatchEvent(new w.Event("change", { bubbles: true }));
  await flush(16);
  reportButton().click();
  await flush(8);
  assert.equal(reportMetaValue("View").textContent, "Find Red");
  $("btn-report-close").click();
  await flush();
  await click("btn-logout");
  await flush();
  assert(!d.querySelector("#records-view"));
  savedViews = [{ id: 9, name: "Carry", q: "", sort: { by: "id", dir: "desc" }, filter: null, revision: form.revision, valid: true }];
  savedViewsNextId = 10;
  await login();
  await click("tab-records");
  await flush(8);
  const viewSelectAfterLogin = $("records-view");
  assert(
    [...viewSelectAfterLogin.options].some((o) => o.textContent === "Carry"),
    "views reloaded after sign-in",
  );
  const viewsBeforeApp = viewsListHits;
  await click("btn-logout");
  form.user = "other";
  form.app = "other-app";
  await login();
  await click("tab-records");
  await flush(8);
  assert.equal(viewsListHits, viewsBeforeApp + 1, "views reload on app change");
  form.user = "alice";
  form.app = "inventory";
  await click("btn-logout");
  contextEnv = "PROD";
  editable = true;
  await login();
  await click("tab-records");
  await flush(8);
  assert(
    ![...d.querySelectorAll(".records-views .btn")].some(
      (b) => b.textContent === "Save view" || b.textContent === "Delete view",
    ),
    "designer in PROD has no save/delete view",
  );
  await click("btn-logout");
  contextEnv = "DEV";
  editable = false;
  recordsCanWrite = true;
  await login();
  await click("tab-records");
  await flush(8);
  assert($("records-view"));
  assert(
    [...d.querySelectorAll("#data-pane .btn")].some(
      (b) => b.textContent === "New record",
    ),
    "DEV editor viewer sees New record",
  );
  assert(
    ![...d.querySelectorAll(".records-views .btn")].some(
      (b) => b.textContent === "Save view" || b.textContent === "Delete view",
    ),
    "DEV editor viewer (can_write=true, editable=false) has no save/delete view",
  );
  recordsCanWrite = null;
  await click("btn-logout");
  contextEnv = "DEV";
  editable = false;
  await login();
  await click("tab-records");
  await flush(8);
  assert($("records-view"));
  assert(
    ![...d.querySelectorAll(".records-views .btn")].some(
      (b) => b.textContent === "Save view" || b.textContent === "Delete view",
    ),
    "viewer has no save/delete view",
  );
  assert(
    !d.querySelector(".csv-import-controls"),
    "read-only user has no CSV import controls",
  );
  await click("btn-logout");
  editable = true;
  form.user = "alice";
  await login();
  await click("tab-records");
  await flush(8);
  w.printCalls = 0;
  w.print = () => {
    w.printCalls++;
  };
  reportButton().click();
  await flush(8);
  $("btn-report-print").click();
  assert.equal(w.printCalls, 1);
  assert.equal(w.openCalls, 0);
  $("btn-report-close").click();
  await flush();
  assert($("btn-report-csv").disabled);
  form.revision = 1;
  form.title = "Inventory";
  form.fields = [
    { label: "Item", kind: "text", required: true },
    {
      label: "Color",
      kind: "choice",
      required: false,
      options: ["Red", "Blue"],
    },
  ];
  rows = [];
  await click("btn-reload");
  await click("btn-confirm-yes");
  await flush(12);
  await click("tab-designer");
  assert(
    d.querySelector(".designer-lock-note")?.hidden !== false,
    "no lock note without records",
  );
  const firstCardTools = (card) =>
  card.querySelectorAll(".field-row-actions button");
  const firstCard = () => $("field-list").firstElementChild;
  assert(
    !firstCard().querySelector("select.select-input").disabled,
    "kind enabled without records",
  );
  rows.push({ id: 1, version: 1, values: ["Widget", "Red"] });
  await click("tab-records");
  await flush(12);
  await click("tab-designer");
  await flush(12);
  const lockNote = d.querySelector(".designer-lock-note");
  assert(lockNote && !lockNote.hidden);
  assert(
    lockNote.textContent.includes("This app has records"),
    "designer lock note",
  );
  assert(firstCard().querySelector("select.select-input").disabled);
  for (const btn of firstCardTools(firstCard()))
    assert(btn.disabled, "move/remove disabled for saved field");
  const colorRequired = $("field-list").children[1].querySelector('input[type="checkbox"]');
  assert(colorRequired.disabled, "saved optional field cannot become required");
  {
    const lockedChoices = $("field-list").children[1].querySelector(".choice-options");
    fill(lockedChoices, "Blue\nRed");
    assert.equal(lockedChoices.value, "Red\nBlue", "saved options cannot be reordered");
    fill(lockedChoices, "Red\nBlue");
  }
  assert.equal(form.fields.length, 2);
  fill(firstCard().querySelector("input.text-input"), "Product");
  await click("btn-add-field-bottom");
  const newCard = $("field-list").lastElementChild;
  assert(!newCard.querySelector("select.select-input").disabled);
  const newMoveUp = [...newCard.querySelectorAll(".field-row-actions button")].find((b) =>
    b.textContent === "Move up",
  );
  assert(newMoveUp.disabled, "first new field cannot move above saved fields");
  const newRequired = newCard.querySelector('input[type="checkbox"]');
  assert(newRequired.disabled);
  assert(!newRequired.checked);
  fill(newCard.querySelector("input.text-input"), "Notes");
  const choiceCard = $("field-list").children[1];
  fill(choiceCard.querySelector(".choice-options"), "Red\nBlue\nGreen");
  await click("btn-save");
  assert.equal(form.revision, 2);
  assert.equal(form.fields[0].label, "Product");
  assert.equal(form.fields[2].label, "Notes");
  assert.deepEqual(form.fields[1].options, ["Red", "Blue", "Green"]);
  fill(firstCard().querySelector("input.text-input"), "Product v2");
  formSaveForceLocked = true;
  await click("btn-save");
  formSaveForceLocked = false;
  assert(!$("workspace-error").hidden);
  assert.equal(
    $("workspace-error-text").textContent,
    "fields locked while records exist",
  );
  assert.equal(form.revision, 2);
  assert.equal(firstCard().querySelector("input.text-input").value, "Product v2");
  await click("btn-dismiss-error");
  fill(firstCard().querySelector("input.text-input"), "Product");
  await click("btn-save");
  await click("tab-records");
  await flush(12);
  {
    const search = d.querySelector('#data-pane input[type="search"]');
    fill(search, "zz-no-match");
    search.form.requestSubmit();
    await flush(12);
    assert.equal(lastRecordsRequest.searchParams.get("q"), "zz-no-match");
    // Hold the Designer's own count refresh so the render uses the known count.
    let releaseCount;
    recordsDelay = () => new Promise((r) => (releaseCount = r));
    await click("tab-designer");
    await flush(12);
    assert(!d.querySelector(".designer-lock-note").hidden, "an empty filtered list keeps the lock");
    assert(firstCard().querySelector("select.select-input").disabled);
    recordsDelay = null;
    releaseCount();
    await flush(12);
    assert(firstCard().querySelector("select.select-input").disabled);
    await click("tab-records");
    await flush(12);
    const again = d.querySelector('#data-pane input[type="search"]');
    fill(again, "");
    again.form.requestSubmit();
    await flush(12);
    await click("tab-designer");
    await flush(12);
  }
  rows = [];
  await click("btn-reload");
  await click("btn-confirm-yes");
  await flush(12);
  await click("tab-designer");
  await flush(12);
  assert(d.querySelector(".designer-lock-note")?.hidden !== false);
  form.revision = 5;
  form.fields = [
    {
      id: "isv.sku",
      label: "SKU",
      kind: "text",
      required: true,
    },
    {
      id: "isv.color",
      label: "Color",
      kind: "choice",
      required: false,
      options: ["Red", "Blue"],
    },
  ];
  rows = [{ id: 1, version: 1, values: ["W-1", "Red"] }];
  await click("btn-reload");
  await click("btn-confirm-yes");
  await flush(12);
  await click("tab-designer");
  await flush(12);
  const idLockNote = d.querySelector(".designer-lock-note");
  assert(idLockNote && !idLockNote.hidden);
  assert(
    idLockNote.textContent.includes("reorder"),
    "id-aware lock note",
  );
  const skuCard = firstCard();
  const reorderDown = [...firstCardTools(skuCard)].find(
    (b) => b.textContent === "Move down",
  );
  assert(!reorderDown.disabled, "saved fields can reorder when ids are present");
  reorderDown.click();
  await flush();
  await click("btn-save");
  assert.equal(form.fields[0].label, "Color");
  assert.equal(form.fields[1].label, "SKU");
  assert.deepEqual(rows[0].values, ["Red", "W-1"]);
  await click("btn-add-field-bottom");
  const insertCard = $("field-list").lastElementChild;
  fill(insertCard.querySelector("input.text-input"), "Notes");
  const insertUp = [...insertCard.querySelectorAll(".field-row-actions button")].find(
    (b) => b.textContent === "Move up",
  );
  assert(!insertUp.disabled, "new fields can move among saved fields with ids");
  insertUp.click();
  await flush();
  await click("btn-save");
  assert.equal(form.fields[1].label, "Notes");
  assert.equal(form.fields[0].label, "Color");
  assert.ok(form.fields[2].id?.startsWith("isv."));
  assert.deepEqual(rows[0].values, ["Red", null, "W-1"]);
  await click("tab-records");
  await flush(12);
  const bodyRow = d.querySelector(".data-table tbody tr");
  assert(bodyRow, "records row after reorder");
  assert.equal(bodyRow.cells[1].textContent, "Red");
  assert.equal(bodyRow.cells[2].textContent, "—");
  assert.equal(bodyRow.cells[3].textContent, "W-1");
  const report = [...$("data-pane").querySelectorAll("button")].find(
    (button) => button.textContent === "Report",
  );
  form.revision++;
  report.click();
  await flush(12);
  assert($("record-report").textContent.includes("form changed"));
  assert($("btn-report-csv").disabled);
  await click("btn-report-close");
  await click("btn-reload");
  await click("btn-confirm-yes");
  await flush(12);
  await click("tab-records");
  await flush(12);
  const afterReload = d.querySelector(".data-table tbody tr");
  assert.equal(afterReload.cells[1].textContent, "Red");
  assert.equal(afterReload.cells[3].textContent, "W-1");
  assert.equal(
    d.querySelectorAll(".field-provenance-btn").length,
    0,
    "unbound apps omit layer history",
  );
  assert(
    $("layer-label-overrides-panel").hidden,
    "unbound apps hide label overrides panel",
  );
  assert.equal(
    layerLabelOverridesRequests.length,
    0,
    "unbound apps make zero label override requests",
  );
  formBoundLayers = {
    core: "inventory",
    version: 2,
    owners: {
      "isv.item": "ISV",
      "isv.color": "ISV",
      "dev.notes": "DEV",
      "cus.tag": "CUS",
    },
    editable: ["DEV", "CUS"],
  };
  formLayerTitles = {
    ISV: "Inventory",
    LOC: null,
    DEV: null,
    CUS: "Catalog",
  };
  form.revision = 7;
  form.title = "Catalog";
  form.fields = [
    {
      id: "isv.item",
      label: "Product",
      kind: "text",
      required: true,
    },
    {
      id: "isv.color",
      label: "Color",
      kind: "choice",
      required: false,
      options: ["Red", "Blue"],
    },
    {
      id: "dev.notes",
      label: "Notes",
      kind: "text",
      required: false,
    },
    {
      id: "cus.tag",
      label: "Tag",
      kind: "text",
      required: false,
    },
  ];
  rows = [{ id: 1, version: 1, values: ["W-1", "Red", "ok", "sale"] }];
  lastFormGetLayer = null;
  lastFormPostLayer = null;
  formLayerGetLog = [];
  layerLabelOverridesRequests = [];
  locLabelOverrides = {};
  cusLabelOverrides = {};
  devLabelOverrides = {};
  await click("btn-reload");
  await click("btn-confirm-yes");
  await flush(16);
  assert(!$("layer-selector").hidden, "bound form shows layer selector");
  assert($("layer-cus").checked, "defaults to highest editable layer");
  assert($("core-review-panel").hidden, "core review only on DEV layer");
  assert(
    !$("layer-label-overrides-panel").hidden,
    "bound form shows label overrides panel",
  );
  const overridesForLayer = (layer) =>
    layerLabelOverridesRequests.filter((r) => r.layer === layer);
  assert.equal(
    overridesForLayer("CUS").length,
    1,
    "one scoped label overrides read on layer load",
  );
  assert.equal(
    fieldProvenanceRequests.length,
    0,
    "label overrides inventory does not N+1 field-provenance",
  );
  assert(
    $("layer-overrides-empty").textContent.includes("CUS"),
    "empty overrides on CUS until fixtures set",
  );
  const badges = [...d.querySelectorAll(".field-owner-badge")].map(
    (n) => n.textContent,
  );
  assert.deepEqual(badges, ["ISV", "ISV", "DEV", "CUS"], "ownership badges");
  const switchLayer = async (layer) => {
    const input = $("layer-" + layer.toLowerCase());
    input.checked = true;
    input.dispatchEvent(new w.Event("change", { bubbles: true }));
    if (!$("confirm-bar").hidden) await click("btn-confirm-yes");
    await flush(20);
  };
  const provenanceButtons = () => [...d.querySelectorAll(".field-provenance-btn")];
  assert.equal(provenanceButtons().length, 4, "layer history on saved bound fields");
  assert(
    provenanceButtons().every((b) => !b.disabled),
    "saved fields enable layer history",
  );
  await click("btn-add-field-bottom");
  const unsavedCard = $("field-list").lastElementChild;
  const unsavedHistory = unsavedCard.querySelector(".field-provenance-btn");
  assert(unsavedHistory, "unsaved row still shows control slot");
  assert(unsavedHistory.disabled, "unsaved field disables layer history");
  assert.equal(
    unsavedHistory.title,
    "Save first to see layer history",
  );
  const removeUnsaved = [...unsavedCard.querySelectorAll(".field-row-actions button")].find(
    (b) => b.textContent === "Remove",
  );
  removeUnsaved.click();
  await flush(8);
  const fieldProvenanceMock = {
    ok: true,
    app: form.app,
    revision: form.revision,
    core: formBoundLayers.core,
    version: formBoundLayers.version,
    through: "CUS",
    field: {
      id: "isv.color",
      owner: "ISV",
      kind: "choice",
      required: false,
    },
    steps: [
      {
        layer: "ISV",
        contribution: "defined",
        defined: {
          label: "Color",
          kind: "choice",
          required: false,
          options: ["Red", "Blue"],
        },
        label_override: null,
        options_appended: [],
        options_already_present: [],
        result: { label: "Color", options: ["Red", "Blue"] },
      },
      {
        layer: "CUS",
        contribution: "none",
        label_override: null,
        options_appended: [],
        options_already_present: [],
        result: { label: "Color", options: ["Red", "Blue"] },
      },
    ],
    effective: {
      label: "Color",
      label_layer: "ISV",
      kind: "choice",
      required: false,
      options: [
        { value: "Red", layer: "ISV" },
        { value: "Blue", layer: "ISV" },
      ],
    },
    saved_state: true,
  };
  fieldProvenanceFixture = fieldProvenanceMock;
  fieldProvenanceRequests = [];
  const colorHistoryBtn = provenanceButtons().find(
    (b) => b.getAttribute("aria-label") === "Layer history for Color",
  );
  assert(colorHistoryBtn, "color field layer history button");
  const draftTitle = "Catalog (layer history draft)";
  fill($("form-title-input"), draftTitle);
  colorHistoryBtn.focus();
  colorHistoryBtn.click();
  await flush(16);
  assert(!$("field-provenance-panel").hidden, "panel opens");
  assert.equal(
    fieldProvenanceRequests.at(-1)?.revision,
    String(form.revision),
    "sends saved revision header",
  );
  assert.equal(
    fieldProvenanceRequests.at(-1)?.layer,
    "CUS",
    "requests through current designer layer",
  );
  assert(
    $("field-provenance-content").textContent.includes("isv.color"),
    "panel shows field id",
  );
  assert(
    $("field-provenance-content").textContent.includes("ISV · Defined"),
    "panel shows step contributions",
  );
  assert(
    $("field-provenance-content").textContent.includes("Red · ISV"),
    "panel shows option origin layers",
  );
  assert.equal($("form-title-input").value, draftTitle, "draft preserved");
  assert(
    !$("field-provenance-dirty-note").hidden,
    "dirty note when draft differs from saved view",
  );
  let releaseProvenance;
  fieldProvenanceDelay = () => new Promise((r) => (releaseProvenance = r));
  fieldProvenanceFixture = {
    ...fieldProvenanceMock,
    through: "STALE",
    field: { ...fieldProvenanceMock.field, id: "stale.should-not-show" },
  };
  $("btn-field-provenance-close").click();
  await flush(8);
  const productHistoryBtn = provenanceButtons().find(
    (b) => b.getAttribute("aria-label") === "Layer history for Product",
  );
  productHistoryBtn.click();
  await flush(4);
  assert($("field-provenance-status").textContent.includes("Loading"));
  await switchLayer("DEV");
  releaseProvenance();
  fieldProvenanceDelay = null;
  await flush(16);
  assert($("field-provenance-panel").hidden, "layer switch closes provenance");
  assert(
    !$("field-provenance-content").textContent.includes("stale.should-not-show"),
    "stale provenance response ignored",
  );
  await switchLayer("CUS");
  fieldProvenanceFixture = fieldProvenanceMock;
  fieldProvenanceNextError = {
    body: { error: "form changed, reload to see provenance" },
    status: 409,
  };
  colorHistoryBtn.click();
  await flush(16);
  assert(
    $("field-provenance-status").textContent.includes(
      "Reload the form to see current layer history",
    ),
    "409 provenance message",
  );
  fieldProvenanceNextError = null;
  fieldProvenanceFixture = fieldProvenanceMock;
  const colorBtnForFocus = provenanceButtons().find(
    (b) => b.getAttribute("aria-label") === "Layer history for Color",
  );
  colorBtnForFocus.focus();
  colorBtnForFocus.click();
  await flush(16);
  assert.equal(
    d.activeElement.id,
    "field-provenance-heading",
    "focus moves to panel heading",
  );
  w.document.dispatchEvent(
    new w.KeyboardEvent("keydown", { key: "Escape", bubbles: true }),
  );
  await flush(4);
  assert($("field-provenance-panel").hidden, "Escape closes panel");
  assert.equal(d.activeElement, colorBtnForFocus, "Escape returns focus");
  formDesigner = false;
  await click("btn-reload");
  if (!$("confirm-bar").hidden) await click("btn-confirm-yes");
  await flush(20);
  assert.equal(
    d.querySelectorAll(".field-provenance-btn").length,
    0,
    "non-designer sessions get no layer history button",
  );
  assert.equal(
    d.querySelectorAll(".field-owner-badge").length,
    4,
    "owner badges stay for non-designers",
  );
  formDesigner = true;
  await click("btn-reload");
  if (!$("confirm-bar").hidden) await click("btn-confirm-yes");
  await flush(20);
  layerLabelOverridesRequests = [];
  await switchLayer("ISV");
  assert(formLayerGetLog.includes("ISV"), "ISV layer fetch");
  assert.equal(overridesForLayer("ISV").length, 1, "ISV layer triggers one overrides read");
  assert(
    $("layer-overrides-empty").textContent.includes("No saved local label overrides on ISV"),
    "ISV layer empty overrides inventory",
  );
  assert(!$("readonly-banner").hidden, "ISV layer is read-only");
  assert($("btn-save").hidden);
  assert.equal($("field-list").children.length, 2, "ISV view scopes fields");
  assert.equal($("form-title-input").value, "Inventory", "title follows the selected layer");
  const inheritedRequired = $("field-list").querySelector("input[type=checkbox]");
  assert(inheritedRequired.checked && inheritedRequired.disabled, "inherited required field remains required");
  const devOverrideReadsBefore = overridesForLayer("DEV").length;
  await switchLayer("DEV");
  assert(formLayerGetLog.includes("DEV"), "DEV layer fetch");
  assert.equal(
    overridesForLayer("DEV").length,
    devOverrideReadsBefore + 1,
    "DEV layer adds one overrides read",
  );
  assert($("readonly-banner").hidden);
  assert(!$("btn-save").hidden);
  assert.equal($("field-list").children.length, 3, "DEV view omits CUS-owned fields");
  await flush(16);
  const colorField = form.fields.find((f) => f.id === "isv.color");
  const provBeforeOverridesRefresh = fieldProvenanceRequests.length;
  devLabelOverrides = { "isv.color": "Shade" };
  colorField.label = "Shade";
  await click("btn-layer-overrides-refresh");
  await flush(16);
  assert.equal(
    fieldProvenanceRequests.length,
    provBeforeOverridesRefresh,
    "refresh inventory still avoids per-field provenance N+1",
  );
  assert.equal($("layer-overrides-count").textContent, "1");
  const overridesListText = $("layer-overrides-list").textContent;
  assert(
    overridesListText.includes("Shade") &&
      overridesListText.includes("Inherited: Color (from ISV)") &&
      overridesListText.includes("isv.color") &&
      overridesListText.includes("Owner: ISV"),
    "override row shows current, inherited, id, owner",
  );
  fill($("form-title-input"), "Catalog (dirty overrides note)");
  await flush(8);
  assert(
    !$("layer-overrides-dirty-note").hidden &&
      $("layer-overrides-dirty-note").textContent.includes(
        "Your unsaved changes are not included.",
      ),
    "dirty draft note on overrides panel",
  );
  const overrideHistoryBtn = d.querySelector(
    '.layer-override-history-btn[data-field-id="isv.color"]',
  );
  assert(overrideHistoryBtn, "override row exposes layer history");
  const draftTitleBeforeHistory = $("form-title-input").value;
  overrideHistoryBtn.click();
  await flush(16);
  assert(!$("field-provenance-panel").hidden, "override history opens provenance panel");
  assert.equal(
    $("form-title-input").value,
    draftTitleBeforeHistory,
    "opening history from inventory keeps draft title",
  );
  $("btn-field-provenance-close").click();
  await flush(4);
  assert.equal(
    d.activeElement,
    overrideHistoryBtn,
    "close returns focus to override history button",
  );
  layerLabelOverridesNextError = {
    body: { error: "temporary outage" },
    status: 503,
  };
  await click("btn-layer-overrides-refresh");
  await flush(12);
  assert(
    $("layer-overrides-status").textContent.includes("temporary outage"),
    "transient override load error",
  );
  assert.equal(
    $("form-title-input").value,
    draftTitleBeforeHistory,
    "refresh error keeps draft edits",
  );
  layerLabelOverridesNextError = null;
  await click("btn-layer-overrides-refresh");
  await flush(12);
  assert.equal($("layer-overrides-count").textContent, "1", "retry after transient error");
  const savedRev = form.revision;
  form.revision++;
  await click("btn-layer-overrides-refresh");
  await flush(12);
  assert(
    $("layer-overrides-status").textContent.includes(
      "Reload the form to see current label overrides",
    ),
    "409 stale revision on overrides inventory",
  );
  form.revision = savedRev;
  let releaseStaleOverrides;
  layerLabelOverridesDelay = () =>
    new Promise((resolve) => {
      releaseStaleOverrides = resolve;
    });
  $("btn-layer-overrides-refresh").click();
  await flush(4);
  $("layer-isv").checked = true;
  $("layer-isv").dispatchEvent(new w.Event("change", { bubbles: true }));
  if (!$("confirm-bar").hidden) await click("btn-confirm-yes");
  await flush(8);
  releaseStaleOverrides();
  layerLabelOverridesDelay = null;
  await flush(24);
  assert(
    $("layer-overrides-empty").textContent.includes("ISV"),
    "stale async overrides response ignored after layer switch",
  );
  await switchLayer("DEV");
  {
    const rowBtn = () =>
      d.querySelector('.layer-override-history-btn[data-field-id="isv.color"]');
    const esc = () =>
      w.document.dispatchEvent(
        new w.KeyboardEvent("keydown", { key: "Escape", bubbles: true }),
      );
    const holdNext = () => {
      const box = { release: null };
      layerLabelOverridesDelay = () => new Promise((r) => (box.release = r));
      return box;
    };
    const visibleFocusTarget = () => {
      const a = d.activeElement;
      if (!a || a === d.body || !a.isConnected || a.closest("[hidden]")) return null;
      const refresh = $("btn-layer-overrides-refresh");
      const row = rowBtn();
      return [row, refresh].includes(a) ? a : null;
    };

    await flush(8);
    devLabelOverrides = { "isv.color": "Shade" };
    await click("btn-layer-overrides-refresh");
    await flush(12);
    assert(rowBtn(), "override inventory row for focus regression");

    fieldProvenanceFixture = structuredClone(fieldProvenanceMock);
    rowBtn().click();
    await flush(16);
    $("btn-field-provenance-close").click();
    await flush(4);
    assert.equal(
      d.activeElement,
      rowBtn(),
      "close returns focus to inventory row when refresh idle",
    );

    rowBtn().click();
    await flush(16);
    const holdClose = holdNext();
    $("btn-layer-overrides-refresh").click();
    await flush(4);
    $("btn-field-provenance-close").click();
    await flush(4);
    assert.equal(
      d.activeElement,
      $("btn-layer-overrides-refresh"),
      "close during refresh focuses Refresh when inventory row is gone",
    );
    holdClose.release();
    layerLabelOverridesDelay = null;
    await flush(24);
    assert(
      visibleFocusTarget(),
      "close during refresh keeps focus on a visible control after load",
    );

    rowBtn().click();
    await flush(16);
    const holdEsc = holdNext();
    $("btn-layer-overrides-refresh").click();
    await flush(4);
    esc();
    await flush(4);
    assert.equal(
      d.activeElement,
      $("btn-layer-overrides-refresh"),
      "Escape during refresh focuses Refresh when inventory row is gone",
    );
    holdEsc.release();
    layerLabelOverridesDelay = null;
    await flush(24);
    assert(
      visibleFocusTarget(),
      "Escape during refresh keeps focus on a visible control after load",
    );
    fieldProvenanceFixture = fieldProvenanceMock;
  }
  const colorCard = () =>
    [...$("field-list").children].find((card) =>
      card.querySelector('.field-provenance-btn[data-field-id="isv.color"]'),
    );
  const colorLabelInput = () => colorCard().querySelector("input.text-input");
  const colorChoiceOptions = () =>
    colorCard().querySelector("textarea.choice-options");
  fill(colorLabelInput(), "Shade");
  await flush(8);
  const devInheritProvenance = (extra = {}) => ({
    ok: true,
    app: form.app,
    revision: form.revision,
    core: formBoundLayers.core,
    version: formBoundLayers.version,
    through: "DEV",
    field: {
      id: "isv.color",
      owner: "ISV",
      kind: "choice",
      required: false,
    },
    inherited_label: { label: "Color", layer: "ISV" },
    steps: [
      {
        layer: "ISV",
        contribution: "defined",
        defined: {
          label: "Color",
          kind: "choice",
          required: false,
          options: ["Red", "Blue"],
        },
        label_override: null,
        options_appended: [],
        options_already_present: [],
        result: { label: "Color", options: ["Red", "Blue"] },
      },
      {
        layer: "DEV",
        contribution: "patched",
        label_override: devLabelOverrides["isv.color"] ?? "Shade",
        options_appended: [],
        options_already_present: [],
        result: { label: "Shade", options: ["Red", "Blue"] },
      },
    ],
    effective: {
      label: "Shade",
      label_layer: "DEV",
      kind: "choice",
      required: false,
      options: [
        { value: "Red", layer: "ISV" },
        { value: "Blue", layer: "ISV" },
      ],
    },
    saved_state: true,
    ...extra,
  });
  fieldProvenanceFixture = devInheritProvenance();
  fieldProvenanceNextError = null;
  fieldProvenanceDelay = null;
  const devColorHistoryBtn = colorCard().querySelector(".field-provenance-btn");
  devColorHistoryBtn.click();
  await flush(16);
  const provText = $("field-provenance-content").textContent;
  assert(
    provText.includes("Inherited label") &&
      provText.includes("Color (from ISV)"),
    "provenance shows inherited label and source layer",
  );
  const inheritBtn = d.querySelector(".field-inherit-label-btn");
  assert(inheritBtn, "DEV editor sees inherit control when label_override exists");
  assert.equal(inheritBtn.textContent, "Use inherited label");
  const postsBeforeInherit = formPostCount;
  fill($("form-title-input"), "Catalog (inherit draft title)");
  fill(colorChoiceOptions(), "Red\nBlue\nGreen");
  await flush(8);
  inheritBtn.click();
  await flush(12);
  assert.equal(formPostCount, postsBeforeInherit, "inherit action does not POST");
  assert.equal(colorLabelInput().value, "Color", "draft label set to inherited");
  assert.equal($("form-title-input").value, "Catalog (inherit draft title)");
  assert.equal(colorChoiceOptions().value, "Red\nBlue\nGreen");
  assert(
    colorCard().querySelector(".field-inherit-note"),
    "inline inherit note on field card",
  );
  assert(!$("btn-save").disabled, "inherit marks draft dirty for save");
  const inheritBtnPending = d.querySelector(".field-inherit-label-btn");
  assert(inheritBtnPending?.disabled, "inherit button disabled while pending");
  assert.equal(inheritBtnPending.textContent, "Inheriting label on save");
  assert(
    $("layer-overrides-list").textContent.includes("Inheriting label on save"),
    "pending inherit badge on overrides inventory",
  );
  assert(
    $("field-provenance-content").textContent.includes(
      "Will revert to inherited label on save.",
    ),
  );
  // Blocker 2 regression: cancelling a revert on field A while field B's
  // provenance request is pending must not render field A's history under B.
  let releaseFieldB;
  fieldProvenanceDelay = () => new Promise((r) => (releaseFieldB = r));
  const otherCard = [...$("field-list").children].find(
    (c) => c !== colorCard() && c.querySelector(".field-provenance-btn"),
  );
  assert(otherCard, "second field card exists for pending-history race check");
  otherCard.querySelector(".field-provenance-btn").click();
  await flush(4);
  const headingB = $("field-provenance-heading").textContent;
  fill(colorLabelInput(), "Shade");
  await flush(8);
  assert.equal(
    $("field-provenance-heading").textContent,
    headingB,
    "pending field B heading unchanged while editing field A",
  );
  assert(
    !$("field-provenance-content").querySelector(".field-inherit-label-btn"),
    "field A cached history/action did not render under pending field B",
  );
  releaseFieldB();
  fieldProvenanceDelay = null;
  await flush(12);
  $("btn-field-provenance-close").click();
  await flush(4);

  // Clean-draft redundant override test: revert must mark dirty solely via
  // draftInheritLabels (no pre-existing unsaved title/option edits) and
  // trigger beforeunload protection.
  await click("btn-reload");
  if (!$("confirm-bar").hidden) await click("btn-confirm-yes");
  await flush(20);
  await switchLayer("DEV");
  await flush(12);
  assert($("btn-save").disabled, "clean draft before redundant-override test");
  const baseColorLabel = colorLabelInput().value;
  isvFieldBaseLabels["isv.color"] = baseColorLabel;
  devLabelOverrides["isv.color"] = baseColorLabel;
  layerLabelOverridesFixture = {
    ok: true,
    app: form.app,
    revision: form.revision,
    core: formBoundLayers.core,
    version: formBoundLayers.version,
    layer: "DEV",
    saved_state: true,
    overrides: [
      {
        field: {
          id: "isv.color",
          owner: "ISV",
          kind: "choice",
          required: false,
        },
        current_label: baseColorLabel,
        inherited_label: { label: baseColorLabel, layer: "ISV" },
        redundant: true,
      },
    ],
  };
  await click("btn-layer-overrides-refresh");
  await flush(12);
  layerLabelOverridesFixture = null;
  assert(
    $("layer-overrides-list").textContent.includes("Matches inherited"),
    "redundant explicit override badge",
  );
  fieldProvenanceFixture = devInheritProvenance({
    inherited_label: { label: baseColorLabel, layer: "ISV" },
    steps: [
      {
        ...devInheritProvenance().steps[0],
        defined: {
          ...devInheritProvenance().steps[0].defined,
          label: baseColorLabel,
        },
        result: { label: baseColorLabel, options: ["Red", "Blue"] },
      },
      {
        ...devInheritProvenance().steps[1],
        label_override: baseColorLabel,
        result: { label: baseColorLabel, options: ["Red", "Blue"] },
      },
    ],
    effective: {
      label: baseColorLabel,
      label_layer: "DEV",
      kind: "choice",
      required: false,
      options: [
        { value: "Red", layer: "ISV" },
        { value: "Blue", layer: "ISV" },
      ],
    },
  });
  const invBtnBeforeStage = d.querySelector(
    '.layer-override-history-btn[data-field-id="isv.color"]',
  );
  assert(invBtnBeforeStage, "inventory history button present before stage");
  colorCard().querySelector(".field-provenance-btn").click();
  await flush(12);
  const redundantInherit = d.querySelector(".field-inherit-label-btn");
  assert(redundantInherit, "redundant override still offers inherit");
  redundantInherit.click();
  await flush(12);
  assert(!$("btn-save").disabled, "redundant override inherit marks clean draft dirty");
  assert(
    invBtnBeforeStage.isConnected,
    "updating pending inherit badge preserves inventory button node",
  );
  // Regression (should-fix 1): closing Layer history opened from a field card
  // returns focus to the field card's button, not the inventory button.
  $("btn-field-provenance-close").click();
  await flush(4);
  assert.equal(
    d.activeElement,
    colorCard().querySelector(".field-provenance-btn"),
    "closing history opened from field card focuses field card button",
  );
  // Regression (blocker 2): 401 on Refresh while a redundant inherit revert is
  // staged preserves draftInheritLabels across re-login and submits it on save.
  layerLabelOverridesNextError = {
    body: { error: "sign in required" },
    status: 401,
  };
  await click("btn-layer-overrides-refresh");
  await flush(16);
  layerLabelOverridesNextError = null;
  assert(!$("view-login").hidden, "401 on refresh returns to login with pending draft");
  fill($("key-input"), "a".repeat(64));
  $("login-form").dispatchEvent(new w.Event("submit", { cancelable: true }));
  await flush(32);
  assert(!$("view-workspace").hidden, "re-login returns to workspace");
  assert(
    !$("btn-save").disabled,
    "recovered redundant inherit revert keeps Save enabled",
  );
  assert(
    colorCard().querySelector(".field-inherit-note"),
    "recovered redundant inherit revert restores inline note",
  );
  // Regression (blocker 3): a held pre-save Refresh 200 response released while
  // save awaits its composed-form GET must not overwrite the newer revision.
  let releasePreSaveRefresh;
  let releaseComposedGet;
  const revBeforeSave = form.revision;
  layerLabelOverridesDelay = () =>
    new Promise((resolve) => {
      releasePreSaveRefresh = resolve;
    });
  $("btn-layer-overrides-refresh").click();
  await flush(4);
  layerLabelOverridesDelay = null;
  formComposedGetDelay = () =>
    new Promise((resolve) => {
      releaseComposedGet = resolve;
    });
  lastFormPostBody = null;
  const saveDone = click("btn-save");
  await flush(12);
  assert.deepEqual(
    lastFormPostBody?.inherit_labels,
    ["isv.color"],
    "recovered save submits inherit_labels",
  );
  // Release the captured rev-N 200 Refresh response while save is mid-composed-GET.
  releasePreSaveRefresh();
  await flush(12);
  assert(
    !$("layer-overrides-banner").textContent.includes(
      "revision " + revBeforeSave + ",",
    ),
    "stale pre-save Refresh 200 response ignored mid-save",
  );
  releaseComposedGet();
  await saveDone;
  await flush(16);
  assert(
    $("layer-overrides-banner").textContent.includes(
      "revision " + form.revision + ",",
    ),
    "panel reflects newer committed revision after save completes",
  );
  // Delayed Refresh 503 error captured before layer switch is also ignored.
  let releaseDelayedErr;
  layerLabelOverridesDelay = () =>
    new Promise((resolve) => {
      releaseDelayedErr = resolve;
    });
  layerLabelOverridesNextError = {
    body: { error: "stale refresh error" },
    status: 503,
  };
  $("btn-layer-overrides-refresh").click();
  await flush(4);
  layerLabelOverridesDelay = null;
  await switchLayer("ISV");
  releaseDelayedErr();
  await flush(16);
  assert(
    !$("layer-overrides-status").textContent.includes("stale refresh error"),
    "delayed Refresh 503 error from older scope ignored",
  );
  await switchLayer("DEV");
  // Re-stage redundant override for the existing cancel-by-typing test below.
  devLabelOverrides["isv.color"] = baseColorLabel;
  fieldProvenanceFixture = devInheritProvenance({
    inherited_label: { label: baseColorLabel, layer: "ISV" },
    steps: [
      {
        ...devInheritProvenance().steps[0],
        defined: {
          ...devInheritProvenance().steps[0].defined,
          label: baseColorLabel,
        },
        result: { label: baseColorLabel, options: ["Red", "Blue"] },
      },
      {
        ...devInheritProvenance().steps[1],
        label_override: baseColorLabel,
        result: { label: baseColorLabel, options: ["Red", "Blue"] },
      },
    ],
    effective: {
      label: baseColorLabel,
      label_layer: "DEV",
      kind: "choice",
      required: false,
      options: [
        { value: "Red", layer: "ISV" },
        { value: "Blue", layer: "ISV" },
      ],
    },
  });
  colorCard().querySelector(".field-provenance-btn").click();
  await flush(12);
  d.querySelector(".field-inherit-label-btn").click();
  await flush(12);
  const unloadEvt = new w.Event("beforeunload", { cancelable: true });
  w.dispatchEvent(unloadEvt);
  assert(unloadEvt.defaultPrevented, "beforeunload protects dirty inherit draft");
  fill(colorLabelInput(), "Custom shade");
  await flush(8);
  assert(
    !colorCard().querySelector(".field-inherit-note"),
    "typing in label cancels inherit revert",
  );
  const refreshedInherit = d.querySelector(".field-inherit-label-btn");
  assert(
    refreshedInherit && !refreshedInherit.disabled,
    "provenance action refreshed after label edit",
  );
  lastFormPostBody = null;
  await click("btn-save");
  await flush(12);
  assert.equal(lastFormPostLayer, "DEV");
  assert.equal(
    lastFormPostBody?.inherit_labels,
    undefined,
    "save omits inherit_labels after label edit cancels revert",
  );
  // Conflict rebase with a real revision increment AND concurrent lower-layer
  // rename: rebase updates saved.revision, refreshes the pending inherited
  // label, surfaces a review notice, and retry save succeeds.
  devLabelOverrides["isv.color"] = "Custom shade";
  fieldProvenanceFixture = devInheritProvenance({
    inherited_label: { label: "Color", layer: "ISV" },
  });
  colorCard().querySelector(".field-provenance-btn").click();
  await flush(12);
  d.querySelector(".field-inherit-label-btn").click();
  await flush(12);
  assert.equal(colorLabelInput().value, "Color");
  fill($("form-title-input"), "Catalog (inherit conflict title)");
  await flush(4);
  const saveRev = form.revision;
  // Simulate concurrent server revision increment + LOC renaming Color -> Primary Color
  // BEFORE the user clicks Save (which triggers 409 and conflict() fetching latest at saveRev + 1).
  form.revision = saveRev + 1;
  formLayerSaveConflictOnce = "form changed, reload before saving";
  lastFormPostBody = null;
  await click("btn-save");
  await flush(12);
  assert(!$("conflict-panel").hidden, "409 conflict on inherit save");
  assert(lastFormPostBody?.inherit_labels?.includes("isv.color"));
  assert(
    $("btn-conflict-retry-fetch").hidden,
    "fetch latest hidden after conflict panel loads",
  );
  // Second concurrent save on the server after the panel loaded: keep draft must
  // refetch latest before provenance, not retry at the stale revision forever.
  form.revision = saveRev + 2;
  assert.equal(
    $("form-title-input").value,
    "Catalog (inherit conflict title)",
    "conflict panel preserves unrelated draft title",
  );
  // Simulate a 503 during rebase provenance refresh: conflict panel must stay
  // visible with btn-save disabled and retryable via btn-conflict-rebase.
  fieldProvenanceNextError = {
    status: 503,
    body: { error: "temporary provenance failure" },
  };
  await click("btn-conflict-rebase");
  await flush(16);
  assert(!$("conflict-panel").hidden, "conflict panel stays visible on rebase provenance 503");
  assert($("btn-save").disabled, "btn-save stays disabled on rebase provenance 503");
  assert(!$("btn-conflict-rebase").disabled, "btn-conflict-rebase stays retryable after 503");
  assert(
    $("conflict-summary").textContent.includes("Could not refresh inherited label"),
    "conflict summary reports failed provenance refresh",
  );
  fieldProvenanceNextError = null;
  fieldProvenanceFixture = devInheritProvenance({
    revision: form.revision,
    inherited_label: { label: "Primary Color", layer: "LOC" },
  });
  await click("btn-conflict-rebase");
  await flush(16);
  assert($("conflict-panel").hidden, "conflict panel closes after retry succeeds");
  assert(
    colorCard().querySelector(".field-inherit-note"),
    "rebase preserves inherit_labels draft state",
  );
  assert.equal(
    colorLabelInput().value,
    "Primary Color",
    "rebase refreshes draft label to new inherited label",
  );
  assert(
    $("workspace-notice").textContent.includes("Primary Color"),
    "rebase surfaces notice when inherited label changed",
  );
  formLayerSaveConflictOnce = null;
  lastFormPostBody = null;
  await click("btn-save");
  await flush(12);
  assert.deepEqual(lastFormPostBody?.inherit_labels, ["isv.color"]);
  assert.equal(
    lastFormPostBody?.fields?.find((f) => f.id === "isv.color")?.label,
    "Primary Color",
  );
  assert.equal(form.revision, saveRev + 3);
  assert($("btn-save").disabled, "successful inherit save clears dirty immediately from POST response");
  assert(
    !colorCard().querySelector(".field-inherit-note"),
    "successful save clears inherit state immediately from POST response",
  );
  // Blocker 2 regression: inherit save response is DEV-through; history must
  // compare the full composed saved form (including unchanged CUS fields).
  const historyRev = form.revision;
  historyStore = [
    {
      revision: historyRev,
      title: form.title,
      user: form.user,
      at: 1_800_000_100,
      restored_from: null,
      fields: structuredClone(form.fields),
    },
  ];
  await click("btn-refresh-history");
  await flush(12);
  $("history-list").firstElementChild.click();
  await flush(12);
  assert(!$("history-compare").hidden, "history compare opens after inherit save");
  assert(
    !$("history-compare-current-fields").querySelector(
      "[data-history-field-id='cus.tag'].history-changed",
    ),
    "unchanged CUS fields are not marked changed in history compare",
  );
  assert(
    $("btn-history-restore").disabled,
    "history restore disabled when current matches selected full snapshot",
  );
  // Post-inherit composed GET failure must not undo a committed inherit save.
  devLabelOverrides["isv.color"] = "Shade";
  fieldProvenanceFixture = devInheritProvenance();
  colorCard().querySelector(".field-provenance-btn").click();
  await flush(12);
  d.querySelector(".field-inherit-label-btn").click();
  await flush(8);
  const revBeforeComposedFail = form.revision;
  formComposedGetErrorOnce = "composed refresh unavailable";
  formLayerSaveConflictOnce = null;
  lastFormPostBody = null;
  await click("btn-save");
  await flush(12);
  assert.equal(form.revision, revBeforeComposedFail + 1);
  assert(
    $("workspace-notice").textContent.includes("Revision " + form.revision + " saved."),
    "inherit save succeeds when composed GET fails after POST",
  );
  assert($("btn-save").disabled, "composed GET failure still clears dirty after POST");
  assert.deepEqual(lastFormPostBody?.inherit_labels, ["isv.color"]);
  const historyRevFail = form.revision;
  historyStore = [
    {
      revision: historyRevFail,
      title: form.title,
      user: form.user,
      at: 1_800_000_200,
      restored_from: null,
      fields: structuredClone(form.fields),
    },
  ];
  await click("btn-refresh-history");
  await flush(12);
  $("history-list").firstElementChild.click();
  await flush(12);
  assert(
    !$("history-compare").hidden,
    "history compare works after composed GET failure once client reloads form",
  );
  // Stale composed revision must not advance saved.revision past the POST commit.
  devLabelOverrides["isv.color"] = "Shade";
  fieldProvenanceFixture = devInheritProvenance();
  colorCard().querySelector(".field-provenance-btn").click();
  await flush(12);
  d.querySelector(".field-inherit-label-btn").click();
  await flush(8);
  const revBeforeAhead = form.revision;
  formComposedGetAheadOnce = true;
  lastFormPostBody = null;
  await click("btn-save");
  await flush(12);
  assert.equal(form.revision, revBeforeAhead + 1);
  assert(
    $("workspace-notice").textContent.includes("Revision " + form.revision + " saved."),
    "inherit save succeeds when composed GET returns a later revision",
  );
  assert($("btn-save").disabled);
  historyStore = [
    {
      revision: form.revision,
      title: form.title,
      user: form.user,
      at: 1_800_000_300,
      restored_from: null,
      fields: structuredClone(form.fields),
    },
  ];
  $("history-list").replaceChildren();
  await click("btn-refresh-history");
  await flush(12);
  $("history-list").firstElementChild.click();
  await flush(12);
  assert(!$("history-compare").hidden, "history compare after ahead composed GET when revisions match on reload");
  // Open history compare before save: mismatch/failure hides misleading diff until reload.
  $("history-list").firstElementChild.click();
  await flush(8);
  assert(!$("history-compare").hidden);
  devLabelOverrides["isv.color"] = "Shade";
  fieldProvenanceFixture = devInheritProvenance();
  colorCard().querySelector(".field-provenance-btn").click();
  await flush(12);
  d.querySelector(".field-inherit-label-btn").click();
  await flush(8);
  formComposedGetErrorOnce = "composed refresh unavailable";
  lastFormPostBody = null;
  await click("btn-save");
  await flush(12);
  assert(
    $("history-compare").hidden,
    "inherit save clears open history compare when composed snapshot is unavailable",
  );
  assert(
    $("workspace-notice").textContent.includes("saved."),
    "save notice still shown when history compare cleared",
  );
  // Conflict adopt clears draftInheritLabels.
  devLabelOverrides["isv.color"] = "Shade";
  fieldProvenanceFixture = devInheritProvenance();
  colorCard().querySelector(".field-provenance-btn").click();
  await flush(12);
  d.querySelector(".field-inherit-label-btn").click();
  await flush(12);
  formLayerSaveConflictOnce = "form changed, reload before saving";
  await click("btn-save");
  await flush(12);
  assert(!$("conflict-panel").hidden, "409 conflict before adopt");
  await click("btn-conflict-adopt");
  if (!$("confirm-bar").hidden) await click("btn-confirm-yes");
  await flush(20);
  assert(
    !colorCard()?.querySelector(".field-inherit-note"),
    "conflict adopt clears draftInheritLabels",
  );
  await switchLayer("DEV");
  await flush(12);
  fill(colorLabelInput(), "Shade");
  await flush(4);
  fieldProvenanceFixture = devInheritProvenance();
  devColorHistoryBtn.click();
  await flush(12);
  d.querySelector(".field-inherit-label-btn").click();
  await flush(8);
  $("layer-cus").click();
  assert(!$("confirm-bar").hidden, "dirty inherit draft protected on layer switch");
  await click("btn-confirm-no");
  fill(colorLabelInput(), "Shade");
  await flush(4);
  fieldProvenanceFixture = devInheritProvenance();
  devColorHistoryBtn.click();
  await flush(12);
  d.querySelector(".field-inherit-label-btn").click();
  await flush(8);
  await switchLayer("CUS");
  fill($("form-title-input"), "Catalog (CUS inherit cancel)");
  await flush(4);
  fieldProvenanceFixture = {
    ...devInheritProvenance(),
    through: "CUS",
    inherited_label: { label: "Color", layer: "ISV" },
    steps: [
      devInheritProvenance().steps[0],
      {
        layer: "CUS",
        contribution: "none",
        label_override: null,
        options_appended: [],
        options_already_present: [],
        result: { label: "Shade", options: ["Red", "Blue"] },
      },
    ],
  };
  const cusColorBtn = [...$("field-list").children]
    .find((card) => card.querySelector('.field-provenance-btn[aria-label^="Layer history for"]'))
    ?.querySelector(".field-provenance-btn");
  cusColorBtn.click();
  await flush(12);
  assert(
    !$("field-provenance-content").querySelector(".field-inherit-label-btn"),
    "CUS without through-layer label_override hides revert button",
  );
  assert(
    $("field-provenance-content").textContent.includes("Color (from ISV)"),
    "read-only layer still shows inherited label info",
  );
  $("btn-field-provenance-close").click();
  await flush(4);
  await switchLayer("ISV");
  fieldProvenanceFixture = devInheritProvenance({ through: "ISV", inherited_label: null });
  const isvColorBtn = $("field-list")
    .querySelector(".field-provenance-btn");
  isvColorBtn.click();
  await flush(12);
  assert(
    !$("field-provenance-content").querySelector(".field-inherit-label-btn"),
    "non-editable ISV layer hides revert button",
  );
  $("btn-field-provenance-close").click();
  await flush(4);
  await switchLayer("DEV");
  await flush(12);
  editable = false;
  await click("btn-reload");
  if (!$("confirm-bar").hidden) await click("btn-confirm-yes");
  await flush(20);
  fieldProvenanceFixture = devInheritProvenance();
  const roColorBtn = colorCard()?.querySelector(".field-provenance-btn");
  assert(roColorBtn, "read-only designer still has Layer history button");
  roColorBtn.click();
  await flush(12);
  assert(
    $("field-provenance-content").textContent.includes("Inherited label"),
    "read-only session renders provenance with Inherited label",
  );
  assert(
    !$("field-provenance-content").querySelector(".field-inherit-label-btn"),
    "read-only session hides revert button",
  );
  $("btn-field-provenance-close").click();
  await flush(4);
  editable = true;
  await click("btn-reload");
  if (!$("confirm-bar").hidden) await click("btn-confirm-yes");
  await flush(20);
  await switchLayer("DEV");
  await flush(12);
  let releaseStaleInherit;
  fieldProvenanceDelay = () => new Promise((r) => (releaseStaleInherit = r));
  fieldProvenanceFixture = devInheritProvenance({
    through: "STALE",
    field: { id: "stale.inherit", owner: "ISV", kind: "text", required: false },
    inherited_label: { label: "Stale", layer: "ISV" },
    steps: [
      {
        layer: "DEV",
        contribution: "patched",
        label_override: "X",
        options_appended: [],
        options_already_present: [],
        result: { label: "X", options: null },
      },
    ],
  });
  colorCard().querySelector(".field-provenance-btn").click();
  await flush(4);
  await switchLayer("CUS");
  releaseStaleInherit();
  fieldProvenanceDelay = null;
  await flush(16);
  assert(
    !$("field-provenance-content").textContent.includes("stale.inherit"),
    "stale inherit provenance response ignored",
  );
  await switchLayer("DEV");
  await flush(12);
  devLabelOverrides = {};
  fieldProvenanceFixture = null;
  assert(!$("core-review-panel").hidden, "core review on DEV layer");
  assert(
    $("core-review-meta").textContent.includes("version 2"),
    "core review meta",
  );
  assert(
    coreReviewRequests.some((r) => !Object.prototype.hasOwnProperty.call(r, "version")),
    "listed installed versions",
  );
  const coreReviewSelect = $("core-review-version");
  assert(
    [...coreReviewSelect.options].some((o) => o.value === "3" && !o.disabled),
    "newer installed version selectable",
  );
  assert(
    [...coreReviewSelect.options].some(
      (o) => o.value === "1" && !o.disabled && o.textContent.includes("(rollback)"),
    ),
    "older installed version selectable and labelled rollback",
  );
  assert.equal(
    d.querySelector("[data-core-review-apply], #btn-core-review-apply"),
    null,
    "no apply control in core review panel",
  );
  coreReviewSelect.value = "3";
  coreReviewSelect.dispatchEvent(new w.Event("change", { bubbles: true }));
  await flush(20);
  assert(!$("core-review-results").hidden, "assessment results visible");
  assert(
    $("core-review-outcome").textContent.includes("Safe:") &&
      $("core-review-outcome").textContent.includes("version 3"),
    "safe outcome banner",
  );
  assert(!$("core-review-impact").hidden, "impact visible");
  assert(
    $("core-review-impact-sections").textContent.includes("New shelf"),
    "impact lists added fields",
  );
  assert(
    $("core-review-layers-wrap").textContent.includes("DEV"),
    "local layers block lists overlays",
  );
  const draftTitleBeforeReview = "Catalog (DEV review)";
  fill($("form-title-input"), draftTitleBeforeReview);
  assert.equal($("form-title-input").value, draftTitleBeforeReview);
  assert(
    $("core-review-operator").textContent.includes("core-change-apply"),
    "operator workflow guidance",
  );
  coreReviewFixture = {
    assessment: {
      version: 1,
      from_version: 2,
      app_revision: form.revision,
      direction: "rollback",
      outcome: "blocked",
      blockers: [
        {
          code: "removed_field_has_values",
          message: "records store values in a removed field",
          field: "isv.legacy",
          label: "Legacy tag",
          records: 4,
        },
        {
          code: "required_missing",
          message: "records lack a value for a required field",
          field: "isv.item",
          label: "Product",
          records: 2,
        },
      ],
      layers: defaultCoreReviewLayers(),
    },
    impact: {
      app: form.app,
      core: "inventory",
      from_version: 2,
      to_version: 1,
      app_revision: form.revision,
      records: rows.length,
      title: form.title,
      removed: [{ id: "isv.legacy", label: "Legacy tag", kind: "text" }],
    },
  };
  coreReviewSelect.value = "1";
  coreReviewSelect.dispatchEvent(new w.Event("change", { bubbles: true }));
  await flush(20);
  assert(
    $("core-review-outcome").textContent.includes("Blocked:") &&
      $("core-review-outcome").textContent.includes("2 issue"),
    "blocked outcome banner with issue count",
  );
  const blockerText = $("core-review-blockers").textContent;
  assert(blockerText.includes("4 record"), "blocker shows record count");
  assert(
    blockerText.includes("Clear or migrate") && blockerText.includes("Fill the field"),
    "blocker remedies shown",
  );
  assert(!blockerText.includes("W-1") && !blockerText.includes(" ok"), "no record values in UI");
  assert.equal($("form-title-input").value, draftTitleBeforeReview);
  coreReviewFixture = {
    assessment: {
      version: 3,
      from_version: 2,
      app_revision: form.revision,
      direction: "upgrade",
      outcome: "safe",
      blockers: [],
      layers: defaultCoreReviewLayers(),
    },
    impact: buildCoreReviewImpact(3, 2, "inventory"),
  };
  coreReviewSelect.value = "3";
  coreReviewSelect.dispatchEvent(new w.Event("change", { bubbles: true }));
  await flush(20);
  assert(!$("core-review-outcome").hidden, "fresh assessment after re-select");
  coreReviewFixture = {
    assessment: {
      version: 3,
      from_version: 2,
      app_revision: form.revision,
      direction: "upgrade",
      outcome: "blocked",
      blockers: [
        {
          code: "layer_conflict",
          message: "label collision between layers",
          label: "Shelf",
          layer: "DEV",
        },
      ],
      layers: [
        { layer: "LOC", fields: 0, patches: 0, touched: [], conflict: false },
        { layer: "DEV", fields: 1, patches: 0, touched: [], conflict: true },
        { layer: "CUS", fields: 0, patches: 0, touched: [], conflict: false },
      ],
    },
    impact: null,
  };
  coreReviewSelect.value = "1";
  coreReviewSelect.dispatchEvent(new w.Event("change", { bubbles: true }));
  coreReviewSelect.value = "3";
  coreReviewSelect.dispatchEvent(new w.Event("change", { bubbles: true }));
  await flush(20);
  const conflictText = $("core-review-blockers").textContent;
  assert(
    conflictText.includes("DEV layer") && conflictText.includes("Shelf"),
    "layer conflict names the layer and the colliding label",
  );
  assert(
    $("core-review-layers").textContent.includes("conflict"),
    "layers block flags the conflicting layer",
  );
  assert($("core-review-impact").hidden, "no impact sections on a layer conflict");
  assert(
    !$("core-review-results").querySelector("button"),
    "assessment offers no apply action",
  );
  coreReviewFixture = {
    assessment: {
      version: 3,
      from_version: 2,
      app_revision: form.revision,
      direction: "upgrade",
      outcome: "safe",
      blockers: [],
      layers: defaultCoreReviewLayers(),
    },
    impact: buildCoreReviewImpact(3, 2, "inventory"),
  };
  coreReviewSelect.value = "1";
  coreReviewSelect.dispatchEvent(new w.Event("change", { bubbles: true }));
  coreReviewSelect.value = "3";
  coreReviewSelect.dispatchEvent(new w.Event("change", { bubbles: true }));
  await flush(20);
  assert(!$("core-review-outcome").hidden, "safe assessment after conflict");
  form.revision = 99;
  coreReviewFixture = null;
  await click("btn-reload");
  await click("btn-confirm-yes");
  await flush(24);
  await switchLayer("DEV");
  await flush(24);
  assert(!$("core-review-stale").hidden, "stale warning after revision change");
  assert($("core-review-outcome").hidden, "outcome hidden while stale");
  await click("btn-core-review-refresh");
  await flush(40);
  assert($("core-review-stale").hidden, "stale cleared after refresh and re-request");
  assert(
    $("core-review-outcome").textContent.includes("Safe:"),
    "outcome returns after refresh",
  );
  coreReviewFixture = null;
  coreReviewImpactError = "<unsafe>";
  coreReviewSelect.value = "3";
  coreReviewSelect.dispatchEvent(new w.Event("change", { bubbles: true }));
  await flush(20);
  assert(
    $("core-review-error").textContent.includes("<unsafe>"),
    "server error shown as text",
  );
  assert.equal(
    $("core-review-error").innerHTML.includes("<script"),
    false,
    "error is not parsed as HTML",
  );
  coreReviewImpactError = null;
  coreReviewImpactDelay = 50;
  coreReviewSelect.value = "3";
  coreReviewSelect.dispatchEvent(new w.Event("change", { bubbles: true }));
  await flush(10);
  await switchLayer("CUS");
  await flush(80);
  assert(
    $("core-review-results").hidden,
    "in-flight assessment discarded after leaving DEV layer",
  );
  assert(
    $("core-review-panel").hidden,
    "core review hides outside DEV layer",
  );
  coreReviewImpactDelay = null;
  await switchLayer("DEV");
  await flush(24);
  fill($("form-title-input"), "Catalog (DEV)");
  $("layer-isv").click();
  assert(!$("confirm-bar").hidden, "dirty layer switch requires confirmation");
  await click("btn-confirm-no");
  assert($("layer-dev").checked && !$("layer-isv").checked, "cancel keeps the current layer selected");
  assert.equal($("form-title-input").value, "Catalog (DEV)", "cancel preserves the layer draft");
  const isvItemLabel = $("field-list").children[0].querySelector("input.text-input");
  fill(isvItemLabel, "Item label at DEV");
  formLayerSaveError = "label collision between layers";
  await click("btn-save");
  assert($("conflict-panel").hidden, "validation denial does not offer a stale-draft rebase");
  assert($("workspace-error").textContent.includes(formLayerSaveError));
  assert.equal(isvItemLabel.value, "Item label at DEV");
  formLayerSaveError = null;
  await click("btn-save");
  await flush(12);
  assert.equal(lastFormPostLayer, "DEV");
  assert.equal(form.fields[0].label, "Item label at DEV");
  assert.equal(form.fields[0].required, true, "display overrides preserve inherited validation");
  assert.equal(form.revision, 100);
  await click("tab-records");
  if (!$("confirm-bar").hidden) await click("btn-confirm-yes");
  await flush(24);
  assert.equal(form.title, "Catalog", "records keep effective title after layer save");
  await click("tab-designer");
  if (!$("confirm-bar").hidden) await click("btn-confirm-yes");
  await flush(16);
  await switchLayer("CUS");
  fill($("form-title-input"), "Customer catalog");
  await click("btn-save");
  await flush(12);
  assert.equal(lastFormPostLayer, "CUS");
  assert.equal(form.title, "Customer catalog");
  await click("tab-records");
  if (!$("confirm-bar").hidden) await click("btn-confirm-yes");
  await flush(24);
  assert.equal(
    formLayerGetLog[formLayerGetLog.length - 1],
    null,
    "records tab reload uses effective GET /api/form",
  );
  await click("tab-designer");
  if (!$("confirm-bar").hidden) await click("btn-confirm-yes");
  await flush(12);
  await flush(12);
  $("history-list").firstElementChild.click();
  await flush(12);
  assert(!$("history-compare").hidden);
  assert(
    $("btn-history-restore").hidden,
    "bound apps disable single-form restore",
  );

  const openMyAccess = async () => {
    if (!$("my-access-panel").hidden) {
      await flush(12);
      return;
    }
    $("btn-my-access").focus();
    await click("btn-my-access");
    await flush(12);
    assert(!$("my-access-panel").hidden, "my access panel opens");
    assert.equal(
      $("btn-my-access").getAttribute("aria-expanded"),
      "true",
      "my access toggle expanded",
    );
  };
  const closeMyAccess = async () => {
    await click("btn-my-access-close");
    assert($("my-access-panel").hidden, "my access panel closes");
    assert.equal(
      $("btn-my-access").getAttribute("aria-expanded"),
      "false",
      "my access toggle collapsed",
    );
  };
  const myAccessBefore = myAccessRequests.length;
  const mySessionsBefore = mySessionsRequests.length;
  await openMyAccess();
  assert.equal(
    myAccessRequests.length,
    myAccessBefore + 1,
    "open my access loads my-access",
  );
  assert.equal(
    mySessionsRequests.length,
    mySessionsBefore + 1,
    "open my access loads my-sessions independently",
  );
  assert(
    $("my-sessions-summary").textContent.includes("GMT"),
    "my sessions shows UTC expiry",
  );
  assert(
    $("my-sessions-summary").textContent.includes("remaining"),
    "my sessions shows remaining time",
  );
  assert(
    $("my-sessions-summary").textContent.includes("2 other active sessions"),
    "my sessions shows other session count",
  );
  assert(!$("btn-my-sessions-revoke").disabled, "other sessions enable revoke");
  const sessionsNote = d.querySelector(".my-sessions-note");
  assert(sessionsNote, "my sessions note present");
  assert(
    sessionsNote.textContent.includes("sharing this cookie"),
    "note mentions shared cookie tabs",
  );
  assert(
    sessionsNote.textContent.includes("does not rotate your access key"),
    "note mentions no key rotation",
  );
  assert(
    $("my-access-summary").textContent.includes("alice"),
    "my access shows user",
  );
  assert(
    $("my-access-summary").textContent.includes("inventory"),
    "my access shows app",
  );
  assert(
    $("my-access-capabilities").textContent.includes("Edit form"),
    "bound DEV designer shows designer edit",
  );
  const corporateSignInBadge = () => {
    for (const item of $("my-access-capabilities").querySelectorAll(
      ".my-access-capability",
    )) {
      const title = item.querySelector(".my-access-capability-title");
      if (title?.textContent !== "Corporate sign-in") continue;
      const badge = item.querySelector(".my-access-badge");
      const detail = item.querySelector(".my-access-capability-detail");
      return {
        badge: badge?.textContent ?? "",
        detail: detail?.textContent ?? "",
      };
    }
    return { badge: "", detail: "" };
  };
  const ssoDefault = corporateSignInBadge();
  assert.equal(ssoDefault.badge, "Not linked", "default my access shows not linked");
  assert(
    ssoDefault.detail.includes("Sign-in still uses your Formalys key."),
    "corporate sign-in hint",
  );
  myAccessFixture = {
    ...buildMyAccessResponse(),
    access: { ...buildMyAccessResponse().access, sso_linked: true },
  };
  await click("btn-my-access-refresh");
  await flush(12);
  assert.equal(
    corporateSignInBadge().badge,
    "Linked",
    "sso_linked true shows linked",
  );
  myAccessFixture = {
    ...buildMyAccessResponse(),
    access: { ...buildMyAccessResponse().access, sso_linked: false },
  };
  await click("btn-my-access-refresh");
  await flush(12);
  assert.equal(
    corporateSignInBadge().badge,
    "Not linked",
    "sso_linked false shows not linked",
  );
  const accessNoSso = { ...buildMyAccessResponse().access };
  delete accessNoSso.sso_linked;
  myAccessFixture = { ...buildMyAccessResponse(), access: accessNoSso };
  await click("btn-my-access-refresh");
  await flush(12);
  assert.equal(
    corporateSignInBadge().badge,
    "Not linked",
    "missing sso_linked shows not linked",
  );
  myAccessFixture = {
    ...buildMyAccessResponse(),
    access: { ...buildMyAccessResponse().access, sso_linked: "yes" },
  };
  await click("btn-my-access-refresh");
  await flush(12);
  assert.equal(
    corporateSignInBadge().badge,
    "Not linked",
    "non-boolean sso_linked shows not linked",
  );
  myAccessFixture = null;
  assert(
    $("my-access-layers-wrap").textContent.includes("CUS") &&
      $("my-access-layers-wrap").textContent.includes("Granted"),
    "bound DEV designer shows granted CUS layer",
  );
  assert(
    $("my-access-layers-wrap").textContent.includes("LOC") &&
      $("my-access-layers-wrap").textContent.includes("No layer grant"),
    "bound DEV designer shows LOC without grant",
  );
  assert($("my-access-changed").hidden, "matching access hides drift banner");
  fill($("form-title-input"), "Draft title for my access");
  await flush(8);
  const catalogInput = $("catalog-form").querySelector("input.text-input");
  if (catalogInput) fill(catalogInput, "Catalog draft name");
  const dirtyTitle = $("form-title-input").value;
  const dirtyCatalog = catalogInput?.value ?? null;
  assert(
    $("ws-dirty-pill").textContent.includes("Unsaved"),
    "designer draft dirty before my-access refresh",
  );
  await click("btn-my-access-refresh");
  await flush(12);
  assert.equal(
    myAccessRequests.length,
    myAccessBefore + 6,
    "refresh loads my-access again",
  );
  assert.equal(
    mySessionsRequests.length,
    mySessionsBefore + 6,
    "refresh loads my-sessions again",
  );
  assert.equal($("form-title-input").value, dirtyTitle, "refresh preserves designer draft");
  if (catalogInput)
    assert.equal(catalogInput.value, dirtyCatalog, "refresh preserves catalog draft");
  await closeMyAccess();
  await openMyAccess();
  assert.equal($("form-title-input").value, dirtyTitle, "reopen preserves designer draft");
  myAccessFixture = buildMyAccessResponse();
  myAccessFixture.layers = myAccessFixture.layers.map((layer) =>
    layer.layer === "LOC"
      ? { ...layer, editable: true, reason: "granted" }
      : layer,
  );
  await click("btn-my-access-refresh");
  await flush(12);
  assert(!$("my-access-changed").hidden, "layer grant drift shows reload banner");
  $("btn-my-access-reload").click();
  assert(!$("confirm-bar").hidden, "reload workspace respects dirty drafts");
  await click("btn-confirm-no");
  $("btn-my-access-reload").click();
  await click("btn-confirm-yes");
  await flush(24);
  assert($("my-access-panel").hidden, "reload via confirm closes my access");
  myAccessFixture = null;
  await openMyAccess();
  myAccessNextError = { status: 503, message: "service unavailable" };
  await click("btn-my-access-refresh");
  await flush(12);
  assert(
    !$("my-access-error").hidden &&
      $("my-access-error").textContent.includes("service unavailable"),
    "503 shows inline my access error",
  );
  assert(
    $("my-sessions-summary").textContent.includes("other active session"),
    "my-access 503 does not erase my-sessions summary",
  );
  myAccessNextError = null;
  mySessionsNextError = { status: 503, message: "sessions unavailable" };
  await click("btn-my-access-refresh");
  await flush(12);
  assert(
    !$("my-sessions-error").hidden &&
      $("my-sessions-error").textContent.includes("sessions unavailable"),
    "my sessions 503 shows inline error",
  );
  assert(
    $("my-access-summary").textContent.includes("alice"),
    "my-sessions 503 does not erase my-access summary",
  );
  mySessionsNextError = null;
  await click("btn-my-access-refresh");
  await flush(12);
  assert($("my-access-error").hidden, "successful refresh clears my access error");
  // Preserve known drift notice across a subsequent refresh failure (503).
  myAccessFixture = buildMyAccessResponse();
  myAccessFixture.role = "viewer";
  myAccessFixture.access = {
    ...myAccessFixture.access,
    designer_edit: false,
    designer_history: false,
    record_write: false,
  };
  await click("btn-my-access-refresh");
  await flush(12);
  assert(!$("my-access-changed").hidden, "role change shows drift notice");
  myAccessNextError = { status: 503, message: "still unavailable" };
  await click("btn-my-access-refresh");
  await flush(12);
  assert(!$("my-access-error").hidden, "503 shows inline error");
  assert(
    !$("my-access-changed").hidden,
    "failed refresh preserves already-known drift notice",
  );
  myAccessNextError = null;
  myAccessFixture = null;
  await click("btn-my-access-refresh");
  await flush(12);
  assert($("my-access-changed").hidden, "matching refresh clears drift notice");
  // Deterministic stale-response tests using manually resolved promises:
  // (a) stale 200 after a newer refresh; (b) stale 401 after close; (c) stale 412 after workspace reset.
  myAccessDeferred = [];
  myAccessFixture = { ...buildMyAccessResponse(), user: "stale-refresh-user" };
  $("btn-my-access-refresh").click();
  await flush(4);
  assert.equal(myAccessDeferred.length, 1, "first refresh is pending");
  const resolveStale200 = myAccessDeferred.shift();
  myAccessDeferred = null;
  myAccessFixture = null;
  await click("btn-my-access-refresh");
  await flush(12);
  resolveStale200();
  await flush(12);
  assert(
    !$("my-access-summary").textContent.includes("stale-refresh-user"),
    "stale 200 ignored after newer refresh",
  );
  myAccessDeferred = [];
  myAccessNextError = { status: 401, message: "stale 401" };
  $("btn-my-access-refresh").click();
  await flush(4);
  const resolveStale401 = myAccessDeferred.shift();
  myAccessDeferred = null;
  await closeMyAccess();
  resolveStale401();
  await flush(12);
  assert($("view-login").hidden, "stale 401 ignored after panel close");
  await openMyAccess();
  myAccessDeferred = [];
  myAccessNextError = { status: 412, message: "stale 412" };
  $("btn-my-access-refresh").click();
  await flush(4);
  const resolveStale412 = myAccessDeferred.shift();
  myAccessDeferred = null;
  await click("btn-reload");
  if (!$("confirm-bar").hidden) await click("btn-confirm-yes");
  await flush(16);
  resolveStale412();
  await flush(12);
  assert($("view-login").hidden, "stale 412 ignored after workspace reset");
  myAccessNextError = null;
  myAccessFixture = null;
  fill($("form-title-input"), "Pending draft from my access");
  const pendingTitle = $("form-title-input").value;
  await openMyAccess();
  myAccessNextError = { status: 401, message: "sign in required" };
  await click("btn-my-access-refresh");
  await flush(12);
  assert(!$("view-login").hidden, "401 refresh signs user out");
  assert(
    $("login-notice").textContent.includes("Draft held"),
    "401 my-access preserves pending draft via failure()",
  );
  myAccessNextError = null;
  await login();
  await flush(24);
  assert.equal(
    $("form-title-input").value,
    pendingTitle,
    "pending draft recovered after my-access 401",
  );
  fill($("form-title-input"), "412 draft hold");
  const pending412 = $("form-title-input").value;
  await openMyAccess();
  myAccessNextError = { status: 412, message: "session changed" };
  await click("btn-my-access-refresh");
  await flush(12);
  assert(!$("view-login").hidden, "412 my-access refresh signs user out");
  assert(
    $("login-notice").textContent.includes("Draft held"),
    "412 my-access routes through failure() with pending draft",
  );
  myAccessNextError = null;
  await login();
  await flush(24);
  assert.equal(
    $("form-title-input").value,
    pending412,
    "pending draft recovered after my-access 412",
  );
  // My sessions: render, confirm flow, revoke POST, stale guards, draft preservation.
  mySessionsFixture = buildMySessionsResponse({ other_active_sessions: 0 });
  await openMyAccess();
  await flush(12);
  assert(
    $("my-sessions-summary").textContent.includes("only this session"),
    "zero other sessions copy",
  );
  assert($("btn-my-sessions-revoke").disabled, "zero other sessions disable revoke");
  mySessionsFixture = buildMySessionsResponse({ other_active_sessions: 2 });
  await click("btn-my-access-refresh");
  await flush(12);
  assert(!$("btn-my-sessions-revoke").disabled, "other sessions re-enable revoke");
  const signOutBefore = mySessionsSignOutRequests.length;
  await click("btn-my-sessions-revoke");
  await flush(8);
  assert.equal(
    mySessionsSignOutRequests.length,
    signOutBefore,
    "revoke opens confirm without POST",
  );
  assert(!$("my-sessions-confirm").hidden, "confirm banner visible");
  assert.equal(
    d.activeElement,
    $("btn-my-sessions-confirm-cancel"),
    "revoke focuses cancel button",
  );
  await click("btn-my-sessions-confirm-cancel");
  await flush(8);
  assert($("my-sessions-confirm").hidden, "cancel hides confirm");
  assert(
    !$("my-access-panel").hidden,
    "cancel keeps my access panel open",
  );
  assert.equal(
    d.activeElement,
    $("btn-my-sessions-revoke"),
    "cancel returns focus to revoke",
  );
  await click("btn-my-sessions-revoke");
  await flush(8);
  $("my-access-heading").dispatchEvent(
    new w.KeyboardEvent("keydown", { key: "Escape", bubbles: true }),
  );
  await flush(8);
  assert($("my-sessions-confirm").hidden, "Escape cancels confirm");
  assert(
    !$("my-access-panel").hidden,
    "Escape on confirm keeps panel open",
  );
  assert.equal(
    d.activeElement,
    $("btn-my-sessions-revoke"),
    "Escape on confirm focuses revoke",
  );
  fill($("form-title-input"), "Sessions draft keep");
  const sessionsDraft = $("form-title-input").value;
  await click("btn-my-sessions-revoke");
  await flush(8);
  await click("btn-my-sessions-confirm-yes");
  await flush(16);
  assert.equal(
    mySessionsSignOutRequests.length,
    signOutBefore + 1,
    "confirm sends one sign-out POST",
  );
  assert.deepEqual(
    mySessionsSignOutRequests[mySessionsSignOutRequests.length - 1].body,
    { confirm: true },
    "sign-out POST body exact",
  );
  assert(
    $("my-sessions-summary").textContent.includes("only this session"),
    "successful revoke shows zero others",
  );
  assert(
    !$("my-sessions-notice").hidden &&
      $("my-sessions-notice").textContent.includes("2 other active sessions"),
    "successful revoke shows exact revoked count notice",
  );
  assert($("btn-my-sessions-revoke").disabled, "revoke disabled after success");
  assert.equal(
    d.activeElement,
    $("my-sessions-heading"),
    "successful revoke focuses sessions heading",
  );
  assert.equal($("form-title-input").value, sessionsDraft, "revoke preserves designer draft");
  mySessionsFixture = buildMySessionsResponse({ other_active_sessions: 1 });
  await click("btn-my-access-refresh");
  await flush(12);
  const priorSummary = $("my-sessions-summary").textContent;
  const signOutAtErr = mySessionsSignOutRequests.length;
  await click("btn-my-sessions-revoke");
  await flush(8);
  mySessionsSignOutNextError = { status: 503, message: "revoke failed" };
  await click("btn-my-sessions-confirm-yes");
  await flush(16);
  assert.equal(
    mySessionsSignOutRequests.length,
    signOutAtErr + 1,
    "503 revoke sends exactly one POST",
  );
  assert(
    !$("my-sessions-error").hidden &&
      $("my-sessions-error").textContent.includes("revoke failed"),
    "503 revoke shows error",
  );
  assert.equal(
    $("my-sessions-summary").textContent,
    priorSummary,
    "503 revoke preserves prior summary",
  );
  assert(!$("btn-my-sessions-revoke").disabled, "503 revoke re-enables controls");
  assert.equal(
    d.activeElement,
    $("btn-my-sessions-revoke"),
    "503 revoke restores focus to revoke button",
  );
  mySessionsSignOutNextError = null;
  // Refresh dismisses open confirmation and disables revoke when new count is 0.
  await click("btn-my-sessions-revoke");
  await flush(8);
  assert(!$("my-sessions-confirm").hidden, "confirm open before refresh");
  mySessionsFixture = buildMySessionsResponse({ other_active_sessions: 0 });
  await click("btn-my-access-refresh");
  await flush(12);
  assert($("my-sessions-confirm").hidden, "refresh dismisses open confirmation");
  assert($("btn-my-sessions-revoke").disabled, "revoke disabled when refresh returns 0");
  const countBeforeZeroConfirm = mySessionsSignOutRequests.length;
  $("btn-my-sessions-confirm-yes").click();
  await flush(8);
  assert.equal(
    mySessionsSignOutRequests.length,
    countBeforeZeroConfirm,
    "cannot send revoke POST after refresh drops count to 0",
  );
  // While a refresh is pending, revoke is disabled so the user cannot confirm with a stale count;
  // once the refresh resolves, revoke re-enables with the refreshed count.
  mySessionsFixture = buildMySessionsResponse({ other_active_sessions: 2 });
  await click("btn-my-access-refresh");
  await flush(12);
  mySessionsDeferred = [];
  mySessionsFixture = buildMySessionsResponse({ other_active_sessions: 3 });
  $("btn-my-access-refresh").click();
  await flush(4);
  assert(!$("my-sessions-status").hidden, "loading indicator shown during refresh");
  assert($("btn-my-sessions-revoke").disabled, "revoke disabled while session refresh is pending");
  const countDuringPendingGet = mySessionsSignOutRequests.length;
  $("btn-my-sessions-revoke").click();
  await flush(4);
  assert($("my-sessions-confirm").hidden, "cannot open confirm while refresh is pending");
  assert.equal(mySessionsSignOutRequests.length, countDuringPendingGet, "no POST while refresh pending");
  const resolveInterleavedGet = mySessionsDeferred.shift();
  mySessionsDeferred = null;
  resolveInterleavedGet();
  await flush(12);
  assert($("my-sessions-status").hidden, "loading indicator cleared after refresh completes");
  assert(!$("btn-my-sessions-revoke").disabled, "revoke re-enabled after refresh completes");
  assert(
    $("my-sessions-summary").textContent.includes("3 other active sessions"),
    "summary updated to refreshed count 3",
  );
  await click("btn-my-sessions-revoke");
  await flush(4);
  assert(
    $("my-sessions-confirm-text").textContent.includes("3 other active sessions"),
    "confirm uses refreshed count 3",
  );
  await click("btn-my-sessions-confirm-yes");
  await flush(12);
  assert(
    $("my-sessions-summary").textContent.includes("only this session"),
    "revoke succeeds after refresh completes",
  );
  // Close + reopen while deferred POST is pending keeps revoke locked (no double POST),
  // and Escape during pending POST never focuses a disabled button.
  mySessionsFixture = buildMySessionsResponse({ other_active_sessions: 2 });
  await click("btn-my-access-refresh");
  await flush(12);
  await click("btn-my-sessions-revoke");
  await flush(4);
  mySessionsSignOutDeferred = [];
  const countBeforePending = mySessionsSignOutRequests.length;
  $("btn-my-sessions-confirm-yes").click();
  await flush(4);
  assert.equal(mySessionsSignOutRequests.length, countBeforePending + 1, "one pending POST sent");
  const resolvePendingRevoke = mySessionsSignOutDeferred.shift();
  mySessionsSignOutDeferred = null;
  $("my-access-panel").dispatchEvent(
    new w.KeyboardEvent("keydown", { key: "Escape", bubbles: true }),
  );
  await flush(4);
  assert($("my-access-panel").hidden, "Escape during pending POST closes panel cleanly");
  assert.equal(
    d.activeElement,
    $("btn-my-access"),
    "Escape during pending POST focuses enabled My access button",
  );
  await openMyAccess();
  await flush(8);
  assert($("btn-my-sessions-revoke").disabled, "reopen keeps revoke disabled while POST pending");
  assert($("btn-my-access-refresh").disabled, "reopen keeps refresh disabled while POST pending");
  $("btn-my-sessions-revoke").click();
  await flush(4);
  assert($("my-sessions-confirm").hidden, "cannot open confirm while POST still pending");
  assert.equal(mySessionsSignOutRequests.length, countBeforePending + 1, "no second POST while pending");
  mySessionsFixture = buildMySessionsResponse({ other_active_sessions: 0 });
  resolvePendingRevoke();
  await flush(16);
  assert(!$("btn-my-access-refresh").disabled, "refresh re-enabled after pending POST settles");
  assert(
    $("my-sessions-summary").textContent.includes("only this session"),
    "reopened panel refreshes cleanly after pending POST settles",
  );
  // Stale deferred POST success and error after panel close are dropped cleanly.
  mySessionsFixture = buildMySessionsResponse({ other_active_sessions: 2 });
  await click("btn-my-access-refresh");
  await flush(12);
  await click("btn-my-sessions-revoke");
  await flush(4);
  mySessionsSignOutDeferred = [];
  $("btn-my-sessions-confirm-yes").click();
  await flush(4);
  const resolveStalePostOk = mySessionsSignOutDeferred.shift();
  mySessionsSignOutDeferred = null;
  await closeMyAccess();
  resolveStalePostOk();
  await flush(12);
  assert($("my-sessions-notice").hidden, "stale POST success after close does not show notice");
  await openMyAccess();
  await flush(12);
  await click("btn-my-sessions-revoke");
  await flush(4);
  mySessionsSignOutDeferred = [];
  mySessionsSignOutNextError = { status: 503, message: "stale close err" };
  $("btn-my-sessions-confirm-yes").click();
  await flush(4);
  const resolveStalePostErr = mySessionsSignOutDeferred.shift();
  mySessionsSignOutDeferred = null;
  await closeMyAccess();
  resolveStalePostErr();
  await flush(12);
  assert($("my-sessions-error").hidden, "stale POST error after close does not show error");
  // While a refresh is pending, revoke stays disabled until the new count arrives.
  mySessionsFixture = buildMySessionsResponse({ other_active_sessions: 1 });
  await openMyAccess();
  await flush(12);
  mySessionsDeferred = [];
  mySessionsFixture = buildMySessionsResponse({ other_active_sessions: 2 });
  $("btn-my-access-refresh").click();
  await flush(4);
  const resolveConfirmDuringRefresh = mySessionsDeferred.shift();
  mySessionsDeferred = null;
  assert($("btn-my-sessions-revoke").disabled, "revoke disabled while refresh pending");
  $("btn-my-sessions-revoke").click();
  await flush(4);
  assert($("my-sessions-confirm").hidden, "confirm cannot open with stale count while refresh pending");
  resolveConfirmDuringRefresh();
  await flush(12);
  assert(!$("btn-my-sessions-revoke").disabled, "revoke re-enabled with new count 2");
  assert(
    $("my-sessions-summary").textContent.includes("2 other active sessions"),
    "summary updated to new count 2",
  );
  // Same-account workspace reload while deferred POST is pending keeps the revoke lock active.
  await click("btn-my-sessions-revoke");
  await flush(4);
  mySessionsSignOutDeferred = [];
  const countBeforeReloadPending = mySessionsSignOutRequests.length;
  $("btn-my-sessions-confirm-yes").click();
  await flush(4);
  const resolveReloadPendingPost = mySessionsSignOutDeferred.shift();
  mySessionsSignOutDeferred = null;
  await click("btn-reload");
  if (!$("confirm-bar").hidden) await click("btn-confirm-yes");
  await flush(16);
  await openMyAccess();
  await flush(8);
  assert(
    $("btn-my-sessions-revoke").disabled && $("btn-my-access-refresh").disabled,
    "same-account workspace reload preserves in-flight revoke lock",
  );
  assert.equal(
    mySessionsSignOutRequests.length,
    countBeforeReloadPending + 1,
    "no second POST allowed after same-account workspace reload",
  );
  mySessionsFixture = buildMySessionsResponse({ other_active_sessions: 0 });
  resolveReloadPendingPost();
  await flush(16);
  assert(!$("btn-my-access-refresh").disabled, "lock clears after owning POST settles");
  // Stale deferred POST success and 401 after account switch with panel reopened for new account.
  mySessionsFixture = buildMySessionsResponse({ other_active_sessions: 2 });
  await click("btn-my-access-refresh");
  await flush(12);
  await click("btn-my-sessions-revoke");
  await flush(4);
  mySessionsSignOutDeferred = [];
  $("btn-my-sessions-confirm-yes").click();
  await flush(4);
  const resolveStaleSwitchPost = mySessionsSignOutDeferred.shift();
  mySessionsSignOutDeferred = null;
  const origUser = form.user;
  await click("btn-logout");
  if (!$("confirm-bar").hidden) await click("btn-confirm-yes");
  await flush(8);
  form.user = "bob";
  await login();
  await flush(12);
  await openMyAccess();
  await flush(12);
  resolveStaleSwitchPost();
  await flush(12);
  assert($("my-sessions-notice").hidden, "stale POST success after account switch ignored with panel open");
  assert($("view-login").hidden, "new account stays signed in after stale POST success");
  // Now test stale POST 401 after account switch with panel reopened for new account.
  await click("btn-my-sessions-revoke");
  await flush(4);
  mySessionsSignOutDeferred = [];
  mySessionsSignOutNextError = { status: 401, message: "stale account 401" };
  $("btn-my-sessions-confirm-yes").click();
  await flush(4);
  const resolveStaleSwitch401 = mySessionsSignOutDeferred.shift();
  mySessionsSignOutDeferred = null;
  await click("btn-logout");
  await flush(8);
  form.user = origUser;
  await login();
  await flush(12);
  fill($("form-title-input"), sessionsDraft);
  await openMyAccess();
  await flush(12);
  resolveStaleSwitch401();
  await flush(12);
  assert($("view-login").hidden, "stale POST 401 after account switch does not sign out new account");
  assert($("my-sessions-error").hidden, "stale POST 401 after account switch does not show error");
  mySessionsDeferred = [];
  mySessionsFixture = {
    ...buildMySessionsResponse({ other_active_sessions: 9 }),
    expires_in_seconds: 42,
  };
  $("btn-my-access-refresh").click();
  await flush(4);
  const resolveStaleSessions200 = mySessionsDeferred.shift();
  mySessionsDeferred = null;
  mySessionsFixture = buildMySessionsResponse({ other_active_sessions: 1 });
  await click("btn-my-access-refresh");
  await flush(12);
  resolveStaleSessions200();
  await flush(12);
  assert(
    !$("my-sessions-summary").textContent.includes("9 other active sessions"),
    "stale sessions 200 ignored after newer refresh",
  );
  mySessionsDeferred = [];
  mySessionsNextError = { status: 401, message: "stale sessions 401" };
  $("btn-my-access-refresh").click();
  await flush(4);
  const resolveSessions401 = mySessionsDeferred.shift();
  mySessionsDeferred = null;
  await closeMyAccess();
  resolveSessions401();
  await flush(12);
  assert($("view-login").hidden, "stale my-sessions 401 ignored after close");
  await openMyAccess();
  await flush(12);
  mySessionsNextError = { status: 401, message: "sign in required" };
  await click("btn-my-access-refresh");
  await flush(12);
  assert(!$("view-login").hidden, "401 my-sessions refresh signs user out");
  assert(
    $("login-notice").textContent.includes("Draft held"),
    "401 my-sessions preserves pending draft via failure()",
  );
  mySessionsNextError = null;
  await login();
  await flush(24);
  assert.equal(
    $("form-title-input").value,
    sessionsDraft,
    "pending draft recovered after my-sessions 401",
  );
  mySessionsFixture = buildMySessionsResponse({ other_active_sessions: 1 });
  await openMyAccess();
  await flush(12);
  mySessionsNextError = { status: 412, message: "session changed" };
  await click("btn-my-access-refresh");
  await flush(12);
  assert(!$("view-login").hidden, "412 my-sessions refresh signs user out");
  mySessionsNextError = null;
  await login();
  await flush(24);
  mySessionsFixture = buildMySessionsResponse({ other_active_sessions: 0 });
  // Escape outside #my-access-panel must NOT close it or steal focus; Escape inside MUST close & return focus.
  await openMyAccess();
  $("form-title-input").focus();
  $("form-title-input").dispatchEvent(
    new w.KeyboardEvent("keydown", { key: "Escape", bubbles: true }),
  );
  await flush(4);
  assert(
    !$("my-access-panel").hidden,
    "Escape outside my-access-panel does not close panel",
  );
  assert.equal(
    d.activeElement,
    $("form-title-input"),
    "Escape outside my-access-panel does not steal focus",
  );
  $("my-access-heading").focus();
  $("my-access-heading").dispatchEvent(
    new w.KeyboardEvent("keydown", { key: "Escape", bubbles: true }),
  );
  await flush(4);
  assert($("my-access-panel").hidden, "Escape inside panel closes my access panel");
  assert.equal(d.activeElement, $("btn-my-access"), "Escape returns focus to toggle");
  assert.equal(
    $("btn-my-access").getAttribute("aria-expanded"),
    "false",
    "Escape collapses my access toggle",
  );
  await openMyAccess();
  await click("btn-my-access");
  assert($("my-access-panel").hidden, "toggle closes my access panel");
  assert.equal(d.activeElement, $("btn-my-access"), "toggle close returns focus");
  await click("tab-records");
  if (!$("confirm-bar").hidden) await click("btn-confirm-yes");
  await flush(16);
  await dataButton("New record");
  const recordInput = d.querySelector(".data-form input.text-input");
  recordInput.value = "Record draft keep";
  recordInput.dispatchEvent(new w.Event("input", { bubbles: true }));
  await openMyAccess();
  assert(
    !$("my-access-panel").hidden,
    "my access available on Records tab with record draft",
  );
  assert.equal(recordInput.value, "Record draft keep", "open preserves record draft");
  await closeMyAccess();
  myAccessNextError = { status: 503, message: "temporary outage" };
  await openMyAccess();
  await flush(12);
  assert.equal(recordInput.value, "Record draft keep", "my-access error preserves record draft");
  myAccessNextError = null;
  // My Access 401 while editing a record holds the record draft and recovers it after same-account sign-in.
  myAccessNextError = { status: 401, message: "sign in required" };
  await click("btn-my-access-refresh");
  await flush(12);
  assert(!$("view-login").hidden, "401 on Records signs out");
  assert(
    $("login-notice").textContent.includes("Draft held"),
    "401 on Records holds record draft in memory",
  );
  myAccessNextError = null;
  await login();
  await flush(24);
  const recoveredRecordInput = d.querySelector(".data-form input.text-input");
  assert(recoveredRecordInput, "record editor reopened after 401 recovery");
  assert.equal(
    recoveredRecordInput.value,
    "Record draft keep",
    "record input value recovered after 401",
  );
  // My Access 412 while editing a record also holds the record draft and rechecks can_write on re-login.
  await openMyAccess();
  myAccessNextError = { status: 412, message: "session changed" };
  await click("btn-my-access-refresh");
  await flush(12);
  assert(!$("view-login").hidden, "412 on Records signs out");
  assert(
    $("login-notice").textContent.includes("Draft held"),
    "412 on Records holds record draft in memory",
  );
  myAccessNextError = null;
  editable = false;
  recordsCanWrite = false;
  await login();
  await flush(24);
  assert(
    !d.querySelector(".data-form"),
    "record draft not restored when can_write became false",
  );
  assert(
    $("workspace-notice").textContent.includes("no longer write records"),
    "user notified when record draft cannot be restored",
  );
  editable = true;
  recordsCanWrite = null;
  await click("btn-reload");
  if (!$("confirm-bar").hidden) await click("btn-confirm-yes");
  await flush(16);
  // Recheck /api/records can_write: even if /api/form says can_write:true, /api/records can_write:false must NOT mount editor.
  await click("tab-records");
  await flush(16);
  await dataButton("New record");
  const revCheckInput = d.querySelector(".data-form input.text-input");
  revCheckInput.value = "Should not mount";
  revCheckInput.dispatchEvent(new w.Event("input", { bubbles: true }));
  await openMyAccess();
  myAccessNextError = { status: 401, message: "sign in required" };
  await click("btn-my-access-refresh");
  await flush(12);
  myAccessNextError = null;
  recordsListCanWriteOverride = false;
  await login();
  await flush(24);
  assert(
    !d.querySelector(".data-form"),
    "record draft not mounted when /api/records returns can_write:false",
  );
  assert(
    $("workspace-notice").textContent.includes("no longer write records"),
    "notice shown when /api/records revokes write access",
  );
  recordsListCanWriteOverride = null;
  // JSON import preview recovery across My Access 401, including a second 401 during regeneration preserving pendingDraft.
  await click("tab-records");
  await flush(16);
  const myAccessJsonFileInput = d.querySelector('input[aria-label="Import package file"]');
  Object.defineProperty(myAccessJsonFileInput, "files", {
    configurable: true,
    value: [{ text: async () => JSON.stringify({ rows: [{ values: ["pkg-row"] }] }) }],
  });
  await dataButton("Preview import");
  await flush(16);
  assert(
    d.querySelector(".transfer-panel").textContent.includes("1"),
    "JSON import preview shown before 401",
  );
  await openMyAccess();
  myAccessNextError = { status: 401, message: "sign in required" };
  await click("btn-my-access-refresh");
  await flush(12);
  assert(
    $("login-notice").textContent.includes("Draft held"),
    "JSON import preview held on My Access 401",
  );
  myAccessNextError = null;
  importNextError = { status: 401, message: "session expired again" };
  $("key-input").value = "a".repeat(64);
  await click("btn-login-submit");
  await flush(24);
  assert(!$("view-login").hidden, "second 401 during JSON import regeneration signs out");
  assert(
    $("login-notice").textContent.includes("Draft held"),
    "second 401 during JSON import regeneration preserves pendingDraft",
  );
  await login();
  await flush(24);
  assert(
    $("workspace-notice").textContent.includes("Import preview regenerated"),
    "JSON import preview regenerated on subsequent login",
  );
  // CSV import preview recovery across My Access 412.
  const myAccessCsvFileInput = d.querySelector('input[aria-label="Import records CSV"]');
  Object.defineProperty(myAccessCsvFileInput, "files", {
    configurable: true,
    value: [{ size: 32, text: async () => "Item\ncsv-keep\n" }],
  });
  await dataButton("Preview CSV import");
  await flush(16);
  await openMyAccess();
  myAccessNextError = { status: 412, message: "session changed" };
  await click("btn-my-access-refresh");
  await flush(12);
  assert(
    $("login-notice").textContent.includes("Draft held"),
    "CSV import preview held on My Access 412",
  );
  myAccessNextError = null;
  csvImportNextError = { status: 412, message: "session changed during csv" };
  $("key-input").value = "a".repeat(64);
  await click("btn-login-submit");
  await flush(24);
  assert(!$("view-login").hidden, "412 during CSV import regeneration signs out");
  assert(
    $("login-notice").textContent.includes("Draft held"),
    "412 during CSV import regeneration preserves pendingDraft",
  );
  await login();
  await flush(24);
  assert(
    $("workspace-notice").textContent.includes("CSV import preview regenerated"),
    "CSV import preview regenerated after 412",
  );
  await click("tab-designer");
  if (!$("confirm-bar").hidden) await click("btn-confirm-yes");
  await flush(16);
  // Role-only drift in UAT (designer -> viewer where editable/is_admin/can_write are all false).
  contextEnv = "UAT";
  editable = false;
  sessionRole = "designer";
  await click("btn-reload");
  await flush(16);
  await openMyAccess();
  myAccessFixture = {
    ...buildMyAccessResponse(),
    role: "viewer",
    access: {
      designer_edit: false,
      designer_history: false,
      record_write: false,
      app_admin_view: false,
      app_admin_manage: false,
    },
  };
  await click("btn-my-access-refresh");
  await flush(12);
  assert(
    !$("my-access-changed").hidden,
    "role-only UAT change (designer -> viewer) triggers drift banner",
  );
  myAccessFixture = null;
  contextEnv = "DEV";
  editable = true;
  await closeMyAccess();
  await click("tab-designer");
  if (!$("confirm-bar").hidden) await click("btn-confirm-yes");
  await flush(12);
  myAccessFixture = null;
  formBoundLayers = null;
  formLayerTitles = { ISV: null, LOC: null, DEV: null, CUS: null };
  await click("btn-reload");
  await click("btn-confirm-yes");
  await flush(16);
  await openMyAccess();
  assert(
    $("my-access-layers-wrap").textContent.includes(
      "not bound to a shared core",
    ),
    "unbound app shows per-layer note",
  );
  await closeMyAccess();
  await click("btn-logout");
  editable = false;
  sessionRole = "viewer";
  await login();
  await openMyAccess();
  assert(
    $("my-access-capabilities").textContent.includes("Not allowed"),
    "unbound viewer shows no designer access",
  );
  await closeMyAccess();
  await click("btn-logout");
  editable = false;
  recordsCanWrite = true;
  form.editor = true;
  await login();
  await openMyAccess();
  assert(
    $("my-access-capabilities").textContent.includes("Allowed"),
    "unbound editor viewer can write records",
  );
  recordsCanWrite = null;
  delete form.editor;
  await closeMyAccess();
  await click("btn-logout");
  editable = false;
  form.is_admin = true;
  sessionRole = "viewer";
  await login();
  await openMyAccess();
  assert(
    $("my-access-capabilities").textContent.includes("Manage members"),
    "DEV app admin can manage members in my access",
  );
  form.is_admin = false;
  await closeMyAccess();
  await click("btn-logout");
  contextEnv = "UAT";
  editable = true;
  sessionRole = "designer";
  await login();
  await openMyAccess();
  assert(
    $("my-access-capabilities").textContent.includes("Read-only history"),
    "UAT designer is read-only",
  );
  assert(
    $("my-access-capabilities").textContent.includes("Not allowed"),
    "UAT designer cannot write records",
  );
  await closeMyAccess();
  await click("btn-logout");
  contextEnv = "DEV";
  editable = true;
  await login();
  await flush(12);

  formBoundLayers = null;
  formLayerTitles = { ISV: null, LOC: null, DEV: null, CUS: null };
  console.log(
    "DOM pass: Designer, form history, catalog settings, choice/reference, compatible field evolution with records, stable field IDs with reorder, bound form layers, field layer history, saved label overrides inventory, inherited label revert draft, core version review, My access read-only session panel, My sessions self-service revoke, Records transfer, CSV import, App Admin, App Admin viewer lifecycle, record sort, record reports, record summary, summary field filter, saved record views",
  );
})().catch((e) => {
  console.error(e);
  process.exitCode = 1;
});
