"use strict";
const $ = (id) => document.getElementById(id);
const text = (id, value) => {
  $(id).textContent = value;
};
const show = (id, visible) => {
  $(id).hidden = !visible;
};
const on = (id, fn) => {
  $(id).onclick = fn;
};
function el(tag, cls = "", value = "") {
  const node = document.createElement(tag);
  node.className = cls;
  node.textContent = value;
  return node;
}
function view(name) {
  for (const id of ["loading", "context-error", "login", "workspace"])
    show("view-" + id, id === name);
  show("masthead-session", name === "workspace");
}
const FIELD_KINDS = [
  "text",
  "number",
  "date",
  "checkbox",
  "choice",
  "reference",
];
const TAB_FOR_MENU = {
  designer: "tab-designer",
  records: "tab-records",
  members: "tab-members",
};
let pendingDraft;
let saved,
  draft,
  latest,
  dirty = false,
  busy = false;
let historyPage = 1,
  historyMore = false,
  historyItems = [],
  historySelected = null,
  historySnapshot = null,
  historyLoadSeq = 0,
  historyScope = "",
  restoreConfirmContext = null;
let coreReviewLoadSeq = 0;
let coreReviewScope = "";
let fieldProvenanceLoadSeq = 0;
let fieldProvenanceScope = "";
let fieldProvenanceReturnFocus = null;
let fieldProvenanceLastData = null;
let fieldProvenanceLastDataScope = "";
let layerOverridesLoadSeq = 0;
let layerOverridesScope = "";
let layerOverridesLastData = null;
let myAccessLoadSeq = 0;
let myAccessReturnFocus = null;
let myAccessBaseline = null;
let mySessionsLoadSeq = 0;
let mySessionsRevokeSeq = 0;
let mySessionsRevokeScope = "";
let mySessionsLastData = null;
let mySessionsLoading = false;
let mySessionsRevoking = false;
let historyAccessKnown = null;
let draftInheritLabels = new Set();
let coreReviewCatalog = null;
let coreReviewSelectedVersion = null;
let coreReviewImpact = null;
let coreReviewAssessment = null;
let coreReviewAssessmentBasis = null;
let coreReviewStale = false;
const CORE_REVIEW_OPERATOR_NOTE =
  "Ask the local operator to run core-change-preview for this app and target version, then run core-change-apply with the preview token.";
let catalogSaved,
  catalogDraft,
  catalogDirty = false;
let appRecordsTotal = 0,
  appRecordsScope = "",
  appRecordsLoadSeq = 0;
const DESIGNER_LOCK_NOTE_LEGACY =
  "This app has records. You can rename fields, make required fields optional, add choice options at the end and add optional fields at the end.";
const DESIGNER_LOCK_NOTE_ID_AWARE =
  "This app has records. You can rename and reorder fields, make required fields optional, add choice options at the end, and add optional fields anywhere.";
const DESIGNER_LAYERS = ["ISV", "LOC", "DEV", "CUS"];
let designerLayer = null;
let layerBaseline = null;
let importPreview = null;
let csvImportPreview = null;
let issuedMemberKey = null;
const formData = ({ revision, title, fields }) => ({
  revision,
  title,
  fields: fields.map(fieldShape),
});
const catalogData = ({ revision, name, description, menu }) => ({
  revision,
  name,
  description,
  menu: menu.map((m) => ({ id: m.id, label: m.label })),
});
function fieldShape(f) {
  const out = {
    label: f.label,
    kind: f.kind,
    required: f.required,
  };
  if (f.id) out.id = f.id;
  if (f.kind === "choice") out.options = [...(f.options || [])];
  return out;
}
function formIsBound(data = saved) {
  return !!(data?.layers?.core);
}
function canShowCoreReview() {
  return !!(
    formIsBound() &&
    saved?.editable &&
    designerLayer === "DEV" &&
    appContext?.env === "DEV"
  );
}
function coreReviewScopeKey() {
  if (!saved?.layers) return "";
  return [
    saved.user,
    saved.app,
    saved.revision,
    saved.layers.core,
    saved.layers.version,
  ].join("/");
}
function resetCoreReview() {
  coreReviewLoadSeq++;
  coreReviewScope = "";
  coreReviewCatalog = null;
  coreReviewSelectedVersion = null;
  coreReviewImpact = null;
  coreReviewAssessment = null;
  coreReviewAssessmentBasis = null;
  coreReviewStale = false;
  $("core-review-version").replaceChildren();
  show("core-review-results", false);
  show("core-review-stale", false);
  show("core-review-outcome", false);
  show("core-review-blockers-wrap", false);
  show("core-review-layers-wrap", false);
  $("core-review-blockers").replaceChildren();
  $("core-review-layers").replaceChildren();
  text("core-review-outcome", "");
  show("core-review-impact", false);
  $("core-review-impact-sections").replaceChildren();
  $("core-review-impact-meta").replaceChildren();
  alertBox("core-review-error", "");
  text("core-review-meta", "");
  show("core-review-panel", false);
}
function renderCoreReviewVisibility() {
  const visible = canShowCoreReview();
  show("core-review-panel", visible);
  if (visible) text("core-review-operator", CORE_REVIEW_OPERATOR_NOTE);
}
function coreReviewFieldLabel(field) {
  if (!field || typeof field !== "object") return "Field";
  const parts = [];
  if (field.label) parts.push(String(field.label));
  if (field.id) parts.push("(" + String(field.id) + ")");
  if (field.kind) parts.push("· " + String(field.kind));
  return parts.length ? parts.join(" ") : "Field";
}
function coreReviewFieldRef(finding) {
  const label = finding?.label ? String(finding.label) : "";
  const id = finding?.field ? String(finding.field) : "";
  if (label && id) return label + " (" + id + ")";
  return label || id || "a field";
}
function coreReviewBlockerExplanation(finding) {
  const ref = coreReviewFieldRef(finding);
  const option = finding?.option ? String(finding.option) : "";
  const records =
    finding?.records != null ? Number(finding.records) : null;
  const views = finding?.views != null ? Number(finding.views) : null;
  const layer = finding?.layer ? String(finding.layer) : "";
  switch (finding?.code) {
    case "removed_field_has_values":
      return (
        "Records store values in removed field " +
        ref +
        (records != null ? " (" + records + " record(s))" : "")
      );
    case "removed_field_in_view":
      return (
        "A saved view uses removed field " +
        ref +
        (views != null ? " (" + views + " view(s))" : "")
      );
    case "type_changed":
      return "A core change cannot alter the type of field " + ref;
    case "removed_option_stored": {
      const optPart = option ? ' option "' + option + '"' : " a removed option";
      return (
        "Records store" +
        optPart +
        " in field " +
        ref +
        (records != null ? " (" + records + " record(s))" : "")
      );
    }
    case "removed_option_in_view": {
      const optPart = option ? ' option "' + option + '"' : " a removed option";
      return (
        "A saved view uses" +
        optPart +
        " in field " +
        ref +
        (views != null ? " (" + views + " view(s))" : "")
      );
    }
    case "required_missing":
      return (
        "Records lack a value for required field " +
        ref +
        (records != null ? " (" + records + " record(s))" : "")
      );
    case "layer_conflict":
      return (
        (layer ? layer + " layer: " : "Layer conflict: ") +
        (finding?.message ? String(finding.message) : "composition failed") +
        (finding?.field || finding?.label ? " — " + ref : "")
      );
    default:
      return finding?.message ? String(finding.message) : "Blocked";
  }
}
function coreReviewBlockerRemedy(finding) {
  const ref = coreReviewFieldRef(finding);
  const option = finding?.option ? String(finding.option) : "";
  const records =
    finding?.records != null ? Number(finding.records) : null;
  const views = finding?.views != null ? Number(finding.views) : null;
  const layer = finding?.layer ? String(finding.layer) : "local";
  switch (finding?.code) {
    case "removed_field_has_values":
      return records != null
        ? "Clear or migrate the values in " +
            records +
            " record(s), or keep the current version"
        : "Clear or migrate stored values, or keep the current version";
    case "removed_field_in_view":
      return views != null
        ? "Update or delete " +
            views +
            " saved view(s) that use " +
            ref
        : "Update or delete saved views that use " + ref;
    case "type_changed":
      return "Not supported by a core change";
    case "removed_option_stored":
      return records != null
        ? "Clear or migrate " +
            records +
            " record(s) storing" +
            (option ? ' "' + option + '"' : " the option") +
            ", or keep the current version"
        : "Clear stored option values, or keep the current version";
    case "removed_option_in_view":
      return views != null
        ? "Update or delete " +
            views +
            " saved view(s) that filter" +
            (option ? ' "' + option + '"' : " the option")
        : "Update saved views that use the option";
    case "required_missing":
      return records != null
        ? "Fill the field in " + records + " record(s)"
        : "Fill the field in affected records";
    case "layer_conflict":
      return (
        "Adjust the " +
        layer +
        " layer" +
        (finding?.field || finding?.label ? " for " + ref : "") +
        (finding?.message ? ": " + String(finding.message) : "")
      );
    default:
      return "Resolve this issue before the operator can apply the version change";
  }
}
function coreReviewRefreshStaleState() {
  if (!coreReviewAssessment || !coreReviewAssessmentBasis) {
    coreReviewStale = false;
    return;
  }
  const revision = saved?.revision;
  const current = coreReviewCatalog?.current_version;
  coreReviewStale =
    (revision != null &&
      coreReviewAssessmentBasis.app_revision != null &&
      revision !== coreReviewAssessmentBasis.app_revision) ||
    (current != null &&
      coreReviewAssessmentBasis.current_version != null &&
      current !== coreReviewAssessmentBasis.current_version);
}
function renderCoreReviewAssessment() {
  const assessment = coreReviewAssessment;
  const staleEl = $("core-review-stale");
  const outcomeEl = $("core-review-outcome");
  const blockersWrap = $("core-review-blockers-wrap");
  const blockersList = $("core-review-blockers");
  const layersWrap = $("core-review-layers-wrap");
  const layersList = $("core-review-layers");
  blockersList.replaceChildren();
  layersList.replaceChildren();
  show("core-review-stale", coreReviewStale && !!assessment);
  if (!assessment || coreReviewStale) {
    outcomeEl.hidden = true;
    outcomeEl.className = "core-review-outcome banner";
    text("core-review-outcome", "");
    show("core-review-blockers-wrap", false);
    show("core-review-layers-wrap", false);
    return;
  }
  const target = assessment.version;
  const outcome = assessment.outcome;
  if (outcome === "safe") {
    outcomeEl.hidden = false;
    outcomeEl.className = "core-review-outcome banner banner-success";
    text(
      "core-review-outcome",
      "Safe: the operator can apply version " +
        target +
        " to this app.",
    );
  } else if (outcome === "blocked") {
    const count = Array.isArray(assessment.blockers)
      ? assessment.blockers.length
      : 0;
    outcomeEl.hidden = false;
    outcomeEl.className = "core-review-outcome banner banner-error";
    text(
      "core-review-outcome",
      "Blocked: " +
        count +
        " issue(s) must be resolved before the operator can apply version " +
        target +
        ".",
    );
  } else {
    outcomeEl.hidden = true;
    outcomeEl.className = "core-review-outcome banner";
    text("core-review-outcome", "");
  }
  const blockers = assessment.blockers ?? [];
  if (blockers.length) {
    show("core-review-blockers-wrap", true);
    for (const finding of blockers) {
      const item = el("li", "core-review-blocker-item");
      const explain = el("p", "core-review-blocker-explain", "");
      explain.textContent = coreReviewBlockerExplanation(finding);
      const remedy = el("p", "core-review-blocker-remedy", "");
      remedy.textContent = coreReviewBlockerRemedy(finding);
      item.append(explain, remedy);
      blockersList.append(item);
    }
  } else show("core-review-blockers-wrap", false);
  const layers = assessment.layers ?? [];
  if (layers.length) {
    show("core-review-layers-wrap", true);
    for (const row of layers) {
      const item = el("li", "core-review-layer-item");
      const head = el("p", "core-review-layer-head", "");
      const layerName = row?.layer ? String(row.layer) : "Layer";
      const fields = row?.fields != null ? Number(row.fields) : 0;
      const patches = row?.patches != null ? Number(row.patches) : 0;
      let headText =
        layerName +
        " — kept · " +
        fields +
        " field(s) · " +
        patches +
        " patch(es)";
      if (row?.conflict) headText += " · conflict";
      head.textContent = headText;
      item.append(head);
      const touched = Array.isArray(row?.touched) ? row.touched : [];
      if (touched.length) {
        const touchedEl = el("p", "core-review-layer-touched", "");
        touchedEl.textContent =
          "Touched: " + touched.map(String).join(", ");
        item.append(touchedEl);
      }
      layersList.append(item);
    }
  } else show("core-review-layers-wrap", false);
}
function renderCoreReviewResults() {
  coreReviewRefreshStaleState();
  renderCoreReviewAssessment();
  const hasAssessment = !!coreReviewAssessment;
  const showImpact = !!coreReviewImpact && !coreReviewStale;
  if (hasAssessment || showImpact) {
    show("core-review-results", true);
    renderCoreReviewImpact(showImpact ? coreReviewImpact : null);
  } else {
    renderCoreReviewImpact(null);
    show("core-review-results", false);
  }
}
function appendCoreReviewBlock(container, title, lines) {
  if (!lines.length) return;
  const block = el("div", "core-review-impact-block");
  block.append(el("h4", "", title));
  const list = el("ul");
  for (const line of lines) list.append(el("li", "", line));
  block.append(list);
  container.append(block);
}
function renderCoreReviewImpact(impact) {
  const panel = $("core-review-impact");
  const meta = $("core-review-impact-meta");
  const sections = $("core-review-impact-sections");
  meta.replaceChildren();
  sections.replaceChildren();
  if (!impact) {
    show("core-review-impact", false);
    return;
  }
  const addPair = (label, value) => {
    meta.append(el("dt", "", label), el("dd", "", String(value)));
  };
  addPair("Target app", impact.app ?? saved?.app ?? "—");
  addPair("From version", impact.from_version ?? "—");
  addPair("To version", impact.to_version ?? "—");
  addPair("App revision", impact.app_revision ?? "—");
  addPair("Records", impact.records ?? "—");
  if (impact.title != null) {
    const previous = impact.previous_title;
    addPair("Effective title", previous != null && previous !== impact.title
      ? previous + " → " + impact.title
      : impact.title);
  }
  appendCoreReviewBlock(
    sections,
    "Fields added",
    (impact.added ?? []).map(coreReviewFieldLabel),
  );
  appendCoreReviewBlock(
    sections,
    "Fields removed",
    (impact.removed ?? []).map(coreReviewFieldLabel),
  );
  appendCoreReviewBlock(
    sections,
    "Labels relabelled",
    (impact.relabelled ?? []).map((row) => {
      const id = row?.id ? String(row.id) + ": " : "";
      return (
        id +
        String(row?.from ?? "—") +
        " → " +
        String(row?.to ?? "—")
      );
    }),
  );
  appendCoreReviewBlock(
    sections,
    "Choice options added",
    (impact.options_added ?? []).map((row) => {
      const id = row?.id ? String(row.id) : "field";
      const opts = Array.isArray(row?.options)
        ? row.options.map(String).join(", ")
        : "—";
      return id + ": " + opts;
    }),
  );
  appendCoreReviewBlock(
    sections,
    "Choice options removed",
    (impact.options_removed ?? []).map((row) => {
      const id = row?.id ? String(row.id) : "field";
      const opts = Array.isArray(row?.options)
        ? row.options.map(String).join(", ")
        : "—";
      return id + ": " + opts;
    }),
  );
  appendCoreReviewBlock(
    sections,
    "Required fields",
    (impact.required_changed ?? []).map(({ id, to }) =>
      String(id) + (to ? ": Now required" : ": Now optional"),
    ),
  );
  show("core-review-impact", true);
}
function renderCoreReviewVersionOptions() {
  const select = $("core-review-version");
  const selected = coreReviewSelectedVersion;
  select.replaceChildren();
  const placeholder = el("option", "", "Select a version to preview");
  placeholder.value = "";
  select.append(placeholder);
  const catalog = coreReviewCatalog;
  if (!catalog?.versions?.length) return;
  const current = catalog.current_version;
  const versions = [...catalog.versions]
    .filter((v) => Number.isFinite(v))
    .sort((a, b) => a - b);
  for (const version of versions) {
    const opt = el("option", "", "");
    opt.value = String(version);
    let label = "Version " + version;
    if (version === current) {
      label += " (current)";
      opt.disabled = true;
    } else if (version > current) label += " (upgrade)";
    else label += " (rollback)";
    opt.textContent = label;
    select.append(opt);
  }
  if (
    selected != null &&
    versions.includes(selected) &&
    selected !== current
  )
    select.value = String(selected);
  else select.value = "";
}
function renderCoreReviewMeta() {
  const catalog = coreReviewCatalog;
  if (!catalog) {
    text("core-review-meta", "");
    return;
  }
  const count = Array.isArray(catalog.versions) ? catalog.versions.length : 0;
  text(
    "core-review-meta",
    "Core " +
      catalog.core +
      " · this app is on version " +
      catalog.current_version +
      ". " +
      count +
      " version(s) installed on this instance.",
  );
}
async function loadCoreReviewImpact(version, seq) {
  const scope = coreReviewScopeKey();
  alertBox("core-review-error", "");
  show("core-review-results", false);
  try {
    const result = await request("core-review", { version });
    if (seq !== coreReviewLoadSeq || scope !== coreReviewScopeKey()) return;
    coreReviewAssessment = result.assessment ?? null;
    coreReviewImpact = result.impact ?? null;
    coreReviewStale = false;
    if (coreReviewAssessment) {
      coreReviewAssessmentBasis = {
        app_revision: coreReviewAssessment.app_revision,
        current_version:
          result.current_version ?? coreReviewCatalog?.current_version ?? null,
      };
    } else coreReviewAssessmentBasis = null;
    if (!coreReviewAssessment && !coreReviewImpact) {
      alertBox(
        "core-review-error",
        "No assessment was returned for that version.",
      );
      coreReviewImpact = null;
      renderCoreReviewResults();
      return;
    }
    renderCoreReviewResults();
  } catch (e) {
    if (seq !== coreReviewLoadSeq || scope !== coreReviewScopeKey()) return;
    coreReviewImpact = null;
    coreReviewAssessment = null;
    coreReviewAssessmentBasis = null;
    if ([401, 412].includes(e.status)) failure(e);
    else {
      renderCoreReviewResults();
      alertBox(
        "core-review-error",
        e.message || "Could not load the change preview for that version.",
      );
    }
  }
}
async function loadCoreReviewCatalog(options = {}) {
  if (!canShowCoreReview()) {
    resetCoreReview();
    return;
  }
  const reimpact = options.reimpact !== false;
  renderCoreReviewVisibility();
  const seq = ++coreReviewLoadSeq;
  const scope = coreReviewScopeKey();
  alertBox("core-review-error", "");
  try {
    const result = await request("core-review", {});
    if (seq !== coreReviewLoadSeq || scope !== coreReviewScopeKey()) return;
    coreReviewScope = scope;
    coreReviewCatalog = result;
    renderCoreReviewMeta();
    renderCoreReviewVersionOptions();
    const current = result.current_version ?? 0;
    const versionStillValid =
      coreReviewSelectedVersion != null &&
      Array.isArray(result.versions) &&
      result.versions.includes(coreReviewSelectedVersion) &&
      coreReviewSelectedVersion !== current;
    if (versionStillValid && reimpact)
      await loadCoreReviewImpact(coreReviewSelectedVersion, seq);
    else if (versionStillValid && coreReviewAssessment) {
      coreReviewRefreshStaleState();
      renderCoreReviewResults();
    } else {
      coreReviewSelectedVersion = null;
      coreReviewAssessment = null;
      coreReviewAssessmentBasis = null;
      coreReviewImpact = null;
      renderCoreReviewResults();
    }
  } catch (e) {
    if (seq !== coreReviewLoadSeq) return;
    coreReviewCatalog = null;
    renderCoreReviewVersionOptions();
    if (e.status === 403) {
      resetCoreReview();
      return;
    }
    if ([401, 412].includes(e.status)) failure(e);
    else {
      renderCoreReviewMeta();
      alertBox(
        "core-review-error",
        e.message || "Could not load installed core versions.",
      );
    }
  }
}
function layerRank(name) {
  const rank = DESIGNER_LAYERS.indexOf(name);
  return rank < 0 ? DESIGNER_LAYERS.length : rank;
}
function defaultDesignerLayer(layers) {
  const editable = layers?.editable ?? [];
  for (let i = DESIGNER_LAYERS.length - 1; i >= 0; i--) {
    if (editable.includes(DESIGNER_LAYERS[i])) return DESIGNER_LAYERS[i];
  }
  return "DEV";
}
function formApiPath(layer) {
  return layer ? "form?" + new URLSearchParams({ layer }) : "form";
}
function canEditDesignerLayer() {
  if (!saved?.editable) return false;
  if (!formIsBound()) return true;
  return !!(designerLayer && saved.layers.editable?.includes(designerLayer));
}
function designerFormRequestPath() {
  return formIsBound() ? formApiPath(designerLayer) : "form";
}
function fieldLayerOwner(field) {
  if (!formIsBound() || !field?.id) return designerLayer || "DEV";
  return saved.layers.owners[field.id] || "DEV";
}
function fieldInLayerSavedView(field) {
  if (!field?.id || !layerBaseline) return false;
  return layerBaseline.fields.some((f) => f.id === field.id);
}
function savedFieldLabel(field) {
  if (!field?.id || !layerBaseline) return "";
  return layerBaseline.fields.find((f) => f.id === field.id)?.label ?? "";
}
function refreshFieldProvenanceDirtyNote() {
  const note = $("field-provenance-dirty-note");
  if (!note || !fieldProvenanceScope || !$("field-provenance-banner").textContent)
    return;
  text(note.id, dirty ? "Your unsaved changes are not included." : "");
  show(note.id, dirty);
}
function refreshFieldProvenancePanel(fieldId = null) {
  if (
    !$("field-provenance-panel").hidden &&
    fieldProvenanceLastData &&
    fieldProvenanceScope &&
    fieldProvenanceLastDataScope === fieldProvenanceScope &&
    (!fieldId || fieldProvenanceLastData.field?.id === fieldId)
  )
    renderFieldProvenance(fieldProvenanceLastData);
}
function fieldProvenanceScopeKey(fieldId) {
  if (!saved?.layers || !designerLayer || !fieldId) return "";
  return [
    saved.user,
    saved.app,
    saved.revision,
    designerLayer,
    fieldId,
  ].join("/");
}
function resetFieldProvenance() {
  fieldProvenanceLoadSeq++;
  fieldProvenanceScope = "";
  fieldProvenanceReturnFocus = null;
  fieldProvenanceLastData = null;
  fieldProvenanceLastDataScope = "";
  show("field-provenance-panel", false);
  $("field-provenance-content").replaceChildren();
  alertBox("field-provenance-error", "");
  text("field-provenance-status", "");
  text("field-provenance-banner", "");
  text("field-provenance-dirty-note", "");
}
function layerOverridesScopeKey() {
  if (!saved?.layers || !designerLayer) return "";
  return [
    saved.user,
    saved.app,
    saved.revision,
    designerLayer,
  ].join("/");
}
function myAccessScopeKey() {
  return saved ? saved.user + "/" + saved.app : "";
}
function myAccessPanelOpen() {
  return !$("my-access-panel").hidden;
}
function resetMySessionsUi(nextScope = "") {
  mySessionsLoadSeq++;
  const keepRevoke =
    mySessionsRevoking && !!nextScope && nextScope === mySessionsRevokeScope;
  if (!keepRevoke) {
    mySessionsRevokeSeq++;
    mySessionsRevoking = false;
    mySessionsRevokeScope = "";
  }
  mySessionsLastData = null;
  mySessionsLoading = false;
  show("my-sessions-confirm", false);
  show("my-sessions-notice", false);
  alertBox("my-sessions-error", "");
  text("my-sessions-status", "");
  show("my-sessions-status", false);
  text("my-sessions-confirm-text", "");
  $("my-sessions-summary").replaceChildren();
  syncMySessionsControls();
}
function mySessionsStale(seq, scope) {
  return (
    seq !== mySessionsLoadSeq ||
    !saved ||
    myAccessScopeKey() !== scope ||
    !myAccessPanelOpen()
  );
}
function formatUtcFromUnix(seconds) {
  return new Date(Number(seconds) * 1000).toUTCString();
}
function formatExpiresInRemaining(seconds) {
  const total = Math.max(0, Math.floor(Number(seconds) || 0));
  if (total < 60) {
    const n = total;
    return n + (n === 1 ? " second" : " seconds") + " remaining";
  }
  const minutes = Math.floor(total / 60);
  if (minutes < 60) {
    return minutes + (minutes === 1 ? " minute" : " minutes") + " remaining";
  }
  const hours = Math.floor(minutes / 60);
  const remMin = minutes % 60;
  if (remMin === 0)
    return hours + (hours === 1 ? " hour" : " hours") + " remaining";
  return (
    hours +
    (hours === 1 ? " hour" : " hours") +
    " " +
    remMin +
    (remMin === 1 ? " minute" : " minutes") +
    " remaining"
  );
}
function mySessionsExpiryText(data) {
  const at = formatUtcFromUnix(data.expires_at);
  const remaining = formatExpiresInRemaining(data.expires_in_seconds);
  return at + " (" + remaining + ")";
}
function mySessionsOtherLabel(count) {
  const n = Math.max(0, Math.floor(Number(count) || 0));
  if (n === 0) return "0 (only this session)";
  if (n === 1) return "1 other active session";
  return n + " other active sessions";
}
function mySessionsConfirmMessage(count) {
  const n = Math.max(0, Math.floor(Number(count) || 0));
  if (n === 1)
    return "Sign out 1 other active session? It will need to sign in again.";
  return (
    "Sign out " +
    n +
    " other active sessions? They will need to sign in again."
  );
}
function syncMySessionsControls() {
  const confirmOpen = !$("my-sessions-confirm").hidden;
  const canRevoke =
    mySessionsLastData &&
    mySessionsLastData.other_active_sessions > 0 &&
    !mySessionsLoading &&
    !mySessionsRevoking &&
    !confirmOpen;
  $("btn-my-sessions-revoke").disabled = !canRevoke;
  if (mySessionsRevoking) {
    $("btn-my-access-refresh").disabled = true;
    $("btn-my-sessions-confirm-yes").disabled = true;
    $("btn-my-sessions-confirm-cancel").disabled = true;
    $("btn-my-sessions-revoke").disabled = true;
  } else {
    $("btn-my-access-refresh").disabled = false;
    $("btn-my-sessions-confirm-yes").disabled = false;
    $("btn-my-sessions-confirm-cancel").disabled = false;
  }
}
function renderMySessions(data) {
  mySessionsLastData = data;
  const confirmEl = $("my-sessions-confirm");
  const focusWasInConfirm =
    !confirmEl.hidden && confirmEl.contains(document.activeElement);
  show("my-sessions-confirm", false);
  text("my-sessions-confirm-text", "");
  const summary = $("my-sessions-summary");
  summary.replaceChildren(
    myAccessSummaryRow("Current session expires", mySessionsExpiryText(data)),
    myAccessSummaryRow(
      "Other active sessions",
      mySessionsOtherLabel(data.other_active_sessions),
    ),
  );
  syncMySessionsControls();
  if (focusWasInConfirm) {
    if (!$("btn-my-sessions-revoke").disabled)
      $("btn-my-sessions-revoke").focus();
    else $("my-sessions-heading").focus();
  }
}
function mySessionsRevokedNotice(revoked) {
  const n = Math.max(0, Math.floor(Number(revoked) || 0));
  if (n === 0)
    return "No other active sessions were found. Your current session remains active.";
  if (n === 1)
    return "Signed out 1 other active session. Your current session remains active.";
  return (
    "Signed out " +
    n +
    " other active sessions. Your current session remains active."
  );
}
function hideMySessionsConfirm(restoreFocus = false) {
  show("my-sessions-confirm", false);
  text("my-sessions-confirm-text", "");
  syncMySessionsControls();
  if (restoreFocus) {
    if (!$("btn-my-sessions-revoke").disabled)
      $("btn-my-sessions-revoke").focus();
    else $("my-sessions-heading").focus();
  }
}
function cancelMySessionsConfirm() {
  if (mySessionsRevoking || $("my-sessions-confirm").hidden) return;
  hideMySessionsConfirm(true);
}
function openMySessionsConfirm() {
  if (
    mySessionsLoading ||
    mySessionsRevoking ||
    !mySessionsLastData ||
    mySessionsLastData.other_active_sessions <= 0
  )
    return;
  text(
    "my-sessions-confirm-text",
    mySessionsConfirmMessage(mySessionsLastData.other_active_sessions),
  );
  show("my-sessions-notice", false);
  show("my-sessions-confirm", true);
  syncMySessionsControls();
  $("btn-my-sessions-confirm-cancel").focus();
}
async function loadMySessions() {
  if (!saved || mySessionsRevoking) return;
  const scope = myAccessScopeKey();
  const seq = ++mySessionsLoadSeq;
  mySessionsLoading = true;
  hideMySessionsConfirm(false);
  alertBox("my-sessions-error", "");
  show("my-sessions-notice", false);
  text("my-sessions-status", "Loading active sessions…");
  show("my-sessions-status", true);
  syncMySessionsControls();
  try {
    const data = await request("my-sessions");
    if (seq === mySessionsLoadSeq) mySessionsLoading = false;
    if (mySessionsStale(seq, scope) || mySessionsRevoking) {
      syncMySessionsControls();
      return;
    }
    text("my-sessions-status", "");
    show("my-sessions-status", false);
    renderMySessions(data);
  } catch (e) {
    if (seq === mySessionsLoadSeq) mySessionsLoading = false;
    if (mySessionsStale(seq, scope) || mySessionsRevoking) {
      syncMySessionsControls();
      return;
    }
    text("my-sessions-status", "");
    show("my-sessions-status", false);
    if ([401, 412].includes(e.status)) return failure(e);
    alertBox(
      "my-sessions-error",
      e.message || "Could not load active sessions.",
    );
    syncMySessionsControls();
  }
}
async function revokeOtherSessions() {
  if (
    !saved ||
    mySessionsLoading ||
    mySessionsRevoking ||
    !mySessionsLastData ||
    !(mySessionsLastData.other_active_sessions > 0) ||
    $("my-sessions-confirm").hidden
  )
    return;
  const scope = myAccessScopeKey();
  const seq = ++mySessionsLoadSeq;
  const revokeSeq = ++mySessionsRevokeSeq;
  mySessionsRevoking = true;
  mySessionsRevokeScope = scope;
  alertBox("my-sessions-error", "");
  show("my-sessions-notice", false);
  text("my-sessions-status", "Signing out other sessions…");
  show("my-sessions-status", true);
  syncMySessionsControls();
  try {
    const data = await request("my-sessions/sign-out-others", { confirm: true });
    if (revokeSeq !== mySessionsRevokeSeq) return;
    mySessionsRevoking = false;
    mySessionsRevokeScope = "";
    if (mySessionsStale(seq, scope)) {
      syncMySessionsControls();
      if (saved && myAccessScopeKey() === scope && myAccessPanelOpen()) {
        text("my-sessions-status", "");
        show("my-sessions-status", false);
        void loadMySessions();
      }
      return;
    }
    text("my-sessions-status", "");
    show("my-sessions-status", false);
    show("my-sessions-confirm", false);
    text("my-sessions-confirm-text", "");
    renderMySessions({
      expires_at: data.expires_at,
      expires_in_seconds: data.expires_in_seconds,
      other_active_sessions: data.other_active_sessions,
    });
    text("my-sessions-notice", mySessionsRevokedNotice(data.revoked));
    show("my-sessions-notice", true);
    syncMySessionsControls();
    $("my-sessions-heading").focus();
  } catch (e) {
    if (revokeSeq !== mySessionsRevokeSeq) return;
    mySessionsRevoking = false;
    mySessionsRevokeScope = "";
    if (mySessionsStale(seq, scope)) {
      syncMySessionsControls();
      if (saved && myAccessScopeKey() === scope && myAccessPanelOpen()) {
        text("my-sessions-status", "");
        show("my-sessions-status", false);
        void loadMySessions();
      }
      return;
    }
    text("my-sessions-status", "");
    show("my-sessions-status", false);
    if ([401, 412].includes(e.status)) {
      syncMySessionsControls();
      return failure(e);
    }
    hideMySessionsConfirm(false);
    alertBox(
      "my-sessions-error",
      e.message || "Could not sign out other sessions.",
    );
    syncMySessionsControls();
    if (!$("btn-my-sessions-revoke").disabled)
      $("btn-my-sessions-revoke").focus();
    else $("btn-my-access-refresh").focus();
  }
}
function resetMyAccess(nextScope = "") {
  myAccessLoadSeq++;
  myAccessReturnFocus = null;
  myAccessBaseline = null;
  resetMySessionsUi(nextScope);
  show("my-access-panel", false);
  $("btn-my-access").setAttribute("aria-expanded", "false");
  alertBox("my-access-error", "");
  text("my-access-status", "");
  show("my-access-status", false);
  show("my-access-changed", false);
  text("my-access-changed-text", "");
  $("my-access-summary").replaceChildren();
  $("my-access-capabilities").replaceChildren();
  $("my-access-layers-wrap").replaceChildren();
}
function myAccessLayerReasonText(reason) {
  switch (reason) {
    case "operator_only":
      return "Operator CLI only";
    case "designer_dev":
      return "Default for DEV designer";
    case "granted":
      return "Granted";
    case "no_grant":
      return "No layer grant";
    case "read_only_env":
      return "Read-only environment";
    case "not_designer":
      return "Designer role required";
    default:
      return reason ? String(reason) : "—";
  }
}
function myAccessRoleLabel(data) {
  if (data.app_admin) return "App Admin";
  if (data.role === "designer") return "Designer";
  if (data.editor) return "Data editor (viewer)";
  return "Viewer";
}
function myAccessEditableLayers(data) {
  if (!data?.layered || !Array.isArray(data.layers)) return [];
  return data.layers
    .filter((layer) => layer.editable)
    .map((layer) => layer.layer)
    .sort();
}
function savedMyAccessEditableLayers() {
  if (!formIsBound()) return [];
  return [...(saved.layers.editable || [])].sort();
}
function myAccessDriftDetected(data) {
  if (!saved) return false;
  const access = data.access || {};
  if (!!saved.editable !== !!access.designer_edit) return true;
  if (!!saved.is_admin !== !!data.app_admin) return true;
  if (!!saved.can_write !== !!access.record_write) return true;
  if (
    saved.layers?.history !== undefined &&
    !!saved.layers.history !== !!access.designer_history
  )
    return true;
  if (
    historyAccessKnown !== null &&
    historyAccessKnown !== !!access.designer_history
  )
    return true;
  if (!!formIsBound() !== !!data.layered) return true;
  if (data.layered && formIsBound()) {
    const current = savedMyAccessEditableLayers();
    const next = myAccessEditableLayers(data);
    if (
      current.length !== next.length ||
      current.some((layer, index) => layer !== next[index])
    )
      return true;
  }
  if (myAccessBaseline) {
    const baseAccess = myAccessBaseline.access || {};
    if (myAccessBaseline.role !== data.role) return true;
    if (!!myAccessBaseline.editor !== !!data.editor) return true;
    if (!!myAccessBaseline.app_admin !== !!data.app_admin) return true;
    if (!!baseAccess.designer_edit !== !!access.designer_edit) return true;
    if (!!baseAccess.designer_history !== !!access.designer_history)
      return true;
    if (!!baseAccess.record_write !== !!access.record_write) return true;
    if (!!baseAccess.app_admin_view !== !!access.app_admin_view) return true;
    if (!!baseAccess.app_admin_manage !== !!access.app_admin_manage)
      return true;
    if (!!myAccessBaseline.layered !== !!data.layered) return true;
    const baseLayers = myAccessEditableLayers(myAccessBaseline);
    const nextLayers = myAccessEditableLayers(data);
    if (
      baseLayers.length !== nextLayers.length ||
      baseLayers.some((layer, index) => layer !== nextLayers[index])
    )
      return true;
  }
  return false;
}
function myAccessSummaryRow(term, value) {
  const row = el("div", "my-access-summary-row");
  row.append(el("dt", "", term), el("dd", "", value));
  return row;
}
function myAccessCapabilityItem(title, detail, badge, positive) {
  const item = el("li", "my-access-capability");
  const head = el("div", "my-access-capability-head");
  head.append(
    el("span", "my-access-capability-title", title),
    el(
      "span",
      "my-access-badge " +
        (positive ? "my-access-badge-yes" : "my-access-badge-no"),
      badge,
    ),
  );
  item.append(head, el("p", "my-access-capability-detail", detail));
  return item;
}
function myAccessAppAdminBadge(access) {
  if (access.app_admin_manage) return { badge: "Manage members", positive: true };
  if (access.app_admin_view)
    return { badge: "View members only", positive: true };
  return { badge: "Not allowed", positive: false };
}
function myAccessDesignerBadge(access) {
  if (access.designer_edit) return { badge: "Edit form", positive: true };
  if (access.designer_history)
    return { badge: "Read-only history", positive: true };
  return { badge: "Not allowed", positive: false };
}
function myAccessRecordWriteDetail(access, env) {
  if (access.record_write)
    return "You can add and edit records in " + env + ".";
  if (env !== "DEV") return "Record changes are limited to DEV.";
  if (access.app_admin_view)
    return "App Admins manage members only; record editing uses a designer or data editor role.";
  if (access.designer_edit) return "Designer access is required to write records.";
  if (access.designer_history)
    return "Read-only designer access cannot write records unless you have data editor rights.";
  return "You have read-only access to records in this app.";
}
function myAccessAppAdminDetail(access, env) {
  if (access.app_admin_manage)
    return "You can manage members in DEV.";
  if (access.app_admin_view)
    return env === "DEV"
      ? "You can view members in DEV."
      : "You can view members; member changes require DEV.";
  return "You are not an app administrator for this application.";
}
function myAccessDesignerDetail(access, env) {
  if (access.designer_edit)
    return "You can edit the form in " + env + ".";
  if (access.designer_history)
    return env === "DEV"
      ? "You can browse form history without editing."
      : "Form editing is read-only outside DEV.";
  return "You do not have designer access for this application.";
}
function myAccessSsoLinkedBadge(access) {
  const linked = access.sso_linked === true;
  return {
    badge: linked ? "Linked" : "Not linked",
    positive: linked,
  };
}
function renderMyAccess(data) {
  const summary = $("my-access-summary");
  summary.replaceChildren();
  const env = data.env || appContext?.env || "—";
  summary.append(
    myAccessSummaryRow("User", data.user || "—"),
    myAccessSummaryRow("Application", data.app || "—"),
    myAccessSummaryRow("Instance", data.instance || "—"),
    myAccessSummaryRow("Environment", env),
    myAccessSummaryRow("Role", myAccessRoleLabel(data)),
  );
  const access = data.access || {};
  const capabilities = $("my-access-capabilities");
  capabilities.replaceChildren();
  const adminBadge = myAccessAppAdminBadge(access);
  const designerBadge = myAccessDesignerBadge(access);
  const ssoBadge = myAccessSsoLinkedBadge(access);
  capabilities.append(
    myAccessCapabilityItem(
      "Record write",
      myAccessRecordWriteDetail(access, env),
      access.record_write ? "Allowed" : "Not allowed",
      !!access.record_write,
    ),
    myAccessCapabilityItem(
      "App Admin",
      myAccessAppAdminDetail(access, env),
      adminBadge.badge,
      adminBadge.positive,
    ),
    myAccessCapabilityItem(
      "Designer",
      myAccessDesignerDetail(access, env),
      designerBadge.badge,
      designerBadge.positive,
    ),
    myAccessCapabilityItem(
      "Corporate sign-in",
      "Sign-in still uses your Formalys key.",
      ssoBadge.badge,
      ssoBadge.positive,
    ),
  );
  const layersWrap = $("my-access-layers-wrap");
  layersWrap.replaceChildren();
  if (!data.layered) {
    layersWrap.append(
      el(
        "p",
        "my-access-unbound-note body-copy",
        "This application is not bound to a shared core; per-layer editing does not apply.",
      ),
    );
    return;
  }
  const core = data.core || {};
  layersWrap.append(
    el(
      "p",
      "my-access-core-meta body-copy",
      "Shared core " + (core.name || "—") + " v" + (core.version ?? "—"),
    ),
  );
  const list = el("ul", "my-access-layers");
  for (const layer of data.layers || []) {
    const item = el("li", "my-access-layer-row");
    const head = el("div", "my-access-layer-head");
    head.append(
      el("span", "my-access-layer-name", layer.layer || "—"),
      el(
        "span",
        "my-access-badge " +
          (layer.editable ? "my-access-badge-yes" : "my-access-badge-no"),
        layer.editable ? "Editable" : "Read-only",
      ),
    );
    item.append(
      head,
      el(
        "p",
        "my-access-layer-reason",
        myAccessLayerReasonText(layer.reason),
      ),
    );
    list.append(item);
  }
  layersWrap.append(list);
}
async function loadMyAccess() {
  if (!saved) return;
  const scope = myAccessScopeKey();
  const seq = ++myAccessLoadSeq;
  alertBox("my-access-error", "");
  text("my-access-status", "Loading access summary…");
  show("my-access-status", true);
  try {
    const data = await request("my-access");
    if (
      seq !== myAccessLoadSeq ||
      !saved ||
      myAccessScopeKey() !== scope ||
      !myAccessPanelOpen()
    )
      return;
    text("my-access-status", "");
    show("my-access-status", false);
    renderMyAccess(data);
    const drift = myAccessDriftDetected(data);
    if (!myAccessBaseline && !drift) myAccessBaseline = data;
    if (drift) {
      text(
        "my-access-changed-text",
        "Your session access no longer matches this workspace. Reload to apply the current permissions.",
      );
      show("my-access-changed", true);
    } else {
      text("my-access-changed-text", "");
      show("my-access-changed", false);
    }
  } catch (e) {
    if (
      seq !== myAccessLoadSeq ||
      !saved ||
      myAccessScopeKey() !== scope ||
      !myAccessPanelOpen()
    )
      return;
    text("my-access-status", "");
    show("my-access-status", false);
    if ([401, 412].includes(e.status)) return failure(e);
    alertBox(
      "my-access-error",
      e.message || "Could not load access summary.",
    );
  }
}
function closeMyAccess() {
  myAccessLoadSeq++;
  mySessionsLoadSeq++;
  mySessionsLoading = false;
  show("my-sessions-confirm", false);
  text("my-sessions-confirm-text", "");
  syncMySessionsControls();
  show("my-access-panel", false);
  $("btn-my-access").setAttribute("aria-expanded", "false");
  let focus = myAccessReturnFocus || $("btn-my-access");
  myAccessReturnFocus = null;
  if (focus?.isConnected && typeof focus.focus === "function") focus.focus();
}
function openMyAccess() {
  myAccessReturnFocus = $("btn-my-access");
  show("my-access-panel", true);
  $("btn-my-access").setAttribute("aria-expanded", "true");
  void loadMyAccess();
  if (mySessionsRevoking) {
    text("my-sessions-status", "Signing out other sessions…");
    show("my-sessions-status", true);
    syncMySessionsControls();
  } else {
    void loadMySessions();
  }
  $("my-access-heading").focus();
}
function toggleMyAccess() {
  if (myAccessPanelOpen()) closeMyAccess();
  else openMyAccess();
}
function resetLayerOverrides() {
  layerOverridesLoadSeq++;
  layerOverridesScope = "";
  layerOverridesLastData = null;
  alertBox("layer-overrides-error", "");
  text("layer-overrides-status", "");
  text("layer-overrides-banner", "");
  show("layer-overrides-banner", false);
  text("layer-overrides-dirty-note", "");
  show("layer-overrides-dirty-note", false);
  text("layer-overrides-empty", "");
  show("layer-overrides-empty", false);
  $("layer-overrides-list").replaceChildren();
  text("layer-overrides-count", "0");
}
function renderLayerOverridesVisibility() {
  const visible = formIsBound();
  show("layer-label-overrides-panel", visible);
  if (!visible) resetLayerOverrides();
}
function syncLayerOverridesInheritBadges() {
  const list = $("layer-overrides-list");
  if (!list) return;
  for (const li of list.querySelectorAll(".layer-overrides-item")) {
    const fieldId = li.dataset.fieldId;
    const titleRow = li.querySelector(".layer-overrides-label-row");
    if (!fieldId || !titleRow) continue;
    const existing = titleRow.querySelector(".layer-overrides-inherit-badge");
    const pending = draftInheritLabels.has(fieldId);
    if (pending && !existing) {
      titleRow.append(
        el("span", "layer-overrides-inherit-badge", "Inheriting label on save"),
      );
    } else if (!pending && existing) {
      existing.remove();
    }
  }
}
function refreshLayerOverridesDirtyNote() {
  if (!$("layer-overrides-dirty-note") || !layerOverridesLastData) return;
  const rendered =
    (layerOverridesLastData.overrides?.length ?? 0) > 0 ||
    !$("layer-overrides-empty").hidden;
  if (!rendered) return;
  if (dirty) {
    text(
      "layer-overrides-dirty-note",
      "Your unsaved changes are not included.",
    );
    show("layer-overrides-dirty-note", true);
  } else {
    text("layer-overrides-dirty-note", "");
    show("layer-overrides-dirty-note", false);
  }
  if (layerOverridesLastData.overrides?.length > 0)
    syncLayerOverridesInheritBadges();
}
function layerOverridesSavedField(item) {
  const baseline = layerBaseline?.fields?.find((f) => f.id === item.field.id);
  if (baseline) return baseline;
  return { id: item.field.id, label: item.current_label };
}
function renderLayerOverridesList(data) {
  const list = $("layer-overrides-list");
  list.replaceChildren();
  for (const item of data.overrides || []) {
    const li = el("li", "layer-overrides-item");
    li.dataset.fieldId = item.field.id;
    const head = el("div", "layer-overrides-item-head");
    const titleRow = el("div", "layer-overrides-label-row");
    titleRow.append(
      el("span", "layer-overrides-current-label", item.current_label),
    );
    if (item.redundant)
      titleRow.append(
        el("span", "layer-overrides-badge", "Matches inherited"),
      );
    if (draftInheritLabels.has(item.field.id))
      titleRow.append(
        el("span", "layer-overrides-inherit-badge", "Inheriting label on save"),
      );
    head.append(titleRow);
    const inherited = item.inherited_label;
    if (inherited)
      head.append(
        el(
          "p",
          "layer-overrides-inherited body-copy",
          "Inherited: " +
            inherited.label +
            " (from " +
            inherited.layer +
            ")",
        ),
      );
    const meta = el("p", "layer-overrides-meta body-copy");
    meta.append(
      el("code", "layer-overrides-field-id", item.field.id),
      document.createTextNode(" · Owner: " + item.field.owner),
    );
    head.append(meta);
    li.append(head);
    const historyBtn = el(
      "button",
      "btn btn-quiet btn-sm layer-override-history-btn",
      "Layer history",
    );
    historyBtn.type = "button";
    historyBtn.dataset.fieldId = item.field.id;
    historyBtn.setAttribute(
      "aria-label",
      "Layer history for " + item.current_label,
    );
    historyBtn.onclick = () =>
      void openFieldProvenance(layerOverridesSavedField(item), historyBtn);
    li.append(historyBtn);
    list.append(li);
  }
}
function renderLayerOverrides(data) {
  layerOverridesLastData = data;
  const overrides = data.overrides || [];
  text("layer-overrides-count", String(overrides.length));
  if (data.saved_state) {
    text(
      "layer-overrides-banner",
      "Saved state, revision " + data.revision + ", layer " + data.layer,
    );
    show("layer-overrides-banner", true);
  } else {
    text("layer-overrides-banner", "");
    show("layer-overrides-banner", false);
  }
  if (overrides.length === 0) {
    text(
      "layer-overrides-empty",
      "No saved local label overrides on " + data.layer + ".",
    );
    show("layer-overrides-empty", true);
    $("layer-overrides-list").replaceChildren();
  } else {
    text("layer-overrides-empty", "");
    show("layer-overrides-empty", false);
    renderLayerOverridesList(data);
  }
  refreshLayerOverridesDirtyNote();
}
async function loadLayerOverrides() {
  if (!formIsBound() || !designerLayer) {
    renderLayerOverridesVisibility();
    return;
  }
  renderLayerOverridesVisibility();
  const scope = layerOverridesScopeKey();
  const seq = ++layerOverridesLoadSeq;
  layerOverridesScope = scope;
  layerOverridesLastData = null;
  alertBox("layer-overrides-error", "");
  text("layer-overrides-status", "Loading saved label overrides…");
  text("layer-overrides-banner", "");
  show("layer-overrides-banner", false);
  text("layer-overrides-dirty-note", "");
  show("layer-overrides-dirty-note", false);
  text("layer-overrides-empty", "");
  show("layer-overrides-empty", false);
  $("layer-overrides-list").replaceChildren();
  text("layer-overrides-count", "…");
  try {
    const result = await request(
      "layer-label-overrides?" +
        new URLSearchParams({ layer: designerLayer }),
    );
    if (
      seq !== layerOverridesLoadSeq ||
      layerOverridesScope !== scope ||
      layerOverridesScopeKey() !== scope
    )
      return;
    renderLayerOverrides(result);
    text("layer-overrides-status", "");
  } catch (e) {
    if (
      seq !== layerOverridesLoadSeq ||
      layerOverridesScope !== scope ||
      layerOverridesScopeKey() !== scope
    )
      return;
    layerOverridesLastData = null;
    $("layer-overrides-list").replaceChildren();
    text("layer-overrides-banner", "");
    show("layer-overrides-banner", false);
    text("layer-overrides-empty", "");
    show("layer-overrides-empty", false);
    text("layer-overrides-count", "0");
    if ([401, 412].includes(e.status)) return failure(e);
    if (e.status === 409) {
      text(
        "layer-overrides-status",
        "The saved form changed. Reload the form to see current label overrides.",
      );
      return;
    }
    if (e.status === 403) {
      text(
        "layer-overrides-status",
        "Only designers of this app can see label overrides.",
      );
      return;
    }
    text(
      "layer-overrides-status",
      e.message || "Could not load label overrides.",
    );
  }
}
function closeFieldProvenance() {
  let focus = fieldProvenanceReturnFocus;
  const fieldId = focus?.dataset?.fieldId;
  const fromInventory = focus?.classList?.contains("layer-override-history-btn");
  const selector = fromInventory
    ? ".layer-override-history-btn"
    : ".field-provenance-btn";
  resetFieldProvenance();
  if (focus && !focus.isConnected && fieldId)
    focus = [...document.querySelectorAll(selector)].find(
      (b) => b.dataset.fieldId === fieldId,
    );
  if (!focus && fromInventory) {
    const refresh = $("btn-layer-overrides-refresh");
    if (refresh && !refresh.disabled && !refresh.closest("[hidden]"))
      refresh.focus();
    return;
  }
  if (focus && focus.isConnected && typeof focus.focus === "function")
    focus.focus();
}
function fieldProvenanceContributionLabel(contribution) {
  switch (contribution) {
    case "defined":
      return "Defined";
    case "patched":
      return "Changed";
    case "none":
      return "Inherited";
    default:
      return contribution ? String(contribution) : "—";
  }
}
function fieldProvenanceKindRequired(field) {
  if (!field) return "—";
  const kind = field.kind ? String(field.kind) : "—";
  const req = field.required ? " · required" : " · optional";
  return kind + req;
}
function renderFieldProvenance(data) {
  fieldProvenanceLastData = data;
  fieldProvenanceLastDataScope = fieldProvenanceScope;
  const content = $("field-provenance-content");
  content.replaceChildren();
  const meta = el("dl", "field-provenance-meta");
  const addRow = (term, value) => {
    meta.append(el("dt", "", term), el("dd", "field-provenance-mono", value));
  };
  addRow("Field ID", data.field?.id ?? "—");
  addRow("Owner layer", data.field?.owner ?? "—");
  addRow("Kind", fieldProvenanceKindRequired(data.field));
  if (data.inherited_label) {
    const inherited = data.inherited_label;
    addRow(
      "Inherited label",
      inherited.label + " (from " + inherited.layer + ")",
    );
  }
  content.append(meta);
  const stepsHeading = el("h3", "field-provenance-subheading", "Layer steps");
  content.append(stepsHeading);
  const steps = el("ol", "field-provenance-steps");
  for (const step of data.steps || []) {
    const item = el("li", "field-provenance-step");
    const head = el(
      "p",
      "field-provenance-step-head",
      step.layer + " · " + fieldProvenanceContributionLabel(step.contribution),
    );
    item.append(head);
    const details = el("dl", "field-provenance-step-details");
    const addDetail = (term, value) => {
      details.append(el("dt", "", term), el("dd", "", value));
    };
    if (step.contribution === "defined" && step.defined) {
      addDetail(
        "Defined as",
        step.defined.label +
          (step.defined.options
            ? " · " + step.defined.options.join(", ")
            : ""),
      );
    }
    if (step.label_override)
      addDetail("Label override", String(step.label_override));
    const appended = step.options_appended || [];
    if (appended.length)
      addDetail("Options added", appended.join(", "));
    const present = step.options_already_present || [];
    if (present.length)
      addDetail("Options already present", present.join(", "));
    if (step.result) {
      const resultOpts = step.result.options
        ? step.result.options.join(", ")
        : null;
      addDetail(
        "Result",
        step.result.label + (resultOpts ? " · " + resultOpts : ""),
      );
    }
    item.append(details);
    steps.append(item);
  }
  content.append(steps);
  const effectiveHeading = el(
    "h3",
    "field-provenance-subheading",
    "Effective through " + (data.through || designerLayer || "—"),
  );
  content.append(effectiveHeading);
  const effective = el("div", "field-provenance-effective");
  const eff = data.effective;
  if (eff) {
    const labelLine = el(
      "p",
      "field-provenance-effective-label",
      "Label: " +
        eff.label +
        (eff.label_layer ? " (from " + eff.label_layer + ")" : ""),
    );
    effective.append(labelLine);
    const kindLine = el(
      "p",
      "",
      fieldProvenanceKindRequired({
        kind: eff.kind,
        required: eff.required,
      }),
    );
    effective.append(kindLine);
    if (Array.isArray(eff.options) && eff.options.length) {
      const list = el("ul", "field-provenance-option-origins");
      for (const opt of eff.options) {
        const row = el(
          "li",
          "",
          String(opt.value) + " · " + String(opt.layer),
        );
        list.append(row);
      }
      effective.append(list);
    }
  }
  content.append(effective);
  const throughLayer = data.through || designerLayer;
  const throughStep = (data.steps || []).find((s) => s.layer === throughLayer);
  const scope = fieldProvenanceScope;
  const showInheritAction =
    canEditDesignerLayer() &&
    throughLayer === designerLayer &&
    data.inherited_label &&
    throughStep?.label_override != null &&
    String(throughStep.label_override) !== "";
  if (showInheritAction && data.field?.id) {
    const actions = el("div", "field-provenance-inherit-actions");
    const fieldId = data.field.id;
    const fieldLabel =
      savedFieldLabel(data.field)?.trim() ||
      data.field.label?.trim() ||
      fieldId;
    const pending = draftInheritLabels.has(fieldId);
    const btn = el(
      "button",
      "btn btn-secondary btn-sm field-inherit-label-btn",
      pending ? "Inheriting label on save" : "Use inherited label",
    );
    btn.type = "button";
    btn.disabled = pending;
    btn.setAttribute("aria-label", "Use inherited label for " + fieldLabel);
    if (!pending) {
      btn.onclick = () => {
        if (
          fieldProvenanceScope !== scope ||
          !canEditDesignerLayer() ||
          !data.inherited_label
        )
          return;
        const draftField = draft.fields.find((f) => f.id === fieldId);
        if (!draftField) return;
        draftField.label = data.inherited_label.label;
        draftInheritLabels.add(fieldId);
        renderFields();
        update();
        refreshFieldProvenancePanel();
      };
    }
    actions.append(btn);
    if (pending) {
      actions.append(
        el(
          "p",
          "field-provenance-inherit-status",
          "Will revert to inherited label on save.",
        ),
      );
    }
    content.append(actions);
  }
  const through = throughLayer || "—";
  text(
    "field-provenance-banner",
    "Saved state, revision " + data.revision + ", viewed through " + through,
  );
  if (dirty) {
    text(
      "field-provenance-dirty-note",
      "Your unsaved changes are not included.",
    );
    show("field-provenance-dirty-note", true);
  } else {
    text("field-provenance-dirty-note", "");
    show("field-provenance-dirty-note", false);
  }
}
async function openFieldProvenance(field, button) {
  if (!field?.id || !fieldInLayerSavedView(field) || !designerLayer) return;
  const scope = fieldProvenanceScopeKey(field.id);
  const seq = ++fieldProvenanceLoadSeq;
  fieldProvenanceScope = scope;
  fieldProvenanceReturnFocus = button;
  fieldProvenanceLastData = null;
  fieldProvenanceLastDataScope = "";
  alertBox("field-provenance-error", "");
  text("field-provenance-status", "Loading layer history…");
  $("field-provenance-content").replaceChildren();
  text("field-provenance-banner", "");
  text("field-provenance-dirty-note", "");
  text(
    "field-provenance-heading",
    "Layer history for " + (savedFieldLabel(field) || field.label || field.id),
  );
  show("field-provenance-panel", true);
  const heading = $("field-provenance-heading");
  heading.tabIndex = -1;
  heading.focus();
  try {
    const result = await request(
      "field-provenance?" +
        new URLSearchParams({ layer: designerLayer, field: field.id }),
    );
    if (
      seq !== fieldProvenanceLoadSeq ||
      fieldProvenanceScope !== scope
    )
      return;
    renderFieldProvenance(result);
    text("field-provenance-status", "");
  } catch (e) {
    if (
      seq !== fieldProvenanceLoadSeq ||
      fieldProvenanceScope !== scope
    )
      return;
    $("field-provenance-content").replaceChildren();
    text("field-provenance-banner", "");
    text("field-provenance-dirty-note", "");
    if ([401, 412].includes(e.status)) return failure(e);
    if (e.status === 409) {
      text(
        "field-provenance-status",
        "The saved form changed. Reload the form to see current layer history.",
      );
      return;
    }
    if (e.status === 403) {
      text(
        "field-provenance-status",
        "Only designers of this app can see layer history.",
      );
      return;
    }
    if (e.status === 404) {
      text(
        "field-provenance-status",
        "This field is not available through " + designerLayer + ".",
      );
      return;
    }
    text(
      "field-provenance-status",
      e.message || "Could not load layer history.",
    );
  }
}
function savedFormUsesFieldIds(data = saved) {
  return !!(
    data?.fields?.length && data.fields.every((f) => typeof f.id === "string" && f.id)
  );
}
function baselineFieldForDraft(field, index) {
  if (!saved) return null;
  if (savedFormUsesFieldIds() && field.id)
    return (layerBaseline ?? saved).fields.find((f) => f.id === field.id) ?? null;
  if (!savedFormUsesFieldIds() && index < saved.fields.length)
    return saved.fields[index];
  return null;
}
function validLabel(s, max = 80) {
  return (
    s.trim() &&
    [...s].length <= max &&
    s.trim() === s &&
    !/[\x00-\x1f\x7f-\x9f]/u.test(s)
  );
}
function validChoiceOptions(options) {
  if (!Array.isArray(options) || options.length < 2 || options.length > 30)
    return false;
  const seen = new Set();
  for (const raw of options) {
    const s = String(raw).trim();
    if (!s || [...s].length > 80 || seen.has(s.toLowerCase())) return false;
    seen.add(s.toLowerCase());
  }
  return true;
}
function sessionScope() {
  return saved ? saved.user + "/" + saved.app : "";
}
async function request(path, data, options = {}) {
  const headers = { ...options.headers };
  const scope = sessionScope();
  if (scope && path !== "login") {
    headers["X-Formalys-Scope"] = scope;
    if (
      /^(records\?|views$|report(?:\/summary)?\?|field-provenance\?|layer-label-overrides\?)/.test(
        path,
      )
    )
      headers["X-Formalys-Form-Revision"] = String(saved.revision);
  }
  const opts = { headers, cache: "no-store", signal: options.signal };
  if (data) {
    headers["Content-Type"] = "application/json";
    if (path === "form" && savedFormUsesFieldIds())
      headers["X-Formalys-Field-Ids"] = "1";
    opts.method = "POST";
    opts.body = JSON.stringify(data);
  }
  const response = await fetch("/api/" + path, opts);
  const result = await response.json().catch(() => {
    throw Object.assign(new Error("Unexpected server reply. Please retry."), {
      status: response.status,
    });
  });
  if (!response.ok)
    throw Object.assign(new Error(result.error), { status: response.status });
  return result;
}
function alertBox(id, message) {
  text($(id + "-text") ? id + "-text" : id, message);
  show(id, !!message);
}
function resetRecordsQueryState() {
  recordsLoadSeq++;
  recordsViewsLoadSeq++;
  recordsAppliedQ = "";
  recordsAppliedSort = { ...RECORDS_SORT_DEFAULT };
  recordsAppliedFilter = null;
  recordsAppliedViewId = null;
  recordsViewsList = [];
  recordsViewsScope = "";
  recordsViewSaveOpen = false;
}
function signOut(message = "") {
  resetInstanceUpdates();
  issuedMemberKey = null;
  reportReturnFocus = null;
  resetReportPanel();
  resetRecordsQueryState();
  resetData();
  saved = draft = latest = catalogSaved = catalogDraft = null;
  dirty = catalogDirty = false;
  draftInheritLabels.clear();
  importPreview = null;
  csvImportPreview = null;
  $("login-form").reset();
  mask(true);
  for (const id of [
    "audit-tbody",
    "preview-fields",
    "field-list",
    "catalog-form",
    "compare-draft-fields",
    "compare-server-fields",
    "history-list",
    "history-compare-current-fields",
    "history-compare-selected-fields",
  ])
    $(id).replaceChildren();
  designerLayer = layerBaseline = null;
  resetCoreReview();
  resetFieldProvenance();
  resetLayerOverrides();
  resetMyAccess();
  historyLoadSeq++;
  historyAccessKnown = null;
  historyScope = "";
  historyPage = 1;
  historyMore = false;
  historyItems = [];
  historySelected = null;
  historySnapshot = null;
  show("history-panel", false);
  show("history-compare", false);
  show("history-actions", false);
  show("history-pager", false);
  show("history-empty", false);
  alertBox("history-error", "");
  $("form-title-input").value = "";
  for (const id of [
    "session-identity",
    "ws-app-name",
    "preview-pane-heading",
    "compare-draft-title",
    "compare-server-title",
  ])
    text(id, "");
  for (const id of [
    "workspace-error",
    "workspace-notice",
    "confirm-bar",
    "conflict-panel",
    "audit-error",
    "login-error",
  ])
    show(id, false);
  alertBox("login-notice", message);
  view("login");
  $("key-input").focus();
}
function failure(e) {
  if (e.status === 401 || e.status === 412) {
    if (
      saved &&
      (dirty || catalogDirty || recordDirty || importPreview || csvImportPreview)
    )
      pendingDraft = {
        user: saved.user,
        app: saved.app,
        draft: dirty ? draft : null,
        inheritLabels: dirty ? [...draftInheritLabels] : [],
        layer: designerLayer,
        catalogDraft: catalogDirty ? catalogDraft : null,
        recordDraft:
          recordDirty && activeRecordEditor ? activeRecordEditor.snapshot() : null,
        importPackage: importPreview?.package
          ? structuredClone(importPreview.package)
          : null,
        csvImport: csvImportPreview?.csv ? { csv: csvImportPreview.csv } : null,
      };
    return signOut(
      pendingDraft
        ? "Draft held in this tab. Sign in as the same account to recover it. A different account or reload discards it."
        : "Your session changed. Sign in again.",
    );
  }
  alertBox("workspace-error", e.message || "Request failed. Please retry.");
}
async function work(fn) {
  if (busy) return;
  busy = true;
  $("view-workspace").inert = true;
  $("btn-logout").disabled = true;
  show("confirm-bar", false);
  show("workspace-error", false);
  show("workspace-notice", false);
  try {
    await fn();
  } catch (e) {
    failure(e);
  } finally {
    busy = false;
    $("view-workspace").inert = false;
    $("btn-logout").disabled = false;
  }
}
function hasDraftChanges() {
  return (
    dirty ||
    catalogDirty ||
    recordDirty ||
    !!importPreview ||
    !!csvImportPreview
  );
}
function confirmLoss(fn) {
  if (!hasDraftChanges()) return work(fn);
  text("confirm-bar-message", "Discard your unsaved changes?");
  show("confirm-bar", true);
  on("btn-confirm-yes", () => work(fn));
  $("btn-confirm-no").focus();
}
on("btn-confirm-no", () => show("confirm-bar", false));
on("btn-dismiss-notice", () => show("workspace-notice", false));
on("btn-dismiss-error", () => show("workspace-error", false));
on("btn-logout", () =>
  confirmLoss(async () => {
    await request("logout", {});
    signOut();
  }),
);
on("btn-reload", () => confirmLoss(load));
on("btn-discard", () =>
  confirmLoss(async () => {
    if (!formIsBound()) return openForm(saved, catalogSaved);
    await switchDesignerLayer(designerLayer);
    catalogDraft = structuredClone(catalogData(catalogSaved));
    applyMenuTabs();
    renderCatalog();
    touchCatalog();
  }),
);
function renderLayerSelector() {
  const panel = $("layer-selector");
  if (!panel) return;
  const bound = formIsBound();
  panel.hidden = !bound;
  if (!bound) return;
  for (const layer of DESIGNER_LAYERS) {
    const id = "layer-" + layer.toLowerCase();
    const input = $(id);
    const label = panel.querySelector('label[for="' + id + '"]');
    if (!input || !label) continue;
    input.checked = layer === designerLayer;
    label.classList.toggle(
      "layer-editable",
      !!saved.layers.editable?.includes(layer),
    );
  }
}
function applyDesignerAccess() {
  if (!saved) return;
  const writable = canEditDesignerLayer();
  const designer = !$("designer-pane").hidden;
  if (designer) {
    show("readonly-banner", !writable);
    if (!writable && saved.editable && formIsBound()) {
      text(
        "readonly-title",
        "Read-only layer.",
      );
      text(
        "readonly-detail",
        "Switch to an editable layer to change this form.",
      );
    } else if (!saved.editable) {
      text("readonly-title", "Read-only mode.");
      text("readonly-detail", "You can try the form and review activity.");
    }
  }
  for (const id of ["btn-add-field-top", "btn-add-field-bottom", "btn-save"])
    show(id, writable);
  show("btn-save-catalog", saved.editable);
  $("form-title-input").readOnly = !writable;
}
async function switchDesignerLayer(layer) {
  resetFieldProvenance();
  resetLayerOverrides();
  const view = await request(formApiPath(layer));
  designerLayer = layer;
  if (view.layers) saved.layers = view.layers;
  layerBaseline = structuredClone(formData(view));
  draft = structuredClone(layerBaseline);
  draftInheritLabels.clear();
  $("form-title-input").value = draft.title;
  dirty = false;
  latest = null;
  show("conflict-panel", false);
  renderLayerSelector();
  applyDesignerAccess();
  renderFields();
  update();
  renderCoreReviewVisibility();
  if (canShowCoreReview()) void loadCoreReviewCatalog({ reimpact: false });
  else coreReviewLoadSeq++;
  void loadLayerOverrides();
}
function wireLayerSelector() {
  for (const layer of DESIGNER_LAYERS) {
    const id = "layer-" + layer.toLowerCase();
    const input = $(id);
    if (!input || input.dataset.wired) continue;
    input.dataset.wired = "1";
    input.addEventListener("change", () => {
      if (!input.checked || layer === designerLayer) return;
      renderLayerSelector();
      confirmLoss(() => switchDesignerLayer(layer));
    });
  }
}
wireLayerSelector();
window.addEventListener("beforeunload", (e) => {
  if (
    dirty ||
    catalogDirty ||
    pendingDraft ||
    recordDirty ||
    importPreview ||
    csvImportPreview
  ) {
    e.preventDefault();
    e.returnValue = true;
  }
});
function mask(hidden) {
  $("key-input").type = hidden ? "password" : "text";
  $("btn-toggle-key").setAttribute("aria-pressed", String(!hidden));
  text("btn-toggle-key", hidden ? "Show" : "Hide");
}
on("btn-toggle-key", () => mask($("key-input").type === "text"));
$("login-form").onsubmit = async (e) => {
  e.preventDefault();
  const key = $("key-input").value.trim();
  $("key-input").value = "";
  mask(true);
  show("login-notice", false);
  show("login-error", false);
  if (!/^[0-9a-f]{64}$/.test(key))
    return alertBox(
      "login-error",
      "Enter the complete 64-character access key.",
    );
  $("btn-login-submit").disabled = true;
  try {
    await request("login", { key });
    await load();
  } catch (e) {
    alertBox(
      "login-error",
      e.status === 401
        ? "Key not recognized. Check the app and environment."
        : e.message,
    );
  } finally {
    $("btn-login-submit").disabled = false;
  }
};
async function start() {
  view("loading");
  try {
    const ctx = await request("context");
    appContext = ctx;
    for (const prefix of ["ctx", "login"]) {
      text(prefix + "-instance", ctx.instance);
      text(prefix + "-origin", ctx.origin);
      const badge = $(prefix + "-env-badge");
      badge.textContent = ctx.env;
      badge.className = "env-badge env-" + ctx.env.toLowerCase();
    }
    text(
      "login-env-note",
      ctx.env === "DEV" ? "Designers can edit" : "Read only",
    );
    await load();
  } catch (e) {
    if (e.status === 401) signOut();
    else view("context-error");
  }
}
on("btn-retry-context", start);
async function load() {
  const [current, catalog, ctx] = await Promise.all([
    request("form"),
    request("catalog"),
    request("context"),
  ]);
  const scope = current.user + "/" + current.app;
  if (saved && sessionScope() !== scope) {
    issuedMemberKey = null;
    resetInstanceUpdates();
  }
  appContext = ctx;
  const restore = pendingDraft;
  const sameAccount = restore?.user === current.user && restore.app === current.app;
  openForm(current, catalog);
  if (formIsBound(current)) {
    const layer = sameAccount && current.layers.editable.includes(restore.layer)
      ? restore.layer
      : designerLayer;
    await switchDesignerLayer(layer);
  } else {
    designerLayer = null;
    renderLayerSelector();
    renderLayerOverridesVisibility();
  }
  applyDesignerAccess();
  pendingDraft = null;
  if (sameAccount) {
    const recoverForm = current.editable && restore.draft && restore.layer === designerLayer;
    const recoverCatalog = current.editable && restore.catalogDraft;
    if (recoverForm) {
      draft = restore.draft;
      draftInheritLabels = new Set(
        (restore.inheritLabels || []).filter((id) =>
          draft.fields.some((f) => f.id === id),
        ),
      );
      $("form-title-input").value = draft.title;
      renderFields();
    }
    if (recoverCatalog) {
      catalogDraft = recoverCatalog;
      renderCatalog();
    }
    if (restore.draft && !recoverForm) {
      alertBox(
        "workspace-notice",
        "The form draft could not be recovered because its layer changed or is no longer editable.",
      );
    } else if (recoverForm || recoverCatalog) {
      alertBox("workspace-notice", "Draft recovered. Review your changes before saving.");
    }
    if (recoverForm && draft.revision !== layerBaseline.revision)
      await conflict(formIsBound() ? undefined : current);
    touchCatalog();
    update();
    if (restore.recordDraft || restore.importPackage || restore.csvImport) {
      if (!current.can_write) {
        alertBox(
          "workspace-notice",
          "The records draft could not be recovered because your account can no longer write records.",
        );
      } else {
        switchPane("records");
        const recordsWritable = await listRecords(
          restore.recordDraft?.page || 1,
          restore.recordDraft?.q || "",
          restore.recordDraft?.sort || RECORDS_SORT_DEFAULT,
        );
        if (recordsWritable === false) {
          alertBox(
            "workspace-notice",
            "The records draft could not be recovered because your account can no longer write records.",
          );
        } else if (recordsWritable !== true) {
          // Superseded or revision-reloaded by listRecords(); do not mount a stale draft.
        } else if (restore.recordDraft) {
          if (restore.recordDraft.revision !== current.revision) {
            alertBox(
              "workspace-notice",
              "The form changed while signed out. The record draft could not be recovered.",
            );
          } else {
            const editorHost = $("data-pane").querySelector(".record-editor-host");
            if (editorHost) {
              await editRecord(
                editorHost,
                restore.recordDraft.record,
                restore.recordDraft.page,
                restore.recordDraft.q,
                restore.recordDraft.sort,
                restore.recordDraft.values,
              );
              alertBox(
                "workspace-notice",
                "Record draft recovered. Review your changes before saving.",
              );
            }
          }
        } else if (restore.importPackage) {
          const panel = $("data-pane").querySelector(".transfer-panel");
          if (panel) {
            try {
              const res = await request("import", {
                package: restore.importPackage,
              });
              importPreview = { package: restore.importPackage, ...res };
              renderImportPreview(panel, importPreview);
              alertBox(
                "workspace-notice",
                "Import preview regenerated. Review before confirming.",
              );
            } catch (e) {
              if ([401, 412].includes(e.status)) {
                pendingDraft = {
                  user: current.user,
                  app: current.app,
                  draft: null,
                  inheritLabels: [],
                  layer: designerLayer,
                  catalogDraft: null,
                  recordDraft: null,
                  importPackage: restore.importPackage,
                  csvImport: null,
                };
                return failure(e);
              }
              alertBox(
                "workspace-notice",
                "The import preview could not be regenerated.",
              );
            }
          }
        } else if (restore.csvImport) {
          const panel = $("data-pane").querySelector(".transfer-panel");
          if (panel) {
            try {
              const res = await request("import-csv", {
                csv: restore.csvImport.csv,
                token: null,
              });
              csvImportPreview = {
                token: res.token,
                csv: restore.csvImport.csv,
                count: res.count,
                ignoredIdColumn: !!res.ignored_id_column,
              };
              renderCsvImportPreview(panel, csvImportPreview);
              alertBox(
                "workspace-notice",
                "CSV import preview regenerated. Review before confirming.",
              );
            } catch (e) {
              if ([401, 412].includes(e.status)) {
                pendingDraft = {
                  user: current.user,
                  app: current.app,
                  draft: null,
                  inheritLabels: [],
                  layer: designerLayer,
                  catalogDraft: null,
                  recordDraft: null,
                  importPackage: null,
                  csvImport: restore.csvImport,
                };
                return failure(e);
              }
              alertBox(
                "workspace-notice",
                "The CSV import preview could not be regenerated.",
              );
            }
          }
        }
      }
    }
  }
  resumeInstanceUpdate();
  await audit();
}
function applyMenuTabs() {
  if (!catalogSaved) return;
  const nav = document.querySelector(".data-tabs");
  for (const item of catalogDraft.menu) {
    const id = TAB_FOR_MENU[item.id];
    if (!id) continue;
    const btn = $(id);
    btn.textContent = item.label;
    btn.hidden = item.id === "members" && saved.is_admin !== true;
    nav.append(btn);
  }
}
function clearHistorySelectionUi() {
  historySelected = null;
  historySnapshot = null;
  show("history-compare", false);
  show("history-actions", false);
}
function openForm(data, catalog, options = {}) {
  resetMyAccess(data.user + "/" + data.app);
  resetFieldProvenance();
  resetLayerOverrides();
  draftInheritLabels.clear();
  historyLoadSeq++;
  historyAccessKnown = null;
  const scope = data.user + "/" + data.app;
  if (historyScope && historyScope !== scope) {
    historyItems = [];
    historyPage = 1;
    historyMore = false;
    show("history-panel", false);
    show("history-pager", false);
    show("history-empty", false);
    alertBox("history-error", "");
    $("history-list").replaceChildren();
  }
  historyScope = scope;
  clearHistorySelectionUi();
  reportReturnFocus = null;
  resetReportPanel();
  resetRecordsQueryState();
  resetData();
  saved = data;
  catalogSaved = catalog ?? catalogSaved;
  if (catalogSaved) {
    catalogDraft = structuredClone(catalogData(catalogSaved));
    catalogDirty = false;
  }
  importPreview = null;
  switchPane("designer");
  layerBaseline = structuredClone(formData(saved));
  draft = structuredClone(layerBaseline);
  latest = null;
  view("workspace");
  show("conflict-panel", false);
  text("session-identity", saved.user);
  text("ws-app-name", saved.app);
  text(
    "session-mode-badge",
    saved.is_admin
      ? "App Admin"
      : saved.editable
        ? "Designer"
        : saved.can_write
          ? "Data editor"
          : "Read only",
  );
  $("session-mode-badge").className =
    "mode-badge mode-" + (saved.editable ? "editable" : "readonly");
  if (formIsBound()) {
    designerLayer = defaultDesignerLayer(saved.layers);
  } else if (!formIsBound()) designerLayer = null;
  applyDesignerAccess();
  $("form-title-input").value = draft.title;
  renderLayerSelector();
  renderCatalog();
  applyMenuTabs();
  appRecordsLoadSeq++;
  // Unknown (null) counts as having records until the count arrives, so no
  // control is briefly enabled that the server would refuse.
  if (appRecordsScope !== scope) appRecordsTotal = null;
  appRecordsScope = scope;
  renderFields();
  void refreshAppRecordsTotal();
  if (!options.skipHistory) void loadHistory(1);
  renderCoreReviewVisibility();
  if (canShowCoreReview()) void loadCoreReviewCatalog({ reimpact: false });
  renderLayerOverridesVisibility();
}
function historyFieldKey(f) {
  return JSON.stringify(fieldShape(f));
}
function historyFormSignature(data) {
  return JSON.stringify({
    title: data.title,
    fields: data.fields.map(historyFieldKey),
  });
}
function renderHistoryCompare() {
  const compare = $("history-compare");
  const actions = $("history-actions");
  if (!historySnapshot || !saved) {
    show("history-compare", false);
    show("history-actions", false);
    return;
  }
  const current = formData(saved);
  const selected = formData(historySnapshot);
  text("history-compare-current-rev", "REV " + current.revision);
  text("history-compare-selected-rev", "REV " + selected.revision);
  text("history-compare-current-title", current.title);
  text("history-compare-selected-title", selected.title);
  const changed = new Set();
  if (current.title !== selected.title) changed.add("title");
  const idAware =
    current.fields.every((f) => f.id) && selected.fields.every((f) => f.id);
  if (idAware) {
    const describe = (fields) =>
      new Map(fields.map((f, index) => [f.id, [historyFieldKey(f), index]]));
    const curById = describe(current.fields);
    const selById = describe(selected.fields);
    for (const id of new Set([...curById.keys(), ...selById.keys()])) {
      const [currentField, currentIndex] = curById.get(id) ?? [];
      const [selectedField, selectedIndex] = selById.get(id) ?? [];
      if (currentField !== selectedField || currentIndex !== selectedIndex)
        changed.add("field:" + id);
    }
  } else {
    const curFields = current.fields.map(historyFieldKey);
    const selFields = selected.fields.map(historyFieldKey);
    const max = Math.max(curFields.length, selFields.length);
    for (let i = 0; i < max; i++) {
      if (curFields[i] !== selFields[i]) changed.add("field:" + i);
    }
  }
  function fieldLines(fields) {
    return fields.map((f, i) => {
      let extra = "";
      if (f.kind === "choice" && f.options)
        extra = " · " + f.options.join(", ");
      const changeKey = idAware ? "field:" + f.id : "field:" + i;
      const item = el(
        "li",
        "compare-field-item" +
          (changed.has(changeKey) ? " history-changed" : ""),
        f.label + " · " + f.kind + extra + (f.required ? " *" : ""),
      );
      item.dataset.historyFieldIndex = String(i);
      if (f.id) item.dataset.historyFieldId = f.id;
      return item;
    });
  }
  const currentTitle = $("history-compare-current-title");
  currentTitle.className =
    "compare-form-title" + (changed.has("title") ? " history-changed" : "");
  const selectedTitle = $("history-compare-selected-title");
  selectedTitle.className =
    "compare-form-title" + (changed.has("title") ? " history-changed" : "");
  $("history-compare-current-fields").replaceChildren(
    ...fieldLines(current.fields),
  );
  $("history-compare-selected-fields").replaceChildren(
    ...fieldLines(selected.fields),
  );
  show("history-compare", true);
  show("history-actions", true);
  const canRestore = saved.editable && !formIsBound();
  show("btn-history-restore", canRestore);
  $("btn-history-restore").disabled =
    !canRestore ||
    historyFormSignature(current) === historyFormSignature(selected);
}
function renderHistoryList() {
  const list = $("history-list");
  list.replaceChildren();
  show("history-empty", !historyItems.length);
  show("history-pager", historyItems.length > 0 || historyPage > 1);
  for (const item of historyItems) {
    const row = el("li", "history-row");
    row.setAttribute("role", "button");
    row.tabIndex = 0;
    if (item.revision === historySelected)
      row.setAttribute("aria-current", "true");
    const when = new Date(item.at * 1000).toLocaleString();
    const who = item.user || "—";
    const restoreNote =
      item.restored_from != null
        ? " · restored from REV " + item.restored_from
        : "";
    row.textContent =
      "REV " +
      item.revision +
      " · " +
      item.title +
      " · " +
      who +
      " · " +
      when +
      restoreNote;
    const pick = () => work(() => loadHistoryDetail(item.revision));
    row.onclick = pick;
    row.onkeydown = (e) => {
      if (e.key === "Enter" || e.key === " ") {
        e.preventDefault();
        pick();
      }
    };
    list.append(row);
  }
  text("history-pager-meta", "Page " + historyPage);
  $("btn-history-prev").disabled = historyPage <= 1;
  $("btn-history-next").disabled = !historyMore;
}
async function loadHistoryDetail(revision) {
  const seq = ++historyLoadSeq;
  clearHistorySelectionUi();
  historySelected = revision;
  renderHistoryList();
  alertBox("history-error", "");
  try {
    const detail = await request(
      "history?" + new URLSearchParams({ revision }),
    );
    if (seq !== historyLoadSeq) return;
    historySnapshot = formData(detail);
    renderHistoryCompare();
  } catch (e) {
    if (seq !== historyLoadSeq) return;
    clearHistorySelectionUi();
    renderHistoryList();
    if ([401, 412].includes(e.status)) failure(e);
    else alertBox("history-error", e.message || "Could not load that revision.");
  }
}
async function loadHistory(page = 1) {
  const seq = ++historyLoadSeq;
  alertBox("history-error", "");
  clearHistorySelectionUi();
  if (!saved) return;
  try {
    const result = await request(
      "history?" + new URLSearchParams({ page: Math.max(1, page) }),
    );
    if (seq !== historyLoadSeq) return;
    historyAccessKnown = true;
    historyPage = result.page;
    historyMore = result.more;
    historyItems = result.items || [];
    show("history-panel", true);
    renderHistoryList();
  } catch (e) {
    if (seq !== historyLoadSeq) return;
    if (e.status === 403) {
      historyAccessKnown = false;
      show("history-panel", false);
      return;
    }
    if ([401, 412].includes(e.status)) failure(e);
    else alertBox("history-error", e.message || "Could not load form history.");
  }
}
on("btn-refresh-history", () => work(() => loadHistory(historyPage)));
on("btn-history-prev", () => work(() => loadHistory(historyPage - 1)));
on("btn-history-next", () => work(() => loadHistory(historyPage + 1)));
on("btn-history-restore", () => {
  if (!historySnapshot || !saved?.editable) return;
  restoreConfirmContext = {
    sourceRevision: historySnapshot.revision,
    baseRevision: saved.revision,
  };
  text(
    "confirm-bar-message",
    "Restore revision " +
      restoreConfirmContext.sourceRevision +
      " as the next saved revision? Your unsaved editor and studio settings changes will be discarded.",
  );
  show("confirm-bar", true);
  on("btn-confirm-yes", () =>
    work(async () => {
      show("confirm-bar", false);
      const ctx = restoreConfirmContext;
      restoreConfirmContext = null;
      if (!ctx || !historySnapshot || !saved) return;
      if (
        saved.revision !== ctx.baseRevision ||
        historySnapshot.revision !== ctx.sourceRevision
      ) {
        alertBox(
          "workspace-error",
          "The selection changed before restore finished. Choose a revision again.",
        );
        return;
      }
      const source = historySnapshot.revision;
      try {
        const result = await request("restore", {
          revision: saved.revision,
          source,
        });
        openForm(await request("form"), catalogSaved, { skipHistory: true });
        alertBox(
          "workspace-notice",
          "Restored revision " +
            source +
            " as revision " +
            result.revision +
            ".",
        );
        await loadHistory(1);
        await audit();
      } catch (e) {
        if (e.status === 409) {
          alertBox(
            "workspace-error",
            e.message.includes("fields locked")
              ? "Form fields are locked. Restore cannot continue until locks clear."
              : "The form changed before restore finished. Review your draft and try again.",
          );
          return;
        }
        throw e;
      }
    }),
  );
});
function renderCatalog() {
  const host = $("catalog-form");
  host.replaceChildren();
  if (!catalogDraft) return;
  const name = el("input", "text-input");
  name.value = catalogDraft.name;
  name.readOnly = !saved.editable;
  name.maxLength = 80;
  name.oninput = () => {
    catalogDraft.name = name.value;
    touchCatalog();
  };
  const description = el("textarea", "text-input catalog-description");
  description.value = catalogDraft.description;
  description.readOnly = !saved.editable;
  description.maxLength = 300;
  description.rows = 3;
  description.oninput = () => {
    catalogDraft.description = description.value;
    touchCatalog();
  };
  host.append(
    control("App name", name),
    control("Description", description),
    el("p", "field-hint", "Menu labels and order appear in the workspace tabs."),
  );
  const menuList = el("div", "catalog-menu-list");
  catalogDraft.menu.forEach((item, i) => {
    const row = el("div", "menu-row");
    row.append(el("span", "menu-row-id", item.id));
    const label = el("input", "text-input");
    label.value = item.label;
    label.readOnly = !saved.editable;
    label.maxLength = 40;
    label.oninput = () => {
      item.label = label.value;
      touchCatalog();
    };
    const moves = el("div", "menu-row-actions");
    if (saved.editable) {
      for (const [title, delta, disabled] of [
        ["Move up", -1, i === 0],
        ["Move down", 1, i === catalogDraft.menu.length - 1],
      ]) {
        const btn = el("button", "btn-row-tool", title);
        btn.type = "button";
        btn.disabled = disabled;
        btn.onclick = () => {
          catalogDraft.menu.splice(i, 1);
          catalogDraft.menu.splice(i + delta, 0, item);
          renderCatalog();
          touchCatalog();
        };
        moves.append(btn);
      }
    }
    row.append(control("Tab label", label), moves);
    menuList.append(row);
  });
  host.append(menuList);
  const err = el("p", "inline-error", "");
  err.id = "catalog-error";
  err.hidden = true;
  host.append(err);
  touchCatalog();
}
function touchCatalog() {
  if (!catalogSaved || !catalogDraft) return;
  catalogDirty =
    JSON.stringify(catalogData(catalogDraft)) !==
    JSON.stringify(catalogData(catalogSaved));
  const labels = catalogDraft.menu.map((m) => m.label.toLowerCase());
  const menuOk =
    catalogDraft.menu.every((m) => validLabel(m.label, 40)) &&
    new Set(labels).size === labels.length;
  const nameOk = validLabel(catalogDraft.name, 80);
  const descOk = [...catalogDraft.description].length <= 300;
  const err = $("catalog-error");
  if (err) {
    const message =
      nameOk && menuOk && descOk
        ? ""
        : "Use a unique app name (1–80), description up to 300 characters, and unique tab labels (1–40).";
    err.textContent = message;
    err.hidden = !message;
  }
  $("btn-save-catalog").disabled =
    !catalogDirty || !nameOk || !menuOk || !descOk || !saved.editable;
  show("btn-discard", dirty || catalogDirty);
}
on("btn-save-catalog", () =>
  work(async () => {
    const updated = await request("catalog", catalogDraft);
    catalogSaved = updated;
    catalogDraft = structuredClone(catalogData(updated));
    catalogDirty = false;
    applyMenuTabs();
    renderCatalog();
    alertBox("workspace-notice", "Studio settings saved.");
    await audit();
  }),
);
function control(name, input) {
  const label = el("label", "field-control");
  label.append(el("span", "field-control-label", name), input);
  return label;
}
function onKindChange(field, kind) {
  field.kind = kind;
  if (kind === "choice" && !field.options)
    field.options = ["Option A", "Option B"];
  if (kind !== "choice") delete field.options;
  renderFields();
}
function appHasRecords() {
  return appRecordsTotal !== 0;
}
function appRecordsKnownPresent() {
  return appRecordsTotal > 0;
}
function noteAppRecordsTotal(total) {
  if (!saved) return;
  appRecordsTotal = total;
  appRecordsScope = saved.user + "/" + saved.app;
  const note = $("designer-lock-note");
  if (note) note.hidden = !appRecordsKnownPresent();
  if (!$("designer-pane").hidden) renderFields();
}
async function refreshAppRecordsTotal() {
  if (!saved) return;
  const scope = saved.user + "/" + saved.app;
  const seq = ++appRecordsLoadSeq;
  try {
    const data = await request("records?" + new URLSearchParams({ page: "1" }));
    if (
      seq !== appRecordsLoadSeq ||
      !saved ||
      saved.user + "/" + saved.app !== scope
    )
      return;
    noteAppRecordsTotal(data.total ?? 0);
  } catch (e) {
    if ([401, 412].includes(e.status)) failure(e);
  }
}
function ensureDesignerLockNote() {
  let note = $("designer-lock-note");
  if (!note) {
    note = el("p", "designer-lock-note", DESIGNER_LOCK_NOTE_LEGACY);
    note.id = "designer-lock-note";
    note.setAttribute("role", "note");
    $("field-list").before(note);
  }
  return note;
}
function designerFieldLocks(field, index) {
  const locks = {
    kind: false,
    remove: false,
    moveUp: false,
    moveDown: false,
    required: false,
    choiceBaselines: null,
  };
  if (!saved) return locks;
  if (formIsBound() && designerLayer) {
    const owner = field.id ? fieldLayerOwner(field) : designerLayer;
    const viewRank = layerRank(designerLayer);
    const ownerRank = layerRank(owner);
    if (!canEditDesignerLayer()) {
      locks.kind = true;
      locks.remove = true;
      locks.moveUp = true;
      locks.moveDown = true;
      locks.required = true;
      if (field.kind === "choice" && field.options)
        locks.choiceBaselines = [...field.options];
      return locks;
    }
    if (ownerRank < viewRank) {
      locks.kind = true;
      locks.remove = true;
      locks.moveUp = true;
      locks.moveDown = true;
      locks.required = true;
      const baseline = baselineFieldForDraft(field, index);
      if (baseline?.kind === "choice")
        locks.choiceBaselines = [...(baseline.options || [])];
    }
    if (!field.id) locks.required = true;
    for (const [key, offset] of [["moveUp", -1], ["moveDown", 1]]) {
      const adjacent = draft.fields[index + offset];
      if (adjacent && fieldLayerOwner(adjacent) !== designerLayer) locks[key] = true;
    }
  }
  if (!appHasRecords()) return locks;
  const idAware = savedFormUsesFieldIds();
  const baseline = baselineFieldForDraft(field, index);
  if (!baseline) {
    locks.required = true;
    if (!idAware && index === saved.fields.length) locks.moveUp = true;
    return locks;
  }
  locks.kind = true;
  locks.remove = true;
  if (!idAware) {
    locks.moveUp = true;
    locks.moveDown = true;
  }
  if (!baseline.required) locks.required = true;
  if (baseline.kind === "choice")
    locks.choiceBaselines = [...(baseline.options || [])];
  return locks;
}
function mergeLockedChoiceInput(raw, baseline) {
  const lines = raw.split("\n");
  if (lines.length < baseline.length) return baseline.join("\n");
  for (let j = 0; j < baseline.length; j++) {
    if (lines[j] !== baseline[j])
      return [...baseline, ...lines.slice(baseline.length)].join("\n");
  }
  return raw;
}
function renderFields(focus) {
  const lockNote = ensureDesignerLockNote();
  lockNote.hidden = !appRecordsKnownPresent();
  if (!lockNote.hidden) {
    lockNote.textContent = savedFormUsesFieldIds()
      ? DESIGNER_LOCK_NOTE_ID_AWARE
      : DESIGNER_LOCK_NOTE_LEGACY;
  }
  const list = $("field-list");
  list.replaceChildren();
  draft.fields.forEach((f, i) => {
    const locks = designerFieldLocks(f, i);
    const li = el("li", "field-card");
    const top = el("div", "field-card-top");
    const indexLabel = el("span", "field-index", "Field " + (i + 1));
    top.append(indexLabel);
    if (formIsBound()) {
      const ownerWrap = el("span", "field-owner-wrap");
      ownerWrap.append(
        el(
          "span",
          "field-owner-badge",
          f.id ? fieldLayerOwner(f) : designerLayer || "DEV",
        ),
      );
      const historyBtn = el(
        "button",
        "btn btn-quiet btn-sm field-provenance-btn",
        "Layer history",
      );
      historyBtn.type = "button";
      const historyLabel =
        savedFieldLabel(f)?.trim() || f.label?.trim() || "field " + (i + 1);
      historyBtn.setAttribute(
        "aria-label",
        "Layer history for " + historyLabel,
      );
      historyBtn.dataset.fieldId = f.id || "";
      if (!f.id || !fieldInLayerSavedView(f)) {
        historyBtn.disabled = true;
        historyBtn.title = "Save first to see layer history";
      } else {
        historyBtn.onclick = () => void openFieldProvenance(f, historyBtn);
      }
      if (saved?.layers?.history) ownerWrap.append(historyBtn);
      indexLabel.append(ownerWrap);
    }
    const tools = el("div", "field-row-actions");
    if (canEditDesignerLayer()) {
      for (const [title, delta, disabled] of [
        ["Move up", -1, i === 0 || locks.moveUp],
        ["Move down", 1, i === draft.fields.length - 1 || locks.moveDown],
        ["Remove", 0, draft.fields.length === 1 || locks.remove],
      ]) {
        const button = el(
          "button",
          "btn-row-tool" + (delta ? "" : " btn-row-remove"),
          title,
        );
        button.type = "button";
        button.disabled = disabled;
        button.setAttribute("aria-label", title + " field " + (i + 1));
        button.onclick = () => {
          draft.fields.splice(i, 1);
          if (delta) draft.fields.splice(i + delta, 0, f);
          renderFields(Math.min(i + delta, draft.fields.length - 1));
        };
        tools.append(button);
      }
    }
    top.append(tools);
    li.append(top);
    const grid = el("div", "field-card-grid");
    const input = el("input", "text-input");
    input.value = f.label;
    input.readOnly = !canEditDesignerLayer();
    input.oninput = () => {
      f.label = input.value;
      if (draftInheritLabels.delete(f.id)) {
        li.querySelector(".field-inherit-note")?.remove();
        refreshFieldProvenancePanel(f.id);
      }
      update();
    };
    const kind = el("select", "select-input");
    for (const k of FIELD_KINDS)
      kind.add(
        new Option(k[0].toUpperCase() + k.slice(1), k),
      );
    kind.value = f.kind;
    kind.disabled = !canEditDesignerLayer() || locks.kind;
    kind.onchange = () => onKindChange(f, kind.value);
    const toggle = el("label", "required-toggle", "Required");
    const box = el("input");
    box.type = "checkbox";
    if (locks.required && !baselineFieldForDraft(f, i)) f.required = false;
    box.checked = f.required;
    box.disabled = !canEditDesignerLayer() || locks.required;
    box.onchange = () => {
      f.required = box.checked;
      update();
    };
    toggle.prepend(box);
    grid.append(control("Label", input), control("Type", kind), toggle);
    if (f.kind === "choice") {
      const options = el("textarea", "text-input choice-options");
      options.rows = 4;
      options.readOnly = !canEditDesignerLayer();
      options.value = (f.options || []).join("\n");
      options.placeholder = "One option per line (2–30 unique values)";
      options.oninput = () => {
        let raw = options.value;
        if (locks.choiceBaselines) {
          raw = mergeLockedChoiceInput(raw, locks.choiceBaselines);
          if (raw !== options.value) options.value = raw;
          const extras = raw
            .split("\n")
            .slice(locks.choiceBaselines.length)
            .map((line) => line.trim())
            .filter(Boolean);
          f.options = [...locks.choiceBaselines, ...extras];
        } else {
          f.options = raw
            .split("\n")
            .map((line) => line.trim())
            .filter(Boolean);
        }
        update();
      };
      grid.append(control("Choices", options));
    }
    if (f.kind === "reference") {
      grid.append(
        el(
          "p",
          "field-hint",
          "Values store a positive record ID from this app. Use the live preview or Records to pick a row.",
        ),
      );
    }
    li.append(grid);
    if (f.id && draftInheritLabels.has(f.id)) {
      li.append(el("p", "field-inherit-note", "Inheriting label on save"));
    }
    list.append(li);
    if (i === focus) input.focus();
  });
  update();
}
for (const id of ["btn-add-field-top", "btn-add-field-bottom"])
  on(id, () => {
    if (!canEditDesignerLayer() || draft.fields.length >= 32) return;
    draft.fields.push({ label: "", kind: "text", required: false });
    renderFields(draft.fields.length - 1);
  });
$("form-title-input").oninput = (e) => {
  draft.title = e.target.value;
  update();
};
function fieldsValid(fields) {
  const labels = fields.map((f) => f.label.toLowerCase());
  if (
    fields.some((f) => !validLabel(f.label)) ||
    new Set(labels).size !== labels.length
  )
    return false;
  return fields.every(
    (f) => f.kind !== "choice" || validChoiceOptions(f.options),
  );
}
function displayValue(field, value) {
  if (value === null) return "—";
  if (field.kind === "reference") return "#" + value;
  if (field.kind === "checkbox") return value ? "Yes" : "No";
  return String(value);
}
const REF_SUGGEST_SIZE = 20;
function referenceInputValidity(input, required) {
  if (input.value === "") {
    input.setCustomValidity(required ? "Enter a record ID." : "");
    return;
  }
  const id = input.valueAsNumber;
  input.setCustomValidity(
    Number.isInteger(id) && id > 0
      ? ""
      : "Enter a positive whole record ID.",
  );
}
function tuneReferenceInput(input, required) {
  input.oninput = () => referenceInputValidity(input, required);
}
function fillRefDatalist(datalist, records, keepId) {
  datalist.replaceChildren();
  const seen = new Set();
  for (const rec of records) {
    seen.add(rec.id);
    const opt = el("option");
    opt.value = String(rec.id);
    opt.label = "#" + rec.id;
    datalist.append(opt);
  }
  if (
    keepId != null &&
    Number.isInteger(keepId) &&
    keepId > 0 &&
    !seen.has(keepId)
  ) {
    const opt = el("option");
    opt.value = String(keepId);
    opt.label = "#" + keepId;
    datalist.append(opt);
  }
}
function update() {
  dirty =
    JSON.stringify(draft) !==
      JSON.stringify(layerBaseline ?? formData(saved)) ||
    draftInheritLabels.size > 0;
  refreshFieldProvenanceDirtyNote();
  refreshLayerOverridesDirtyNote();
  const fields = draft.fields;
  const invalid = !fieldsValid(fields);
  alertBox(
    "form-title-error",
    validLabel(draft.title)
      ? ""
      : "Enter a title of 1–80 characters without outer spaces.",
  );
  alertBox(
    "fields-list-error",
    invalid
      ? "Use unique labels. Choice fields need 2–30 unique trimmed options (1–80 characters each)."
      : "",
  );
  text("ws-revision-pill", "REV " + draft.revision);
  text("ws-dirty-pill", dirty || catalogDirty ? "Unsaved" : "Saved");
  $("ws-dirty-pill").className =
    "status-pill status-" + (dirty || catalogDirty ? "dirty" : "saved");
  text("preview-state-badge", dirty ? "Draft" : "Saved");
  text("field-count-badge", fields.length + " / 32 fields");
  text("title-char-count", [...draft.title].length + " / 80");
  text("payload-size-meta", new Blob([JSON.stringify(draft)]).size + " bytes");
  for (const id of ["btn-add-field-top", "btn-add-field-bottom"])
    $(id).disabled = fields.length >= 32;
  show("btn-discard", dirty || catalogDirty);
  $("btn-save").disabled =
    !dirty ||
    invalid ||
    !validLabel(draft.title) ||
    !canEditDesignerLayer() ||
    !$("conflict-panel").hidden;
  text("preview-pane-heading", draft.title || "Untitled form");
  text("preview-subtitle", "* Required fields");
  show("preview-check-result", false);
  const preview = $("preview-fields");
  preview.replaceChildren();
  for (const f of fields) {
    const title = el(
      "span",
      "preview-label",
      (f.label || "Untitled field") + (f.required ? " *" : ""),
    );
  let input;
    if (f.kind === "choice") {
      const label = el("label", "preview-field");
      input = el("select", "select-input");
      input.required = f.required;
      for (const opt of f.options || [])
        input.add(new Option(opt, opt));
      label.append(title, input);
      preview.append(label);
      continue;
    }
    if (f.kind === "reference") {
      const label = el("label", "preview-field reference-picker");
      input = el("input", "text-input");
      input.type = "number";
      input.min = "1";
      input.step = "1";
      input.required = f.required;
      input.placeholder = "Record ID";
      label.append(title, input);
      preview.append(label);
      continue;
    }
    const label = el(
      "label",
      f.kind === "checkbox" ? "preview-checkbox-row" : "preview-field",
    );
    input = el("input", f.kind === "checkbox" ? "" : "text-input");
    input.type = f.kind;
    input.required = f.required;
    if (f.kind === "checkbox") label.append(input, title);
    else label.append(title, input);
    preview.append(label);
  }
  touchCatalog();
  if (latest) compare("draft", draft);
  if (coreReviewAssessment) {
    const wasStale = coreReviewStale;
    coreReviewRefreshStaleState();
    if (wasStale !== coreReviewStale) renderCoreReviewResults();
  }
}
$("preview-form").onsubmit = (e) => {
  e.preventDefault();
  const valid = e.target.checkValidity();
  alertBox(
    "preview-check-result",
    valid
      ? "Entries look good. Nothing was sent."
      : "Check required fields and input formats.",
  );
  if (!valid) e.target.reportValidity();
};
on("btn-preview-reset", () => {
  $("preview-form").reset();
  show("preview-check-result", false);
});
function compare(which, data) {
  const prefix = "compare-" + which + "-";
  text(prefix + "rev", "REV " + data.revision);
  text(prefix + "title", data.title);
  $(prefix + "fields").replaceChildren(
    ...data.fields.map((f) => {
      let extra = "";
      if (f.kind === "choice" && f.options)
        extra = " · " + f.options.join(", ");
      return el(
        "li",
        "compare-field-item",
        f.label + " · " + f.kind + extra + (f.required ? " *" : ""),
      );
    }),
  );
}
async function conflict(current) {
  show("conflict-panel", true);
  show("conflict-compare", false);
  show("btn-conflict-retry-fetch", true);
  $("btn-save").disabled = true;
  $("btn-conflict-rebase").disabled = true;
  text(
    "conflict-summary",
    "Compare both versions. Keeping your draft will replace the newer form only when you save again.",
  );
  if (current !== undefined) latest = current;
  else {
    try {
      latest = await request(designerFormRequestPath());
    } catch (e) {
      text(
        "conflict-summary",
        "Could not fetch the latest revision (" +
          (e.message || "request failed") +
          ").",
      );
      show("btn-conflict-retry-fetch", true);
      throw e;
    }
  }
  compare("server", latest);
  compare("draft", draft);
  show("conflict-compare", true);
  show("btn-conflict-retry-fetch", false);
  $("btn-conflict-rebase").disabled = false;
}
on("btn-conflict-retry-fetch", () => work(conflict));
on("btn-conflict-adopt", () => confirmLoss(load));
on("btn-conflict-rebase", () =>
  work(async () => {
    const local = draft;
    const localCatalog = catalogDirty ? catalogDraft : null;
    const localInheritLabels = new Set(draftInheritLabels);
    if (formIsBound()) {
      try {
        latest = await request(designerFormRequestPath());
        compare("server", latest);
        compare("draft", local);
        show("conflict-compare", true);
        show("btn-conflict-retry-fetch", false);
      } catch (e) {
        text(
          "conflict-summary",
          "Could not fetch the latest revision (" +
            (e.message || "request failed") +
            ").",
        );
        show("btn-conflict-retry-fetch", true);
        $("btn-conflict-rebase").disabled = true;
        $("btn-save").disabled = true;
        return;
      }
      const keptInherit = [...localInheritLabels].filter((id) =>
        local.fields.some((f) => f.id === id),
      );
      const refreshed = [];
      if (keptInherit.length > 0 && designerLayer) {
        const prevRev = saved.revision;
        const rebaseScope = [
          saved.user,
          saved.app,
          latest.revision,
          designerLayer,
        ].join("/");
        saved.revision = latest.revision;
        try {
          for (const id of keptInherit) {
            const prov = await request(
              "field-provenance?" +
                new URLSearchParams({ layer: designerLayer, field: id }),
            );
            const currentScope = [
              saved?.user,
              saved?.app,
              saved?.revision,
              designerLayer,
            ].join("/");
            if (currentScope !== rebaseScope) return;
            refreshed.push([id, prov]);
          }
        } catch (e) {
          saved.revision = prevRev;
          text(
            "conflict-summary",
            "Could not refresh inherited label after conflict (" +
              (e.message || "request failed") +
              "). Try keeping your draft again or reload.",
          );
          $("btn-save").disabled = true;
          $("btn-conflict-rebase").disabled = false;
          void loadLayerOverrides();
          return;
        }
      }
      show("conflict-panel", false);
      resetFieldProvenance();
      resetLayerOverrides();
      layerBaseline = structuredClone(formData(latest));
      saved.revision = latest.revision;
      if (latest.layers) saved.layers = latest.layers;
      draft = local;
      draft.revision = latest.revision;
      draftInheritLabels = new Set(keptInherit);
      const notices = [];
      for (const [id, prov] of refreshed) {
        const throughStep = (prov.steps || []).find(
          (s) => s.layer === designerLayer,
        );
        const draftField = draft.fields.find((f) => f.id === id);
        if (
          !draftField ||
          !prov.inherited_label ||
          throughStep?.label_override == null ||
          String(throughStep.label_override) === ""
        ) {
          draftInheritLabels.delete(id);
          if (draftField && prov.inherited_label) {
            draftField.label = prov.inherited_label.label;
          }
          notices.push(
            "Field " +
              id +
              " no longer has a local label override on " +
              designerLayer +
              ". Review your draft before saving.",
          );
        } else if (prov.inherited_label.label !== draftField.label) {
          draftField.label = prov.inherited_label.label;
          notices.push(
            'Inherited label changed to "' +
              prov.inherited_label.label +
              '" (from ' +
              prov.inherited_label.layer +
              "). Review your draft before saving.",
          );
        }
      }
      if (localCatalog) {
        catalogDraft = localCatalog;
        renderCatalog();
        touchCatalog();
      }
      $("form-title-input").value = draft.title;
      renderFields();
      update();
      void loadLayerOverrides();
      if (notices.length) alertBox("workspace-notice", notices.join(" "));
      return;
    }
    if (!latest) return;
    openForm(latest, catalogSaved);
    if (localCatalog) {
      catalogDraft = localCatalog;
      renderCatalog();
      touchCatalog();
    }
    draft = local;
    draft.revision = saved.revision;
    draftInheritLabels = new Set(
      [...localInheritLabels].filter((id) =>
        draft.fields.some((f) => f.id === id),
      ),
    );
    $("form-title-input").value = draft.title;
    renderFields();
  }),
);
on("btn-save", () =>
  work(async () => {
    try {
      const usedInheritLabels = formIsBound() && draftInheritLabels.size > 0;
      const payload = usedInheritLabels
        ? { ...draft, inherit_labels: [...draftInheritLabels] }
        : draft;
      const updated = await request(designerFormRequestPath(), payload);
      if (formIsBound(updated)) {
        saved = updated;
        if (!designerLayer) designerLayer = defaultDesignerLayer(saved.layers);
        if (usedInheritLabels) {
          resetFieldProvenance();
          resetLayerOverrides();
          const layerView = updated;
          const committedRevision = layerView.revision;
          saved = layerView;
          layerBaseline = structuredClone(formData(layerView));
          draft = structuredClone(layerBaseline);
          draftInheritLabels.clear();
          $("form-title-input").value = draft.title;
          dirty = false;
          latest = null;
          show("conflict-panel", false);
          renderLayerSelector();
          applyDesignerAccess();
          renderFields();
          update();
          let composedMatch = false;
          try {
            const composed = await request("form");
            if (composed.revision === committedRevision) {
              composedMatch = true;
              saved = {
                ...composed,
                layers: layerView.layers ?? composed.layers,
              };
            }
          } catch (_) {}
          if (historySnapshot) {
            if (composedMatch) renderHistoryCompare();
            else clearHistorySelectionUi();
          }
          renderCoreReviewVisibility();
          if (canShowCoreReview())
            void loadCoreReviewCatalog({ reimpact: false });
          else coreReviewLoadSeq++;
          void loadLayerOverrides();
        } else {
          await switchDesignerLayer(designerLayer);
        }
      } else openForm(updated, catalogSaved);
      alertBox("workspace-notice", "Revision " + saved.revision + " saved.");
    } catch (e) {
      if (
        e.status !== 409 ||
        e.message.includes("fields locked") ||
        (formIsBound() && e.message !== "form changed, reload before saving")
      ) throw e;
      await conflict();
    }
    await audit();
  }),
);
async function audit() {
  show("audit-error", false);
  try {
    const { events } = await request("audit");
    const tbody = $("audit-tbody");
    tbody.replaceChildren();
    for (const event of events) {
      const row = el("tr");
      for (const value of [
        new Date(event.at * 1000).toLocaleString(),
        event.user,
        event.action,
        event.target ?? "—",
        event.revision,
        event.ok ? "Success" : "Denied",
      ])
        row.append(el("td", "", String(value)));
      tbody.append(row);
    }
    show("audit-empty", !events.length);
  } catch (e) {
    if ([401, 412].includes(e.status)) failure(e);
    else alertBox("audit-error", "Could not load activity.");
  }
}
on("btn-refresh-audit", () => work(audit));

let recordDirty = false;
let activeRecordEditor = null;
let recordsAppliedQ = "";
const RECORDS_SORT_DEFAULT = { by: "id", dir: "desc" };
let recordsAppliedSort = { by: "id", dir: "desc" };
let recordsAppliedFilter = null;
let recordsAppliedViewId = null;
let recordsViewsList = [];
let recordsViewsScope = "";
let recordsViewSaveOpen = false;
let recordsLoadSeq = 0;
let recordsViewsLoadSeq = 0;
let appContext = null;
function canManageRecordsViews() {
  return !!(saved?.editable && appContext?.env === "DEV");
}
function clearRecordsAppliedView() {
  recordsAppliedViewId = null;
}
function recordsAppliedViewLabel() {
  if (!recordsAppliedViewId) return "None";
  const view = recordsViewsList.find((v) => v.id === recordsAppliedViewId);
  return view?.name ?? "None";
}
function recordsViewCreateBody(name) {
  const sort = recordsAppliedSort;
  const filter = normalizeRecordsFilter(recordsAppliedFilter);
  const body = {
    op: "create",
    name,
    q: recordsAppliedQ,
    sort: { by: sort.by, dir: sort.dir },
    filter: null,
  };
  if (filter) {
    body.filter = filter.blank
      ? { field: filter.field, blank: true }
      : { field: filter.field, value: filter.value };
  }
  return body;
}
async function ensureRecordsViewsLoaded() {
  const scope = reportScope();
  if (!saved || recordsViewsScope === scope) return;
  const seq = ++recordsViewsLoadSeq;
  const data = await request("views");
  if (seq !== recordsViewsLoadSeq || scope !== reportScope()) return;
  recordsViewsList = Array.isArray(data.views) ? data.views : [];
  recordsViewsScope = scope;
  if (
    recordsAppliedViewId &&
    !recordsViewsList.some((v) => v.id === recordsAppliedViewId)
  )
    recordsAppliedViewId = null;
}
function appendRecordsViewOptions(select) {
  const all = el("option", "", "All records");
  all.value = "";
  select.append(all);
  for (const view of recordsViewsList) {
    const label = view.valid ? view.name : view.name + " (needs update)";
    const opt = el("option", "", label);
    opt.value = String(view.id);
    if (!view.valid) opt.disabled = true;
    select.append(opt);
  }
  select.value = recordsAppliedViewId ? String(recordsAppliedViewId) : "";
}
function refreshRecordsViewsToolbar() {
  const toolbar = $("data-pane")?.querySelector(".data-toolbar");
  if (!toolbar) return;
  const existing = toolbar.querySelector(".records-views");
  mountRecordsViewsUi(toolbar, existing);
}
function mountRecordsViewsUi(toolbar, existing = null) {
  const viewsWrap = el("div", "records-views");
  const viewSelect = el("select", "");
  viewSelect.id = "records-view";
  viewSelect.setAttribute("aria-label", "Saved views");
  appendRecordsViewOptions(viewSelect);
  viewSelect.onchange = () => {
    const chosen = viewSelect.value;
    const previous = recordsAppliedViewId ? String(recordsAppliedViewId) : "";
    if (chosen === previous) return;
    if (!chosen) {
      viewSelect.value = previous;
      confirmLoss(async () => {
        await listRecords(1, "", { ...RECORDS_SORT_DEFAULT }, null, null);
      });
      return;
    }
    const view = recordsViewsList.find((v) => String(v.id) === chosen);
    if (!view?.valid) {
      viewSelect.value = previous;
      return;
    }
    viewSelect.value = previous;
    const sort =
      normalizeRecordsSort(view.sort) ?? { ...RECORDS_SORT_DEFAULT };
    const filter = normalizeRecordsFilter(view.filter);
    confirmLoss(async () => {
      await listRecords(1, view.q, sort, filter, view.id);
    });
  };
  viewsWrap.append(viewSelect);
  let focusNameInput = null;
  if (canManageRecordsViews()) {
    const saveBtn = button("Save view", () => {
      recordsViewSaveOpen = true;
      refreshRecordsViewsToolbar();
    });
    const delBtn = button("Delete view", () => {
      if (!recordsAppliedViewId) return;
      const targetId = recordsAppliedViewId;
      const view = recordsViewsList.find((v) => v.id === targetId);
      const label = view?.name ?? "this view";
      text("confirm-bar-message", 'Delete saved view "' + label + '"?');
      show("confirm-bar", true);
      on("btn-confirm-yes", () =>
        work(async () => {
          if (recordsAppliedViewId !== targetId) return;
          await request("views", { op: "delete", id: targetId });
          if (recordsAppliedViewId === targetId) clearRecordsAppliedView();
          recordsViewsScope = "";
          await ensureRecordsViewsLoaded();
          refreshRecordsViewsToolbar();
          await audit();
        }),
      );
      $("btn-confirm-no").focus();
    });
    delBtn.disabled = !recordsAppliedViewId;
    viewsWrap.append(saveBtn, delBtn);
    if (recordsViewSaveOpen) {
      const form = el("form", "view-save-form");
      const nameInput = el("input", "text-input");
      nameInput.id = "view-name";
      nameInput.maxLength = 60;
      nameInput.autocomplete = "off";
      nameInput.setAttribute("aria-label", "View name");
      const err = el("p", "view-error", "");
      err.setAttribute("role", "alert");
      err.hidden = true;
      const saveGo = el("button", "btn btn-sm btn-primary", "Save");
      saveGo.type = "submit";
      const cancel = el("button", "btn btn-sm btn-secondary", "Cancel");
      cancel.type = "button";
      cancel.onclick = () => {
        recordsViewSaveOpen = false;
        refreshRecordsViewsToolbar();
      };
      form.onsubmit = (e) => {
        e.preventDefault();
        err.hidden = true;
        err.textContent = "";
        work(async () => {
          try {
            const result = await request(
              "views",
              recordsViewCreateBody(nameInput.value),
            );
            recordsViewSaveOpen = false;
            recordsViewsScope = "";
            await ensureRecordsViewsLoaded();
            recordsAppliedViewId = result.id;
            refreshRecordsViewsToolbar();
            await audit();
          } catch (ex) {
            if ([409, 422].includes(ex.status)) {
              err.textContent = ex.message || "Could not save view.";
              err.hidden = false;
              return;
            }
            throw ex;
          }
        });
      };
      form.append(nameInput, saveGo, cancel, err);
      viewsWrap.append(form);
      focusNameInput = nameInput;
    }
  }
  if (existing) existing.replaceWith(viewsWrap);
  else toolbar.append(viewsWrap);
  if (focusNameInput) focusNameInput.focus();
}
let reportLoadSeq = 0;
let reportCsvSeq = 0;
let reportDisplayedQ = "";
let reportReturnFocus = null;
const REPORT_CSV_FILENAME = /^[a-z0-9-]+-records-r[0-9]+\.csv$/;
function reportScope() {
  return saved ? saved.user + "/" + saved.app : "";
}
function normalizeRecordsSort(sort) {
  if (!sort) return null;
  let by = sort.by;
  if (by === "id") by = "id";
  else if (typeof by === "string" && /^\d+$/.test(by)) by = Number(by);
  else if (typeof by !== "number") return null;
  return { by, dir: sort.dir === "asc" ? "asc" : "desc" };
}
function recordsSortQuery(sort) {
  const out = {};
  if (sort.by !== "id" || sort.dir !== "desc") {
    out.sort = String(sort.by);
    out.dir = sort.dir;
  }
  return out;
}
function normalizeRecordsFilter(filter) {
  if (filter === null || filter === undefined) return null;
  if (typeof filter !== "object") return null;
  const field = filter.field;
  if (typeof field !== "number" || !Number.isInteger(field) || field < 0)
    return null;
  if (filter.blank === true) return { field, blank: true };
  if (!("value" in filter)) return null;
  const value = filter.value;
  if (value === true || value === false) return { field, value };
  if (typeof value === "string") return { field, value };
  return null;
}
function recordsFilterQuery(filter) {
  const normalized = normalizeRecordsFilter(filter);
  if (!normalized) return {};
  const out = { field: String(normalized.field) };
  if (normalized.blank) out.blank = "true";
  else if (normalized.value === true) out.value = "true";
  else if (normalized.value === false) out.value = "false";
  else out.value = normalized.value;
  return out;
}
function recordsFilterMeta(filter, fields) {
  const normalized = normalizeRecordsFilter(filter);
  if (!normalized) return "None";
  const field = fields?.[normalized.field];
  const label = field?.label ?? String(normalized.field);
  if (normalized.blank) return label + ": Blank";
  if (field?.kind === "checkbox")
    return label + ": " + (normalized.value ? "Yes" : "No");
  return label + ": " + String(normalized.value);
}
function summaryEntryFilter(fieldIndex, entry, kind) {
  if (entry.value === "(other)") return null;
  if (entry.value === null) return { field: fieldIndex, blank: true };
  if (kind === "checkbox") return { field: fieldIndex, value: !!entry.value };
  return { field: fieldIndex, value: String(entry.value) };
}
function summaryFilterActive(filter, fieldIndex, entry, kind) {
  const normalized = normalizeRecordsFilter(filter);
  if (!normalized || normalized.field !== fieldIndex) return false;
  if (entry.value === "(other)") return false;
  if (entry.value === null) return !!normalized.blank;
  if (kind === "checkbox") return normalized.value === !!entry.value;
  if (normalized.blank) return false;
  return normalized.value === entry.value;
}
function recordsListQuery(page, q, sort, filter = recordsAppliedFilter) {
  return {
    page: String(page),
    q,
    ...recordsSortQuery(sort),
    ...recordsFilterQuery(filter),
  };
}
function reportListQuery(q, sort, filter = recordsAppliedFilter) {
  return { q, ...recordsSortQuery(sort), ...recordsFilterQuery(filter) };
}
function sortColumnLabel(by, fields = saved?.fields) {
  if (by === "id") return "ID";
  return fields?.[by]?.label ?? String(by);
}
function recordsSortMeta(sort, fields) {
  if (sort.by === "id" && sort.dir === "desc") return "Newest first";
  const dirWord = sort.dir === "asc" ? "ascending" : "descending";
  return "Sorted by " + sortColumnLabel(sort.by, fields) + " (" + dirWord + ")";
}
function headerAriaSort(sort, columnBy) {
  const active = sort.by === columnBy;
  if (!active) return "none";
  return sort.dir === "asc" ? "ascending" : "descending";
}
function nextRecordsSort(sort, columnBy) {
  if (sort.by === columnBy)
    return { by: columnBy, dir: sort.dir === "asc" ? "desc" : "asc" };
  return { by: columnBy, dir: "asc" };
}
function appendSortHeader(row, label, columnBy, sort, onSort) {
  const th = el("th", "");
  th.scope = "col";
  th.setAttribute("aria-sort", headerAriaSort(sort, columnBy));
  const btn = el("button", "sort-button", label);
  btn.type = "button";
  btn.onclick = () => onSort(columnBy);
  th.append(btn);
  row.append(th);
}
function clearReportStatus() {
  const status = $("report-status");
  if (!status) return;
  status.hidden = true;
  status.textContent = "";
}
function showReportStatus(message) {
  const status = $("report-status");
  if (!status) return;
  status.textContent = message;
  status.hidden = !message;
}
const SVG_NS = "http://www.w3.org/2000/svg";
function summaryPercent(count, total) {
  return total === 0 ? 0 : Math.round((count * 100) / total);
}
function summaryValueLabel(value, kind) {
  if (value === null) return "Blank";
  if (value === "(other)") return "Other";
  if (kind === "checkbox") return value ? "Yes" : "No";
  return String(value);
}
function summaryValueMuted(value) {
  return value === null || value === "(other)";
}
function clearReportSummary() {
  $("record-report")?.querySelector(".report-summary")?.remove();
}
function renderReportSummary(data) {
  const panel = $("record-report");
  if (!panel) return;
  clearReportSummary();
  if (!data.fields?.length) return;
  const section = el("section", "report-summary");
  const heading = el("h2", "summary-heading", "Summary");
  heading.id = "report-summary-heading";
  section.setAttribute("aria-labelledby", "report-summary-heading");
  section.append(
    heading,
    el("p", "summary-total", data.total + " matching records"),
  );
  const barRow = 8;
  for (const field of data.fields) {
    const fieldBox = el("div", "summary-field");
    fieldBox.append(el("h3", "summary-label", field.label));
    const n = field.counts.length;
    const svg = document.createElementNS(SVG_NS, "svg");
    svg.setAttribute("class", "summary-bars");
    svg.setAttribute("viewBox", "0 0 100 " + n * barRow);
    svg.setAttribute("role", "img");
    const ariaParts = [];
    for (let i = 0; i < field.counts.length; i++) {
      const entry = field.counts[i];
      const label = summaryValueLabel(entry.value, field.kind);
      const pct = summaryPercent(entry.count, data.total);
      ariaParts.push(label + ": " + entry.count + ", " + pct + "%");
      const g = document.createElementNS(SVG_NS, "g");
      g.setAttribute("class", "summary-bar");
      const y = String(i * barRow);
      const track = document.createElementNS(SVG_NS, "rect");
      track.setAttribute("class", "summary-track");
      track.setAttribute("x", "0");
      track.setAttribute("y", y);
      track.setAttribute("width", "100");
      track.setAttribute("height", "6");
      const fill = document.createElementNS(SVG_NS, "rect");
      fill.setAttribute(
        "class",
        "summary-fill" +
          (summaryValueMuted(entry.value) ? " summary-fill--muted" : ""),
      );
      fill.setAttribute("x", "0");
      fill.setAttribute("y", y);
      fill.setAttribute("width", String(pct));
      fill.setAttribute("height", "6");
      g.append(track, fill);
      svg.append(g);
    }
    svg.setAttribute("aria-label", field.label + ": " + ariaParts.join("; "));
    const legend = el("ul", "summary-legend");
    for (const entry of field.counts) {
      const item = el(
        "li",
        "summary-item" +
          (summaryValueMuted(entry.value) ? " summary-item--muted" : ""),
      );
      const valueLabel = summaryValueLabel(entry.value, field.kind);
      const countLabel =
        entry.count + " · " + summaryPercent(entry.count, data.total) + "%";
      const nextFilter = summaryEntryFilter(field.index, entry, field.kind);
      if (nextFilter) {
        const btn = el("button", "summary-filter");
        btn.append(el("span", "summary-value", valueLabel));
        btn.type = "button";
        btn.setAttribute(
          "aria-pressed",
          summaryFilterActive(
            recordsAppliedFilter,
            field.index,
            entry,
            field.kind,
          )
            ? "true"
            : "false",
        );
        btn.onclick = () => work(() => applyOpenReportFilter(nextFilter));
        item.append(
          btn,
          el("span", "summary-count", countLabel),
        );
      } else {
        item.append(
          el("span", "summary-value", valueLabel),
          el("span", "summary-count", countLabel),
        );
      }
      legend.append(item);
    }
    fieldBox.append(svg, legend);
    section.append(fieldBox);
  }
  panel.querySelector(".report-scroll").before(section);
}
function renderReportSummaryError(message) {
  const panel = $("record-report");
  if (!panel) return;
  clearReportSummary();
  const section = el("section", "report-summary");
  const heading = el("h2", "summary-heading", "Summary");
  heading.id = "report-summary-heading";
  section.setAttribute("aria-labelledby", "report-summary-heading");
  section.append(heading, el("p", "summary-error", message));
  panel.querySelector(".report-scroll").before(section);
}
async function fetchReportSummary(q, seq, scope, filter = recordsAppliedFilter) {
  try {
    const data = await request(
      "report/summary?" +
        new URLSearchParams({ q, ...recordsFilterQuery(filter) }),
    );
    if (seq !== reportLoadSeq || scope !== reportScope() || data.app !== saved.app)
      return;
    renderReportSummary(data);
  } catch (e) {
    if (seq !== reportLoadSeq || scope !== reportScope()) return;
    if ([401, 412].includes(e.status)) return;
    renderReportSummaryError(
      e.message || "Could not load the summary. Please retry.",
    );
  }
}
function resetReportPanel() {
  reportLoadSeq++;
  reportCsvSeq++;
  reportDisplayedQ = "";
  document.body.classList.remove("report-open");
  const panel = $("record-report");
  if (!panel) return;
  panel.hidden = true;
  panel.querySelector(".report-meta")?.replaceChildren();
  clearReportSummary();
  panel.querySelector(".report-scroll")?.replaceChildren();
  clearReportStatus();
  const printBtn = $("btn-report-print");
  if (printBtn) printBtn.disabled = true;
  const csvBtn = $("btn-report-csv");
  if (csvBtn) csvBtn.disabled = true;
}
function reportCsvFilenameFromDisposition(header) {
  if (!header) return "records.csv";
  const quoted = header.match(/filename\*?=(?:UTF-8''|")?([^";\n]+)/i);
  const raw = quoted?.[1]?.replace(/^"|"$/g, "").trim();
  if (raw && REPORT_CSV_FILENAME.test(raw)) return raw;
  return "records.csv";
}
async function downloadReportCsv() {
  const csvBtn = $("btn-report-csv");
  if (csvBtn?.disabled) return;
  if (!saved || !appContext || $("record-report")?.hidden) return;
  const seq = ++reportCsvSeq;
  const scope = reportScope();
  const q = reportDisplayedQ;
  clearReportStatus();
  const headers = {
    "X-Formalys-Scope": saved.user + "/" + saved.app,
    "X-Formalys-Form-Revision": String(saved.revision),
  };
  try {
    const response = await fetch(
      "/api/report.csv?" +
        new URLSearchParams(reportListQuery(q, recordsAppliedSort)),
      { headers, cache: "no-store", credentials: "same-origin" },
    );
    if (
      seq !== reportCsvSeq ||
      scope !== reportScope() ||
      $("record-report")?.hidden
    )
      return;
    const contentType = (response.headers.get("Content-Type") || "").toLowerCase();
    if (!response.ok || !contentType.startsWith("text/csv")) {
      const result = await response.json().catch(() => ({}));
      throw Object.assign(
        new Error(result.error || "Could not download the CSV. Please retry."),
        { status: response.status },
      );
    }
    const blob = await response.blob();
    if (
      seq !== reportCsvSeq ||
      scope !== reportScope() ||
      $("record-report")?.hidden
    )
      return;
    const filename = reportCsvFilenameFromDisposition(
      response.headers.get("Content-Disposition"),
    );
    const url = URL.createObjectURL(blob);
    const link = el("a");
    link.href = url;
    link.download = filename;
    document.body.append(link);
    link.click();
    link.remove();
    URL.revokeObjectURL(url);
  } catch (e) {
    if (
      seq !== reportCsvSeq ||
      scope !== reportScope() ||
      $("record-report")?.hidden
    )
      return;
    if ([401, 412].includes(e.status)) return failure(e);
    const message =
      e.status === 413
        ? e.message ||
          "Too many matching records for one report. Narrow your search and try again."
        : e.message || "Could not download the CSV. Please retry.";
    showReportStatus(message);
  }
}
function closeReport() {
  let focus = reportReturnFocus;
  reportReturnFocus = null;
  resetReportPanel();
  // A sort or filter applied from the report rebuilds the Records list, so
  // the button that opened the report may be gone; use the current one.
  if (focus && !focus.isConnected)
    focus = [...($("data-pane")?.querySelectorAll("button") ?? [])].find(
      (b) => b.textContent === "Report",
    );
  if (focus && typeof focus.focus === "function") focus.focus();
}
function reportMeta(term, value) {
  const dt = el("dt", "", term);
  const dd = el("dd", "", value);
  return [dt, dd];
}
function renderReportTable(data) {
  const scroll = $("record-report").querySelector(".report-scroll");
  const table = el("table", "report-table");
  const head = table.createTHead().insertRow();
  const sort = recordsAppliedSort;
  const onSort = (columnBy) => work(() => resortOpenReport(columnBy));
  appendSortHeader(head, "ID", "id", sort, onSort);
  data.fields.forEach((field, i) =>
    appendSortHeader(head, field.label, i, sort, onSort),
  );
  const body = table.createTBody();
  for (const record of data.rows) {
    const tr = body.insertRow();
    const cells = [
      { label: "ID", value: displayValue({ kind: "text" }, record.id) },
      ...data.fields.map((field, i) => ({
        label: field.label,
        value: displayValue(field, record.values[i]),
      })),
    ];
    for (const cell of cells) {
      const td = tr.insertCell();
      td.dataset.label = cell.label;
      td.textContent = cell.value;
    }
  }
  scroll.append(table);
}
function renderReportView(data, q) {
  const meta = $("record-report").querySelector(".report-meta");
  meta.replaceChildren(
    ...reportMeta("Application", data.app),
    ...reportMeta("Environment", appContext?.env ?? "—"),
    ...reportMeta("Form title", data.title),
    ...reportMeta("Revision", "REV " + data.revision),
    ...reportMeta("Filter", q ? q : "(all)"),
    ...reportMeta(
      "Field filter",
      recordsFilterMeta(data.filter ?? recordsAppliedFilter, data.fields),
    ),
    ...reportMeta("Sort", recordsSortMeta(recordsAppliedSort, data.fields)),
    ...reportMeta("View", recordsAppliedViewLabel()),
    ...reportMeta("Count", String(data.rows.length)),
  );
  const scroll = $("record-report").querySelector(".report-scroll");
  scroll.replaceChildren();
  if (!data.rows.length) {
    const empty = el(
      "p",
      "report-empty",
      q ? "No matching records." : "No records yet.",
    );
    scroll.append(empty);
    return true;
  }
  renderReportTable(data);
  return true;
}
function renderReportFailure(message, className = "report-empty") {
  const meta = $("record-report").querySelector(".report-meta");
  meta.replaceChildren();
  const scroll = $("record-report").querySelector(".report-scroll");
  scroll.replaceChildren(el("p", className, message));
}
async function reloadOpenReportAfterList(filterQ, seq, scope) {
  void fetchReportSummary(filterQ, seq, scope);
  const data = await request(
    "report?" +
      new URLSearchParams(reportListQuery(filterQ, recordsAppliedSort)),
  );
  if (seq !== reportLoadSeq || scope !== reportScope()) return;
  if (data.app !== saved.app) return;
  recordsAppliedSort = normalizeRecordsSort(data.sort) ?? recordsAppliedSort;
  reportDisplayedQ = filterQ;
  const ready = renderReportView(data, filterQ);
  $("btn-report-print").disabled = !ready;
  $("btn-report-csv").disabled = !ready;
}
async function applyOpenReportFilter(nextFilter) {
  if (!saved || !appContext || $("record-report")?.hidden) return;
  const seq = reportLoadSeq;
  const scope = reportScope();
  const filterQ = reportDisplayedQ;
  if (recordDirty || importPreview || csvImportPreview) {
    showReportStatus(
      "Save or discard your open record or import before changing the filter.",
    );
    return;
  }
  clearReportStatus();
  try {
    const listSeq = recordsLoadSeq + 1;
    await listRecords(1, filterQ, recordsAppliedSort, nextFilter, null);
    if (recordsLoadSeq !== listSeq) return;
    if (seq !== reportLoadSeq || scope !== reportScope()) return;
    await reloadOpenReportAfterList(filterQ, seq, scope);
  } catch (e) {
    if (seq !== reportLoadSeq || scope !== reportScope()) return;
    if ([401, 412].includes(e.status)) return failure(e);
    const message =
      e.status === 413
        ? e.message ||
          "Too many matching records for one report. Narrow your search and try again."
        : e.message || "Could not load the report. Please retry.";
    renderReportFailure(message, "report-empty");
    $("btn-report-print").disabled = true;
    $("btn-report-csv").disabled = true;
  }
}
async function resortOpenReport(columnBy) {
  if (!saved || !appContext || $("record-report")?.hidden) return;
  const next = nextRecordsSort(recordsAppliedSort, columnBy);
  const seq = ++reportLoadSeq;
  const scope = reportScope();
  const filterQ = reportDisplayedQ;
  // Re-sorting reloads the Records list, which would drop an open record
  // edit or import preview; the confirm bar is hidden behind the report.
  if (recordDirty || importPreview || csvImportPreview) {
    showReportStatus(
      "Save or discard your open record or import before changing the sort.",
    );
    return;
  }
  clearReportStatus();
  try {
    // Re-sort the Records list first so the list, the report and the CSV
    // always share one applied sort (the contract's single source of truth).
    const listSeq = recordsLoadSeq + 1;
    await listRecords(1, filterQ, next, recordsAppliedFilter, null);
    if (recordsLoadSeq !== listSeq) return;
    if (seq !== reportLoadSeq || scope !== reportScope()) return;
    await reloadOpenReportAfterList(filterQ, seq, scope);
  } catch (e) {
    if (seq !== reportLoadSeq || scope !== reportScope()) return;
    if ([401, 412].includes(e.status)) return failure(e);
    const message =
      e.status === 413
        ? e.message ||
          "Too many matching records for one report. Narrow your search and try again."
        : e.message || "Could not load the report. Please retry.";
    renderReportFailure(message, "report-empty");
    $("btn-report-print").disabled = true;
    $("btn-report-csv").disabled = true;
  }
}
async function openRecordReport(q) {
  if (!saved || !appContext) return;
  reportReturnFocus = document.activeElement;
  const seq = ++reportLoadSeq;
  const scope = reportScope();
  resetReportPanel();
  reportLoadSeq = seq;
  $("btn-report-print").disabled = true;
  $("btn-report-csv").disabled = true;
  const filterQ = q ?? recordsAppliedQ;
  const filterSort = recordsAppliedSort;
  const filterSnap = recordsAppliedFilter;
  void fetchReportSummary(filterQ, seq, scope, filterSnap);
  try {
    const data = await request(
      "report?" +
        new URLSearchParams(reportListQuery(filterQ, filterSort, filterSnap)),
    );
    if (seq !== reportLoadSeq || scope !== reportScope()) return;
    if (data.app !== saved.app) return;
    recordsAppliedSort = normalizeRecordsSort(data.sort) ?? filterSort;
    document.body.classList.add("report-open");
    $("record-report").hidden = false;
    reportDisplayedQ = filterQ;
    const ready = renderReportView(data, filterQ);
    $("btn-report-print").disabled = !ready;
    $("btn-report-csv").disabled = !ready;
    $("btn-report-close").focus();
  } catch (e) {
    if (seq !== reportLoadSeq || scope !== reportScope()) return;
    if ([401, 412].includes(e.status)) return failure(e);
    document.body.classList.add("report-open");
    $("record-report").hidden = false;
    reportDisplayedQ = "";
    const message =
      e.status === 413
        ? e.message ||
          "Too many matching records for one report. Narrow your search and try again."
        : e.message || "Could not load the report. Please retry.";
    renderReportFailure(message, "report-empty");
    $("btn-report-print").disabled = true;
    $("btn-report-csv").disabled = true;
    $("btn-report-close").focus();
  }
}
function resetData() {
  recordDirty = false;
  activeRecordEditor = null;
  importPreview = null;
  csvImportPreview = null;
  $("data-pane").replaceChildren();
}
function switchPane(name) {
  if (name !== "members") issuedMemberKey = null;
  reportReturnFocus = null;
  resetReportPanel();
  for (const tab of ["designer", "records", "members"])
    $("tab-" + tab).setAttribute("aria-pressed", String(tab === name));
  const designer = name === "designer";
  show("designer-pane", designer);
  show("design-actions", designer);
  show("data-pane", !designer);
  show("readonly-banner", designer && !canEditDesignerLayer());
  show("conflict-panel", false);
  show("ws-dirty-pill", designer);
}
on("tab-designer", () => {
  if ($("designer-pane").hidden) confirmLoss(load);
});
for (const name of ["records", "members"])
  on("tab-" + name, () =>
    confirmLoss(async () => {
      const [current, catalog] = await Promise.all([
        request("form"),
        request("catalog"),
      ]);
      openForm(current, catalog);
      switchPane(name);
      if (name === "records") await listRecords();
      else await members();
    }),
  );
function button(label, fn, style = "secondary") {
  const b = el("button", "btn btn-sm btn-" + style, label);
  b.type = "button";
  b.onclick = fn;
  return b;
}
function table(headers) {
  const box = el("div", "data-scroll");
  box.tabIndex = 0;
  box.setAttribute("role", "region");
  box.setAttribute("aria-label", "Scrollable results");
  const table = el("table", "data-table");
  const head = table.createTHead().insertRow();
  for (const heading of headers) {
    const th = el("th", "", heading);
    th.scope = "col";
    head.append(th);
  }
  box.append(table);
  $("data-pane").append(box);
  return table.createTBody();
}
function row(body, values) {
  const tr = body.insertRow();
  for (const value of values)
    tr.insertCell().textContent = value === null ? "—" : String(value);
  return tr;
}
function downloadJson(filename, data) {
  const a = el("a");
  a.href = URL.createObjectURL(
    new Blob([JSON.stringify(data, null, 2)], {
      type: "application/json",
    }),
  );
  a.download = filename;
  a.click();
  URL.revokeObjectURL(a.href);
}
function setCsvImportError(panel, message) {
  const box = panel.querySelector(".csv-import-error");
  if (!box) return;
  box.textContent = message || "";
  box.hidden = !message;
}
function transferPanel(canImport) {
  const panel = el("section", "transfer-panel");
  panel.append(
    el("h2", "section-subheading", "Transfer"),
    el(
      "p",
      "body-copy",
      "Export this app’s records as JSON, or import a matching package after preview.",
    ),
  );
  const actions = el("div", "transfer-actions");
  actions.append(
    button("Download export", () =>
      work(async () => {
        const pkg = await request("export");
        downloadJson(saved.app + "-export.json", pkg);
        alertBox("workspace-notice", "Export downloaded.");
      }),
    ),
  );
  if (canImport) {
    const file = el("input", "text-input");
    file.type = "file";
    file.accept = "application/json,.json";
    file.setAttribute("aria-label", "Import package file");
    const previewBtn = button("Preview import", () =>
      work(async () => {
        const picked = file.files?.[0];
        if (!picked) throw new Error("Choose an import file first.");
        const text = await picked.text();
        const pkg = JSON.parse(text);
        csvImportPreview = null;
        renderCsvImportPreview(panel, null);
        setCsvImportError(panel, "");
        importPreview = {
          package: pkg,
          ...(await request("import", { package: pkg })),
        };
        renderImportPreview(panel, importPreview);
      }),
    );
    actions.append(control("Import file", file), previewBtn);
    const csvControls = el("div", "csv-import-controls");
    const csvFile = el("input", "text-input");
    csvFile.type = "file";
    csvFile.accept = ".csv,text/csv";
    csvFile.setAttribute("aria-label", "Import records CSV");
    csvFile.onchange = () => {
      csvImportPreview = null;
      renderCsvImportPreview(panel, null);
      setCsvImportError(panel, "");
    };
    const csvError = el("p", "csv-import-error");
    csvError.setAttribute("role", "alert");
    csvError.hidden = true;
    csvError.textContent = "";
    const csvPreviewHost = el("div", "csv-import-preview");
    csvControls.append(
      csvFile,
      button("Preview CSV import", () =>
        work(async () => {
          csvImportPreview = null;
          renderCsvImportPreview(panel, null);
          setCsvImportError(panel, "");
          const picked = csvFile.files?.[0];
          if (!picked) {
            setCsvImportError(panel, "Choose a CSV file first.");
            return;
          }
          if (picked.size > 24000) {
            setCsvImportError(
              panel,
              "CSV file is larger than 24000 bytes.",
            );
            return;
          }
          const csv = await picked.text();
          try {
            const res = await request("import-csv", { csv, token: null });
            importPreview = null;
            renderImportPreview(panel, null);
            csvImportPreview = {
              token: res.token,
              csv,
              count: res.count,
              ignoredIdColumn: !!res.ignored_id_column,
            };
            renderCsvImportPreview(panel, csvImportPreview);
          } catch (e) {
            if ([409, 413, 422].includes(e.status)) {
              setCsvImportError(panel, e.message);
              return;
            }
            throw e;
          }
        }),
      ),
      csvError,
      csvPreviewHost,
    );
    panel.append(actions, csvControls);
  } else panel.append(actions);
  const previewHost = el("div", "transfer-import-preview");
  panel.append(previewHost);
  return panel;
}
function renderCsvImportPreview(panel, preview) {
  const host = panel.querySelector(".csv-import-preview");
  if (!host) return;
  host.replaceChildren();
  if (!preview) return;
  const count = preview.count;
  host.append(
    el(
      "p",
      "body-copy",
      "CSV ready: " +
        count +
        (count === 1 ? " record" : " records") +
        " to add" +
        (preview.ignoredIdColumn ? " (ID column ignored)" : ""),
    ),
  );
  const actions = el("div", "transfer-actions");
  actions.append(
    button(
      "Apply CSV import",
      () =>
        work(async () => {
          const active = csvImportPreview;
          if (!active) return;
          setCsvImportError(panel, "");
          try {
            const res = await request("import-csv", {
              csv: active.csv,
              token: active.token,
            });
            csvImportPreview = null;
            renderCsvImportPreview(panel, null);
            setCsvImportError(panel, "");
            await listRecords(1, "", { ...RECORDS_SORT_DEFAULT }, null, null);
            alertBox(
              "workspace-notice",
              "Imported " +
                res.imported +
                (res.imported === 1 ? " record" : " records") +
                " from CSV.",
            );
            await audit();
          } catch (e) {
            if ([409, 413, 422].includes(e.status)) {
              setCsvImportError(panel, e.message);
              if (e.status === 409 || e.status === 422) {
                csvImportPreview = null;
                renderCsvImportPreview(panel, null);
              }
              return;
            }
            throw e;
          }
        }),
      "primary",
    ),
    button("Cancel CSV import", () => {
      csvImportPreview = null;
      renderCsvImportPreview(panel, null);
      setCsvImportError(panel, "");
    }),
  );
  host.append(actions);
}
function renderImportPreview(panel, preview) {
  const host = panel.querySelector(".transfer-import-preview");
  host.replaceChildren();
  if (!preview) return;
  host.append(
    el(
      "p",
      "body-copy",
      "Preview: " +
        preview.count +
        " row(s) ready to append. Confirm to apply this package.",
    ),
  );
  const actions = el("div", "transfer-actions");
  actions.append(
    button(
      "Confirm import",
      () =>
        work(async () => {
          await request("import", {
            package: preview.package,
            token: preview.token,
          });
          importPreview = null;
          host.replaceChildren();
          alertBox(
            "workspace-notice",
            "Imported " + preview.count + " record(s).",
          );
          await listRecords();
          await audit();
        }),
      "primary",
    ),
    button("Cancel import", () => {
      importPreview = null;
      host.replaceChildren();
    }),
  );
  host.append(actions);
}
function appendMemberKeyBox(pane) {
  if (!issuedMemberKey) return;
  const box = el("div", "member-key-box");
  box.setAttribute("role", "status");
  const kindWord = issuedMemberKey.kind === "created" ? "created" : "rotated";
  box.append(
    el(
      "p",
      "",
      'Access key for viewer "' +
        issuedMemberKey.user +
        '" (' +
        kindWord +
        "). Copy this access key now. It will not be shown again.",
    ),
  );
  const code = el("code", "member-key-value");
  code.textContent = issuedMemberKey.key;
  box.append(code);
  if (navigator.clipboard?.writeText) {
    box.append(
      button("Copy key", () =>
        navigator.clipboard
          .writeText(issuedMemberKey.key)
          .catch(() =>
            alertBox(
              "workspace-error",
              "Copy failed. Select the key and copy it manually.",
            ),
          ),
      ),
    );
  }
  box.append(
    button("Dismiss", () => {
      issuedMemberKey = null;
      box.remove();
    }),
  );
  pane.prepend(box);
}
async function members() {
  const result = await request("members");
  resetData();
  const pane = $("data-pane");
  const toolbar = el("div", "data-toolbar");
  const heading =
    catalogSaved?.menu.find((m) => m.id === "members")?.label || "App Admin";
  toolbar.append(
    el("h2", "", heading),
    button("Refresh", () => work(members)),
  );
  pane.append(
    toolbar,
    el(
      "p",
      "body-copy",
      result.manageable
        ? "Grant existing viewers permission to create, change and delete records in this app."
        : "Permissions are read only in this environment.",
    ),
  );
  if (result.manageable) {
    const createForm = el("form", "member-create-form");
    const userInput = el("input", "text-input");
    userInput.id = "member-user";
    userInput.maxLength = 48;
    userInput.autocomplete = "off";
    userInput.placeholder = "username (e.g. jane)";
    userInput.setAttribute("aria-label", "New viewer username");
    const editorLabel = el("label", "");
    const editorInput = el("input", "");
    editorInput.id = "member-editor";
    editorInput.type = "checkbox";
    editorLabel.append(editorInput, "Allow record editing");
    const submit = el("button", "btn btn-primary", "Add viewer");
    submit.type = "submit";
    const memberError = el("p", "member-error");
    memberError.setAttribute("role", "alert");
    memberError.hidden = true;
    memberError.textContent = "";
    const showMemberError = (message) => {
      memberError.textContent = message;
      memberError.hidden = !message;
    };
    createForm.onsubmit = (e) => {
      e.preventDefault();
      showMemberError("");
      work(async () => {
        try {
          const res = await request("members/manage", {
            op: "create",
            user: userInput.value.trim(),
            editor: editorInput.checked,
          });
          issuedMemberKey = {
            user: res.user,
            key: res.key,
            kind: "created",
          };
          await members();
          await audit();
        } catch (ex) {
          if ([403, 409, 422].includes(ex.status)) {
            showMemberError(ex.message);
            return;
          }
          throw ex;
        }
      });
    };
    createForm.append(userInput, editorLabel, submit, memberError);
    pane.append(createForm);
  }
  const body = table(["User", "App role", "Record access", "Actions"]);
  for (const m of result.members) {
    const tr = row(body, [
      m.user,
      m.role,
      result.manageable && (m.editor || m.role === "designer")
        ? "Edit"
        : "View",
    ]);
    const cell = tr.insertCell();
    if (result.manageable && m.role === "viewer" && m.user !== saved.user) {
      const actions = el("div", "member-row-actions");
      const label = m.editor ? "Revoke editing" : "Grant editing";
      actions.append(
        button(label, () =>
          work(async () => {
            if (
              !window.confirm(
                label + " for " + m.user + " in " + saved.app + "?",
              )
            )
              return;
            await request("members", { user: m.user, editor: !m.editor });
            await members();
            await audit();
          }),
        ),
      );
      const targetUser = m.user;
      actions.append(
        button("Rotate key", () => {
          text(
            "confirm-bar-message",
            'Rotate access key for "' +
              targetUser +
              '"? Active sessions will be signed out.',
          );
          show("confirm-bar", true);
          on("btn-confirm-yes", () =>
            work(async () => {
              const res = await request("members/manage", {
                op: "rotate",
                user: targetUser,
              });
              issuedMemberKey = {
                user: res.user,
                key: res.key,
                kind: "rotated",
              };
              await members();
              await audit();
            }),
          );
          $("btn-confirm-no").focus();
        }),
        button("Remove", () => {
          text(
            "confirm-bar-message",
            'Remove viewer "' +
              targetUser +
              '"? Active sessions will be signed out.',
          );
          show("confirm-bar", true);
          on("btn-confirm-yes", () =>
            work(async () => {
              await request("members/manage", {
                op: "remove",
                user: targetUser,
              });
              if (issuedMemberKey?.user === targetUser) issuedMemberKey = null;
              await members();
              alertBox(
                "workspace-notice",
                'Removed viewer "' + targetUser + '".',
              );
              await audit();
            }),
          );
          $("btn-confirm-no").focus();
        }),
      );
      cell.append(actions);
    }
  }
  appendMemberKeyBox(pane);
}
async function listRecords(
  page = 1,
  q = recordsAppliedQ,
  sort = recordsAppliedSort,
  filter = recordsAppliedFilter,
  commitViewId = undefined,
) {
  const seq = ++recordsLoadSeq;
  const scope = reportScope();
  await ensureRecordsViewsLoaded();
  if (seq !== recordsLoadSeq || scope !== reportScope()) return;
  const result = await request(
    "records?" + new URLSearchParams(recordsListQuery(page, q, sort, filter)),
  );
  if (seq !== recordsLoadSeq || scope !== reportScope()) return;
  // A filtered total only proves records exist; it never proves there are none.
  if ((!q && !filter) || (result.total ?? 0) > 0)
    noteAppRecordsTotal(result.total ?? 0);
  recordsAppliedQ = q;
  recordsAppliedSort = normalizeRecordsSort(result.sort) ?? sort;
  recordsAppliedFilter = normalizeRecordsFilter(result.filter);
  if (commitViewId !== undefined) recordsAppliedViewId = commitViewId;
  if (page > 1 && !result.records.length)
    return listRecords(
      Math.max(1, Math.ceil(result.total / 20)),
      q,
      recordsAppliedSort,
      recordsAppliedFilter,
      commitViewId,
    );
  if (result.revision !== saved.revision) {
    resetData();
    $("data-pane").append(
      el(
        "p",
        "body-copy",
        "The form has changed. Reopen Records to load its new fields.",
      ),
    );
    return;
  }
  resetData();
  recordsViewSaveOpen = false;
  const pane = $("data-pane");
  const recordsLabel =
    catalogSaved?.menu.find((m) => m.id === "records")?.label || saved.title;
  pane.append(transferPanel(result.can_write));
  const toolbar = el("div", "data-toolbar");
  const searchForm = el("form", "");
  const search = el("input", "text-input");
  search.type = "search";
  search.placeholder = "Search records";
  search.value = q;
  search.maxLength = 100;
  search.setAttribute("aria-label", "Search records");
  searchForm.onsubmit = (e) => {
    e.preventDefault();
    confirmLoss(() =>
      listRecords(1, search.value, recordsAppliedSort, recordsAppliedFilter, null),
    );
  };
  const go = el("button", "btn btn-sm btn-secondary", "Search");
  go.type = "submit";
  searchForm.append(search, go);
  toolbar.append(el("h2", "", recordsLabel), searchForm);
  const listSort = recordsAppliedSort;
  mountRecordsViewsUi(toolbar);
  if (recordsAppliedFilter) {
    const chip = el("div", "records-filter");
    chip.append(el("span", "", recordsFilterMeta(recordsAppliedFilter, saved.fields)));
    const clearFilter = el("button", "", "Clear filter");
    clearFilter.type = "button";
    clearFilter.onclick = () =>
      confirmLoss(async () => {
        await listRecords(1, q, listSort, null, null);
        if ($("record-report")?.hidden) return;
        const seq = reportLoadSeq;
        const scope = reportScope();
        try {
          await reloadOpenReportAfterList(q, seq, scope);
        } catch (e) {
          if ([401, 412].includes(e.status)) failure(e);
        }
      });
    chip.append(clearFilter);
    toolbar.append(chip);
  }
  const recordsBar = el("div", "data-toolbar");
  recordsBar.append(
    button("Report", () => work(() => openRecordReport(recordsAppliedQ))),
    button("Refresh", () =>
      confirmLoss(() => {
        recordsViewsScope = "";
        return listRecords(page, q, recordsAppliedSort);
      }),
    ),
  );
  const editor = el("div", "record-editor-host");
  const applySort = (columnBy) =>
    confirmLoss(() =>
      listRecords(
        1,
        recordsAppliedQ,
        nextRecordsSort(listSort, columnBy),
        recordsAppliedFilter,
        null,
      ),
    );
  const edit = (record) =>
    confirmLoss(() => editRecord(editor, record, page, q, listSort));
  if (result.can_write)
    recordsBar.append(button("New record", () => edit(null), "primary"));
  pane.append(toolbar, recordsBar, editor);
  if (!result.can_write) pane.append(el("p", "body-copy", "Read-only records"));
  if (result.records.length === 0)
    pane.append(
      el("p", "body-copy", q ? "No matching records." : "No records yet."),
    );
  else {
    const box = el("div", "data-scroll");
    box.tabIndex = 0;
    box.setAttribute("role", "region");
    box.setAttribute("aria-label", "Scrollable results");
    const dataTable = el("table", "data-table");
    const headRow = dataTable.createTHead().insertRow();
    appendSortHeader(headRow, "ID", "id", listSort, applySort);
    saved.fields.forEach((field, i) =>
      appendSortHeader(headRow, field.label, i, listSort, applySort),
    );
    if (result.can_write) {
      const actionsTh = el("th", "", "Actions");
      actionsTh.scope = "col";
      headRow.append(actionsTh);
    }
    box.append(dataTable);
    $("data-pane").append(box);
    const body = dataTable.createTBody();
    for (const record of result.records) {
      const values = saved.fields.map((field, i) =>
        displayValue(field, record.values[i]),
      );
      const tr = row(body, [record.id, ...values]);
      if (!result.can_write) continue;
      tr.insertCell().append(
        button("Edit", () => edit(record)),
        button(
          "Delete",
          () =>
            confirmLoss(async () => {
              if (
                !window.confirm("Permanently delete record #" + record.id + "?")
              )
                return;
              await request("records", {
                op: "delete",
                revision: saved.revision,
                id: record.id,
                version: record.version,
              });
              await listRecords(page, q, listSort);
              await audit();
            }),
          "danger",
        ),
      );
    }
  }
  const pager = el("div", "data-pager");
  const prev = button("Previous", () =>
    confirmLoss(() => listRecords(page - 1, q, listSort)),
  );
  const next = button("Next", () =>
    confirmLoss(() => listRecords(page + 1, q, listSort)),
  );
  prev.disabled = page <= 1;
  next.disabled = page * 20 >= result.total;
  pager.append(
    prev,
    el(
      "span",
      "",
      result.total +
        " records · Page " +
        page +
        " of " +
        Math.max(1, Math.ceil(result.total / 20)),
    ),
    next,
  );
  pane.append(pager);
  return !!result.can_write;
}
async function editRecord(
  container,
  record,
  page,
  q,
  sort = recordsAppliedSort,
  restoredValues = null,
) {
  const form = el("form", "data-form");
  form.append(
    el("h3", "", record ? "Edit record #" + record.id : "New record"),
  );
  const refPickers = [];
  let refSuggest = { page: 1, total: 0, records: [] };
  let refPrev;
  let refNext;
  let refPagerInfo;
  const hasReference = saved.fields.some((f) => f.kind === "reference");
  if (hasReference) {
    const refPager = el("div", "data-pager reference-suggest-pager");
    refPrev = button("Previous IDs", () =>
      loadRefSuggest(refSuggest.page - 1),
    );
    refPagerInfo = el("span", "");
    refNext = button("Next IDs", () => loadRefSuggest(refSuggest.page + 1));
    refPager.append(
      el("span", "", "Suggested record IDs · "),
      refPrev,
      refPagerInfo,
      refNext,
    );
    form.append(refPager);
  }
  async function loadRefSuggest(page) {
    const list = await request(
      "records?" + new URLSearchParams({ page: Math.max(1, page) }),
    );
    refSuggest = {
      page: list.page,
      total: list.total,
      records: list.records,
    };
    if (refPagerInfo) {
      const pages = Math.max(1, Math.ceil(refSuggest.total / REF_SUGGEST_SIZE));
      refPagerInfo.textContent =
        refSuggest.total +
        " records · Page " +
        refSuggest.page +
        " of " +
        pages;
      refPrev.disabled = refSuggest.page <= 1;
      refNext.disabled = refSuggest.page * REF_SUGGEST_SIZE >= refSuggest.total;
    }
    for (const { datalist, keepId } of refPickers) {
      fillRefDatalist(datalist, refSuggest.records, keepId());
    }
  }
  const inputs = saved.fields.map((field, i) => {
    const label = el("label", "", field.label + (field.required ? " *" : ""));
    let input;
    const hasRestored =
      Array.isArray(restoredValues) && restoredValues.length === saved.fields.length;
    const value = hasRestored ? restoredValues[i] : record?.values[i];
    if (field.kind === "choice") {
      input = el("select", "select-input");
      input.required = field.required;
      if (!field.required) input.append(new Option("(none)", ""));
      for (const opt of field.options || [])
        input.add(new Option(opt, opt));
      if (value !== null && value !== undefined) input.value = value;
    } else if (field.kind === "reference") {
      const wrap = el("div", "reference-picker");
      input = el("input", "text-input");
      input.type = "number";
      input.min = "1";
      input.step = "1";
      input.required = field.required;
      input.placeholder = "Record ID";
      input.autocomplete = "off";
      const datalist = el("datalist");
      datalist.id = "ref-suggest-" + i;
      input.setAttribute("list", datalist.id);
      tuneReferenceInput(input, field.required);
      if (value !== null && value !== undefined) input.value = String(value);
      const keepId = () => {
        if (input.value === "") return null;
        const id = input.valueAsNumber;
        return Number.isInteger(id) && id > 0 ? id : null;
      };
      refPickers.push({ datalist, keepId });
      wrap.append(input, datalist);
      label.className = "reference-picker";
      label.append(wrap);
      form.append(label);
      return { input, field };
    } else {
      input = el("input", field.kind === "checkbox" ? "" : "text-input");
      input.type = field.kind;
      input.required = field.required;
      input.autocomplete = "off";
      if (field.kind === "text") {
        input.oninput = () => {
          const v = input.value;
          const invalid =
            v &&
            (!v.trim() ||
              [...v].length > 500 ||
              /[\u0000-\u001f\u007f-\u009f]/u.test(v));
          input.setCustomValidity(
            invalid
              ? "Enter up to 500 characters. Spaces alone and control characters are not allowed."
              : "",
          );
        };
      }
      if (field.kind === "number") input.step = "any";
      if (field.kind === "date") {
        input.min = "0001-01-01";
        input.max = "9999-12-31";
      }
      if (field.kind === "checkbox") input.checked = value === true;
      else input.value = value ?? "";
    }
    label.append(input);
    form.append(label);
    return { input, field };
  });
  if (hasReference) await loadRefSuggest(1);
  recordDirty =
    Array.isArray(restoredValues) && restoredValues.length === saved.fields.length;
  activeRecordEditor = {
    snapshot: () => ({
      record: record
        ? {
            id: record.id,
            version: record.version,
            values: [...record.values],
          }
        : null,
      page,
      q,
      sort: { ...sort },
      revision: saved.revision,
      values: inputs.map(({ input }) =>
        input.type === "checkbox" ? input.checked : input.value,
      ),
    }),
  };
  form.oninput = () => {
    recordDirty = true;
  };
  const actions = el("div", "data-actions");
  const submit = el("button", "btn btn-primary", "Save record");
  submit.type = "submit";
  actions.append(
    submit,
    button("Cancel", () => {
      const close = () => {
        recordDirty = false;
        activeRecordEditor = null;
        container.replaceChildren();
      };
      if (recordDirty) confirmLoss(close);
      else close();
    }),
  );
  form.append(actions);
  form.onsubmit = (e) => {
    e.preventDefault();
    for (const { input, field } of inputs) {
      if (field.kind === "reference")
        referenceInputValidity(input, field.required);
    }
    if (!form.checkValidity()) {
      form.reportValidity();
      return;
    }
    const values = inputs.map(({ input, field }, i) => {
      if (field.kind === "choice" || field.kind === "reference") {
        if (input.value === "") return null;
        return field.kind === "reference"
          ? input.valueAsNumber
          : input.value;
      }
      if (input.type === "checkbox")
        return record?.values[i] === null && !input.checked
          ? null
          : input.checked;
      if (input.value === "") return null;
      return input.type === "number" ? input.valueAsNumber : input.value;
    });
    const body = record
      ? { op: "update", id: record.id, version: record.version }
      : { op: "create" };
    work(async () => {
      try {
        await request("records", { ...body, revision: saved.revision, values });
      } catch (e) {
        if (e.status === 404 || e.status === 409)
          throw new Error(
            "The record or form changed. Copy any edits you need, then reopen Records to load the latest data.",
          );
        if (e.status === 422)
          throw new Error(
            "Check field types and required values. Each reference must be a positive record ID that exists.",
          );
        throw e;
      }
      recordDirty = false;
      resetData();
      const listPage = record ? page : 1;
      const listQ = record ? q : "";
      const viewCommit =
        !record && recordsAppliedQ !== "" ? null : undefined;
      await listRecords(listPage, listQ, sort, recordsAppliedFilter, viewCommit);
      await audit();
      if (saved) alertBox("workspace-notice", "Record saved.");
    });
  };
  container.replaceChildren(form);
  requestAnimationFrame(() => inputs[0]?.input.focus());
}
on("btn-report-close", () => closeReport());
on("btn-report-print", () => {
  if ($("btn-report-print").disabled) return;
  window.print();
});
on("btn-report-csv", () => downloadReportCsv());
on("btn-core-review-refresh", () =>
  work(() => loadCoreReviewCatalog({ reimpact: true })),
);
$("core-review-version").addEventListener("change", () => {
  const raw = $("core-review-version").value;
  if (!raw) {
    coreReviewSelectedVersion = null;
    coreReviewImpact = null;
    coreReviewAssessment = null;
    coreReviewAssessmentBasis = null;
    coreReviewStale = false;
    renderCoreReviewResults();
    alertBox("core-review-error", "");
    return;
  }
  coreReviewSelectedVersion = Number(raw);
  void loadCoreReviewImpact(coreReviewSelectedVersion, ++coreReviewLoadSeq);
});
on("btn-layer-overrides-refresh", () => void loadLayerOverrides());
on("btn-field-provenance-close", () => closeFieldProvenance());
on("btn-my-access", () => toggleMyAccess());
on("btn-my-access-close", () => closeMyAccess());
on("btn-my-access-refresh", () => {
  void loadMyAccess();
  void loadMySessions();
});
on("btn-my-access-reload", () => confirmLoss(load));
on("btn-my-sessions-revoke", () => openMySessionsConfirm());
on("btn-my-sessions-confirm-cancel", () => cancelMySessionsConfirm());
on("btn-my-sessions-confirm-yes", () => void revokeOtherSessions());
$("my-access-panel").addEventListener("keydown", (e) => {
  if (e.key !== "Escape" || $("my-access-panel").hidden) return;
  e.preventDefault();
  e.stopPropagation();
  if (!$("my-sessions-confirm").hidden && !mySessionsRevoking)
    cancelMySessionsConfirm();
  else closeMyAccess();
});
document.addEventListener("keydown", (e) => {
  if (e.key !== "Escape") return;
  if (!$("field-provenance-panel")?.hidden) {
    e.preventDefault();
    closeFieldProvenance();
    return;
  }
  if ($("record-report")?.hidden) return;
  e.preventDefault();
  closeReport();
});
const UPDATE_RECEIPT = "formalys.updateReceipt";
const UPDATE_ACTIVE = ["queued", "running"];
const UPDATE_SWITCH = ["apply", "rollback"];
const UPDATE_ERRORS = {
  bad_request: "The update request was invalid.",
  busy: "Another update is in progress. Check status before trying again.",
  downgrade: "The target is below the highest healthy version.",
  forbidden: "You do not have update access",
  id_conflict: "The receipt ID is already in use.",
  id_expired: "The update request expired.",
  incompatible: "The release is incompatible with this instance or its installed kit.",
  interrupted: "The update was interrupted.",
  legacy_target: "This version requires the stopped CLI.",
  network: "Could not reach the GitHub release source.",
  no_space: "There is not enough disk space for the update.",
  recovery_failed: "Recovery failed. Use the local CLI to recover the instance.",
  snapshot_failed: "Could not create the update snapshot.",
  stale_selection: "The running selection changed. Check status before trying again.",
  storage: "The update service could not access its storage.",
  timeout: "The update timed out.",
  too_large: "The bundle exceeds the upload limit.",
  trial_failed: "The selected version failed its health check.",
  unsupported_media: "The upload was rejected. Select an update bundle.",
  verification: "Release verification failed.",
};
let instanceUpdates;

function updateMessage(id, value) {
  if ($(id).textContent !== value) text(id, value);
}
function setUpdatePanel(open) {
  show("instance-updates", open);
  $("btn-instance-updates").setAttribute("aria-expanded", String(open));
}
function resetInstanceUpdates() {
  clearTimeout(instanceUpdates?.timer);
  instanceUpdates = null;
  if ($("updates-confirm").open) $("updates-confirm").close();
  $("updates-file").value = "";
  $("updates-target").replaceChildren();
  $("updates-summary").replaceChildren();
  for (const id of ["updates-status", "updates-job", "updates-notes", "updates-release-detail"])
    text(id, "");
  for (const id of ["updates-actions", "updates-release-notes", "updates-release-detail",
    "btn-updates-status", "btn-updates-reload"])
    show(id, false);
  setUpdatePanel(false);
}
function updateSessionCurrent(state) {
  return instanceUpdates === state && state.scope === sessionScope();
}
function storeUpdateReceipt(state) {
  try {
    if (state.id)
      sessionStorage.setItem(UPDATE_RECEIPT, JSON.stringify({ id: state.id, scope: state.scope }));
    else
      sessionStorage.removeItem(UPDATE_RECEIPT);
  } catch {
    // The open document can poll even if tab storage is disabled.
  }
}
function resumeInstanceUpdate() {
  const scope = sessionScope();
  if (instanceUpdates || !scope) return;
  instanceUpdates = { scope };
  let receipt;
  try {
    receipt = JSON.parse(sessionStorage.getItem(UPDATE_RECEIPT));
  } catch {
    return;
  }
  if (!receipt || receipt.scope !== scope || !/^\d+-[0-9a-f]{32}$/.test(receipt.id)) {
    if (receipt) storeUpdateReceipt(instanceUpdates);
    return;
  }
  instanceUpdates.id = receipt.id;
  instanceUpdates.lastReply = Date.now();
  setUpdatePanel(true);
  void loadUpdateStatus(instanceUpdates);
}
function updateJobLabel(job) {
  const state = job.state[0].toUpperCase() + job.state.slice(1);
  const parts = [job.phase === job.state ? state : state + " (" + job.phase + ")"];
  if (job.target) parts.push("Target " + job.target);
  if (job.active_version) parts.push("Running " + job.active_version);
  if (job.error) parts.push(UPDATE_ERRORS[job.error] || "The update failed.");
  return parts.join(" · ");
}
function renderUpdateJob(job) {
  updateMessage("updates-job", job ? updateJobLabel(job) : "");
  show("btn-updates-reload", job?.state === "succeeded" && UPDATE_SWITCH.includes(job.op));
}
function versionBelow(version, minimum) {
  return version.localeCompare(minimum, "en", { numeric: true }) < 0;
}
function renderUpdateStatus(data) {
  const candidates = data.staged.filter(({ eligible, version }) => eligible && version !== data.current);
  const target = $("updates-target");
  const selected = target.value;
  target.replaceChildren(...candidates.map(({ version }) => {
    const option = el("option", "", version);
    option.value = version;
    return option;
  }));
  if (candidates.some(({ version }) => version === selected)) target.value = selected;
  const staged = data.staged.map(({ version, source, eligible }) =>
    version + " (" + source + (eligible ? "" : ", ineligible") + ")",
  );
  $("updates-summary").replaceChildren(
    myAccessSummaryRow("Running version", data.current || "Unknown"),
    myAccessSummaryRow("Previous version", data.previous?.version || "None"),
    myAccessSummaryRow("Highest healthy version", data.highest_healthy || "None"),
    myAccessSummaryRow("Latest checked version", data.latest?.version || "None"),
    myAccessSummaryRow("Staged versions", staged.join(", ") || "None"),
    myAccessSummaryRow("Last switch result", data.last_switch ? updateJobLabel(data.last_switch) : "None"),
  );
  const release = data.latest;
  const newer = release && versionBelow(data.current || "0.0.0", release.version);
  const releaseDetail = release && (
    typeof data.runner === "string" && versionBelow(data.runner, release.min_runner)
      ? "This release requires kit version " + release.min_runner + " or newer."
      : !newer
        ? "No newer eligible release was found."
        : !release.eligible
          ? "The latest release is ineligible for this instance. It requires kit version " + release.min_runner + " or newer and a compatible schema."
          : ""
  );
  text("updates-release-detail", releaseDetail || "");
  show("updates-release-detail", !!releaseDetail);
  text("updates-notes", release?.notes || "");
  show("updates-release-notes", !!release?.notes);
  renderUpdateJob(data.job);
}
function syncUpdateActions(state) {
  const data = state.data;
  const locked = !data || state.submitting || state.loading || !!state.id ||
    UPDATE_ACTIVE.includes(data.job?.state);
  show("updates-actions", !!data);
  $("btn-updates-check").disabled = locked;
  $("btn-updates-upload").disabled = locked;
  $("btn-updates-fetch").disabled = locked || !data.latest?.eligible;
  $("updates-target").disabled = locked || !$("updates-target").value;
  $("btn-updates-apply").disabled = locked || !data.current || !$("updates-target").value;
  $("btn-updates-rollback").disabled = locked || !data.current || !data.previous?.eligible;
}
function scheduleUpdatePoll(state, delay) {
  clearTimeout(state.timer);
  state.timer = setTimeout(() => {
    state.timer = null;
    void loadUpdateStatus(state);
  }, delay);
}
function updateUnavailable(state, message) {
  state.data = null;
  $("updates-summary").replaceChildren();
  show("updates-release-notes", false);
  show("updates-release-detail", false);
  renderUpdateJob(null);
  updateMessage("updates-status", message);
}
function retryUpdateStatus(state, delay = 10_000) {
  if (!state.id) {
    show("btn-updates-status", true);
  } else if (Date.now() - state.lastReply >= 300_000) {
    updateMessage("updates-status", "Could not confirm the result. Receipt ID " + state.id);
    show("btn-updates-status", true);
  } else {
    const remaining = 300_000 - (Date.now() - state.lastReply);
    scheduleUpdatePoll(state, Math.min(delay, remaining));
  }
}
async function loadUpdateStatus(state) {
  if (!updateSessionCurrent(state) || state.loading || state.submitting) return;
  state.loading = true;
  show("btn-updates-status", false);
  syncUpdateActions(state);
  if (!state.data && !state.id) updateMessage("updates-status", "Loading update status…");
  const controller = new AbortController();
  const timeout = setTimeout(() => controller.abort(), 10_000);
  try {
    const data = await request(
      state.id ? "updates?" + new URLSearchParams({ id: state.id }) : "updates",
      undefined,
      { signal: controller.signal },
    );
    if (!updateSessionCurrent(state)) return;
    state.data = data;
    if (state.id && data.job?.id !== state.id) {
      renderUpdateStatus({ ...data, job: null });
      updateMessage("updates-status", "Waiting for receipt " + state.id + "…");
      retryUpdateStatus(state, 2_000);
      return;
    }
    updateMessage("updates-status", "");
    renderUpdateStatus(data);
    if (UPDATE_ACTIVE.includes(data.job?.state)) {
      state.lastReply = Date.now();
      scheduleUpdatePoll(state, 2_000);
    } else if (state.id) {
      state.id = null;
      storeUpdateReceipt(state);
    }
  } catch (error) {
    if (!updateSessionCurrent(state)) return;
    if ([401, 412].includes(error.status)) return failure(error);
    if (error.status === 403) {
      updateUnavailable(state, "You do not have update access");
    } else if (error.status === 404 && state.id) {
      updateMessage("updates-status", "Waiting for receipt " + state.id + "…");
      retryUpdateStatus(state, 2_000);
    } else {
      const message = error.status === 503
        ? "Updates are not available on this instance"
        : "Could not reach the update service.";
      if (state.id) {
        state.data = null;
        updateMessage("updates-status", message + " · Waiting for receipt " + state.id + "…");
      } else {
        updateUnavailable(state, message);
      }
      retryUpdateStatus(state);
    }
  } finally {
    clearTimeout(timeout);
    state.loading = false;
    if (updateSessionCurrent(state)) syncUpdateActions(state);
  }
}
function uploadUpdateBundle(state, file) {
  return new Promise((resolve, reject) => {
    const xhr = new XMLHttpRequest();
    xhr.open("POST", "/api/updates/upload");
    xhr.timeout = 125_000;
    xhr.setRequestHeader("X-Formalys-Scope", sessionScope());
    xhr.setRequestHeader("X-Formalys-Update-Id", state.id);
    xhr.setRequestHeader("Content-Type", "application/octet-stream");
    xhr.responseType = "json";
    xhr.upload.onprogress = (event) => {
      if (updateSessionCurrent(state))
        updateMessage("updates-status", "Uploaded " + event.loaded.toLocaleString() +
          " of " + file.size.toLocaleString() + " bytes.");
    };
    xhr.upload.onload = () => {
      if (updateSessionCurrent(state))
        updateMessage("updates-status", "Upload sent. Waiting for verification…");
    };
    xhr.onload = () => {
      if (xhr.status === 202 && xhr.response) resolve(xhr.response);
      else reject(Object.assign(new Error(xhr.response?.error), { status: xhr.status }));
    };
    xhr.onerror = xhr.ontimeout = xhr.onabort = () => reject(new Error("Upload interrupted"));
    // The browser sets Origin and Content-Length for the same-origin File upload.
    xhr.send(file);
  });
}
async function submitInstanceUpdate(state, op, body) {
  if (!updateSessionCurrent(state) || state.submitting || state.loading || state.id || !state.data ||
      UPDATE_ACTIVE.includes(state.data.job?.state)) return;
  const random = crypto.getRandomValues(new Uint8Array(16));
  const hex = Array.from(random, (byte) => byte.toString(16).padStart(2, "0")).join("");
  state.id = Math.floor(Date.now() / 1000) + "-" + hex;
  state.submitting = true;
  storeUpdateReceipt(state);
  syncUpdateActions(state);
  renderUpdateJob(null);
  updateMessage("updates-status", op === "upload" ? "Uploading bundle…" : "Submitting update request…");
  const controller = new AbortController();
  const timeout = setTimeout(() => controller.abort(), 10_000);
  let poll = true;
  try {
    const job = op === "upload"
      ? await uploadUpdateBundle(state, body)
      : await request("updates/" + op, body, {
        headers: { "X-Formalys-Update-Id": state.id },
        signal: controller.signal,
      });
    if (!updateSessionCurrent(state)) return;
    renderUpdateJob(job);
    updateMessage("updates-status", "");
  } catch (error) {
    if (!updateSessionCurrent(state)) return;
    if ([401, 412].includes(error.status)) return failure(error);
    if (error.status >= 400 && error.status < 500 && error.status !== 408) {
      poll = false;
      state.id = null;
      storeUpdateReceipt(state);
      if (error.status === 403) {
        updateUnavailable(state, "You do not have update access");
      } else {
        updateMessage("updates-status", UPDATE_ERRORS[error.message] || "The update request was rejected.");
        if (error.status === 409) {
          state.data = null;
          show("btn-updates-status", true);
        }
      }
    } else {
      updateMessage("updates-status", "Waiting for receipt " + state.id + "…");
    }
  } finally {
    clearTimeout(timeout);
    state.submitting = false;
    if (updateSessionCurrent(state)) {
      syncUpdateActions(state);
      if (poll) {
        state.lastReply = Date.now();
        scheduleUpdatePoll(state, 2_000);
      }
    }
  }
}
function confirmInstanceSwitch(op, trigger) {
  const state = instanceUpdates;
  const version = op === "apply" ? $("updates-target").value : state.data.previous.version;
  const ifCurrent = state.data.current;
  const dialog = $("updates-confirm");
  const action = op === "apply" ? "Apply" : "Roll back to";
  text("updates-confirm-heading", action + " version " + version + "?");
  text("updates-confirm-text", "The instance will restart and be briefly unavailable." +
    (op === "rollback" ? " Current records will be kept." : ""));
  text("btn-updates-confirm", action + " " + version);
  const form = dialog.querySelector("form");
  form.onsubmit = (event) => {
    event.preventDefault();
    const confirm = event.submitter === $("btn-updates-confirm");
    dialog.close();
    if (confirm && updateSessionCurrent(state) && state.data?.current === ifCurrent && !trigger.disabled) {
      $("instance-updates-heading").focus();
      void submitInstanceUpdate(state, op, { version, if_current: ifCurrent, confirm: true });
    }
  };
  dialog.showModal();
  $("btn-updates-cancel").focus();
}
on("btn-instance-updates", () => {
  const open = $("instance-updates").hidden;
  setUpdatePanel(open);
  if (!open) return;
  resumeInstanceUpdate();
  $("instance-updates-heading").focus();
  const state = instanceUpdates;
  if (state && !state.timer && $("btn-updates-status").hidden) void loadUpdateStatus(state);
});
on("btn-updates-close", () => {
  setUpdatePanel(false);
  $("btn-instance-updates").focus();
});
on("btn-updates-status", () => {
  instanceUpdates.lastReply = Date.now();
  void loadUpdateStatus(instanceUpdates);
});
on("btn-updates-check", () => void submitInstanceUpdate(instanceUpdates, "check", {}));
on("btn-updates-fetch", () => {
  void submitInstanceUpdate(instanceUpdates, "fetch", { version: instanceUpdates.data.latest.version });
});
on("btn-updates-upload", () => $("updates-file").click());
$("updates-file").addEventListener("change", (event) => {
  const file = event.target.files[0];
  event.target.value = "";
  if (file && instanceUpdates && !$("btn-updates-upload").disabled)
    void submitInstanceUpdate(instanceUpdates, "upload", file);
});
on("btn-updates-apply", (event) => confirmInstanceSwitch("apply", event.currentTarget));
on("btn-updates-rollback", (event) => confirmInstanceSwitch("rollback", event.currentTarget));
on("btn-updates-reload", () => {
  if (hasDraftChanges() || pendingDraft) {
    updateMessage("updates-status", "Save or discard your unsaved changes before reloading.");
    return;
  }
  window.location.reload();
});
$("instance-updates").addEventListener("keydown", (event) => {
  if (event.key !== "Escape") return;
  event.stopPropagation();
  if ($("updates-confirm").open) return;
  event.preventDefault();
  $("btn-updates-close").click();
});

start();
