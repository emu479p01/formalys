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
let pendingDraft;
let saved,
  draft,
  latest,
  dirty = false,
  busy = false;
const formData = ({ revision, title, fields }) => ({ revision, title, fields });
async function request(path, data) {
  const headers = {};
  if (saved && path !== "login")
    headers["X-Formalys-Scope"] = saved.user + "/" + saved.app;
  const opts = { headers, cache: "no-store" };
  if (data) {
    headers["Content-Type"] = "application/json";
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
function signOut(message = "") {
  resetData();
  saved = draft = latest = null;
  dirty = false;
  $("login-form").reset();
  mask(true);
  for (const id of [
    "audit-tbody",
    "preview-fields",
    "field-list",
    "compare-draft-fields",
    "compare-server-fields",
  ])
    $(id).replaceChildren();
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
    if (dirty && saved)
      pendingDraft = { user: saved.user, app: saved.app, draft };
    return signOut(
      pendingDraft
        ? "Draft held in this tab. Sign in as the same designer to recover it. A different account or reload discards it."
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
function confirmLoss(fn) {
  if (!dirty && !recordDirty) return work(fn);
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
on("btn-discard", () => confirmLoss(() => openForm(saved)));
window.addEventListener("beforeunload", (e) => {
  if (dirty || pendingDraft || recordDirty) {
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
  const current = await request("form");
  openForm(current);
  const restore = pendingDraft;
  pendingDraft = null;
  if (
    restore &&
    current.editable &&
    current.user === restore.user &&
    current.app === restore.app
  ) {
    draft = restore.draft;
    $("form-title-input").value = draft.title;
    renderFields();
    alertBox(
      "workspace-notice",
      "Draft recovered. Review your changes before saving.",
    );
    if (draft.revision !== current.revision) await conflict(current);
  }
  await audit();
}
function openForm(data) {
  resetData();
  saved = data;
  switchPane("designer");
  show("tab-members", saved.is_admin === true);
  draft = structuredClone(formData(saved));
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
  show("readonly-banner", !saved.editable);
  text("readonly-detail", "You can try the form and review activity.");
  for (const id of ["btn-add-field-top", "btn-add-field-bottom", "btn-save"])
    show(id, saved.editable);
  $("form-title-input").readOnly = !saved.editable;
  $("form-title-input").value = draft.title;
  renderFields();
}
function control(name, input) {
  const label = el("label", "field-control");
  label.append(el("span", "field-control-label", name), input);
  return label;
}
function renderFields(focus) {
  const list = $("field-list");
  list.replaceChildren();
  draft.fields.forEach((f, i) => {
    const li = el("li", "field-card");
    const top = el("div", "field-card-top");
    top.append(el("span", "field-index", "Field " + (i + 1)));
    const tools = el("div", "field-row-actions");
    if (saved.editable) {
      for (const [title, delta, disabled] of [
        ["Move up", -1, i === 0],
        ["Move down", 1, i === draft.fields.length - 1],
        ["Remove", 0, draft.fields.length === 1],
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
    input.readOnly = !saved.editable;
    input.oninput = () => {
      f.label = input.value;
      update();
    };
    const kind = el("select", "select-input");
    for (const k of ["text", "number", "date", "checkbox"])
      kind.add(new Option(k[0].toUpperCase() + k.slice(1), k));
    kind.value = f.kind;
    kind.disabled = !saved.editable;
    kind.onchange = () => {
      f.kind = kind.value;
      update();
    };
    const toggle = el("label", "required-toggle", "Required");
    const box = el("input");
    box.type = "checkbox";
    box.checked = f.required;
    box.disabled = !saved.editable;
    box.onchange = () => {
      f.required = box.checked;
      update();
    };
    toggle.prepend(box);
    grid.append(control("Label", input), control("Type", kind), toggle);
    li.append(grid);
    list.append(li);
    if (i === focus) input.focus();
  });
  update();
}
for (const id of ["btn-add-field-top", "btn-add-field-bottom"])
  on(id, () => {
    if (!saved.editable || draft.fields.length >= 32) return;
    draft.fields.push({ label: "", kind: "text", required: false });
    renderFields(draft.fields.length - 1);
  });
$("form-title-input").oninput = (e) => {
  draft.title = e.target.value;
  update();
};
function update() {
  dirty = JSON.stringify(draft) !== JSON.stringify(formData(saved));
  const fields = draft.fields;
  const valid = (s) =>
    s.trim() &&
    [...s].length <= 80 &&
    s.trim() === s &&
    !/[\x00-\x1f\x7f-\x9f]/u.test(s);
  const labels = fields.map((f) => f.label.toLowerCase());
  const invalid =
    fields.some((f) => !valid(f.label)) ||
    new Set(labels).size !== labels.length;
  alertBox(
    "form-title-error",
    valid(draft.title)
      ? ""
      : "Enter a title of 1–80 characters without outer spaces.",
  );
  alertBox(
    "fields-list-error",
    invalid ? "Use unique labels of 1–80 characters without outer spaces." : "",
  );
  text("ws-revision-pill", "REV " + draft.revision);
  text("ws-dirty-pill", dirty ? "Unsaved" : "Saved");
  $("ws-dirty-pill").className =
    "status-pill status-" + (dirty ? "dirty" : "saved");
  text("preview-state-badge", dirty ? "Draft" : "Saved");
  text("field-count-badge", fields.length + " / 32 fields");
  text("title-char-count", [...draft.title].length + " / 80");
  text("payload-size-meta", new Blob([JSON.stringify(draft)]).size + " bytes");
  for (const id of ["btn-add-field-top", "btn-add-field-bottom"])
    $(id).disabled = fields.length >= 32;
  show("btn-discard", dirty);
  $("btn-save").disabled =
    !dirty || invalid || !valid(draft.title) || !$("conflict-panel").hidden;
  text("preview-pane-heading", draft.title || "Untitled form");
  text("preview-subtitle", "* Required fields");
  show("preview-check-result", false);
  const preview = $("preview-fields");
  preview.replaceChildren();
  for (const f of fields) {
    const label = el(
      "label",
      f.kind === "checkbox" ? "preview-checkbox-row" : "preview-field",
    );
    const input = el("input", f.kind === "checkbox" ? "" : "text-input");
    input.type = f.kind;
    input.required = f.required;
    const title = el(
      "span",
      "preview-label",
      (f.label || "Untitled field") + (f.required ? " *" : ""),
    );
    if (f.kind === "checkbox") label.append(input, title);
    else label.append(title, input);
    preview.append(label);
  }
  if (latest) compare("draft", draft);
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
    ...data.fields.map((f) =>
      el(
        "li",
        "compare-field-item",
        f.label + " · " + f.kind + (f.required ? " *" : ""),
      ),
    ),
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
  latest = current ?? (await request("form"));
  compare("server", latest);
  compare("draft", draft);
  show("conflict-compare", true);
  show("btn-conflict-retry-fetch", false);
  $("btn-conflict-rebase").disabled = false;
}
on("btn-conflict-retry-fetch", () => work(conflict));
on("btn-conflict-adopt", () => confirmLoss(load));
on("btn-conflict-rebase", () => {
  if (!latest) return;
  const local = draft;
  openForm(latest);
  draft = local;
  draft.revision = saved.revision;
  $("form-title-input").value = draft.title;
  renderFields();
});
on("btn-save", () =>
  work(async () => {
    try {
      openForm(await request("form", draft));
      alertBox("workspace-notice", "Revision " + saved.revision + " saved.");
    } catch (e) {
      if (e.status !== 409 || e.message.includes("fields locked")) throw e;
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

// Record input is always based on the persisted form, never the designer preview.
let recordDirty = false;
function resetData() {
  recordDirty = false;
  $("data-pane").replaceChildren();
}
function switchPane(name) {
  for (const tab of ["designer", "records", "members"])
    $("tab-" + tab).setAttribute("aria-pressed", String(tab === name));
  const designer = name === "designer";
  show("designer-pane", designer);
  show("design-actions", designer);
  show("data-pane", !designer);
  show("readonly-banner", designer && !saved.editable);
  show("conflict-panel", false);
  show("ws-dirty-pill", designer);
}
on("tab-designer", () => {
  if ($("designer-pane").hidden) confirmLoss(load);
});
for (const name of ["records", "members"])
  on("tab-" + name, () =>
    confirmLoss(async () => {
      const current = await request("form");
      openForm(current);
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
async function members() {
  const result = await request("members");
  resetData();
  const toolbar = el("div", "data-toolbar");
  toolbar.append(
    el("h2", "", "App Admin"),
    button("Refresh", () => work(members)),
  );
  $("data-pane").append(
    toolbar,
    el(
      "p",
      "body-copy",
      result.manageable
        ? "Grant existing viewers permission to create, change and delete records in this app."
        : "Permissions are read only in this environment.",
    ),
  );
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
      const label = m.editor ? "Revoke editing" : "Grant editing";
      cell.append(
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
    }
  }
}
async function listRecords(page = 1, q = "") {
  const result = await request("records?" + new URLSearchParams({ page, q }));
  if (page > 1 && !result.records.length)
    return listRecords(Math.max(1, Math.ceil(result.total / 20)), q);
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
  const pane = $("data-pane");
  const toolbar = el("form", "data-toolbar");
  const search = el("input", "text-input");
  search.type = "search";
  search.placeholder = "Search records";
  search.value = q;
  search.maxLength = 100;
  search.setAttribute("aria-label", "Search records");
  toolbar.onsubmit = (e) => {
    e.preventDefault();
    confirmLoss(() => listRecords(1, search.value));
  };
  const go = el("button", "btn btn-sm btn-secondary", "Search");
  go.type = "submit";
  toolbar.append(
    el("h2", "", saved.title),
    search,
    go,
    button("Refresh", () => confirmLoss(() => listRecords(page, q))),
  );
  const editor = el("div");
  const edit = (record) =>
    confirmLoss(() => editRecord(editor, record, page, q));
  if (result.can_write)
    toolbar.append(button("New record", () => edit(null), "primary"));
  pane.append(toolbar, editor);
  if (!result.can_write) pane.append(el("p", "body-copy", "Read-only records"));
  if (result.records.length === 0)
    pane.append(
      el("p", "body-copy", q ? "No matching records." : "No records yet."),
    );
  else {
    const body = table([
      "ID",
      ...saved.fields.map((f) => f.label),
      ...(result.can_write ? ["Actions"] : []),
    ]);
    for (const record of result.records) {
      const tr = row(body, [record.id, ...record.values]);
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
              await listRecords(page, q);
              await audit();
            }),
          "danger",
        ),
      );
    }
  }
  const pager = el("div", "data-pager");
  const prev = button("Previous", () =>
    confirmLoss(() => listRecords(page - 1, q)),
  );
  const next = button("Next", () =>
    confirmLoss(() => listRecords(page + 1, q)),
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
}
function editRecord(container, record, page, q) {
  const form = el("form", "data-form");
  form.append(
    el("h3", "", record ? "Edit record #" + record.id : "New record"),
  );
  const inputs = saved.fields.map((field, i) => {
    const input = el("input", field.kind === "checkbox" ? "" : "text-input");
    input.type = field.kind;
    input.required = field.required;
    input.autocomplete = "off";
    if (field.kind === "text") {
      input.oninput = () => {
        const value = input.value;
        const invalid =
          value &&
          (!value.trim() ||
            [...value].length > 500 ||
            /[\u0000-\u001f\u007f-\u009f]/u.test(value));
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
    const value = record?.values[i];
    if (field.kind === "checkbox") input.checked = value === true;
    else input.value = value ?? "";
    const label = el("label", "", field.label + (field.required ? " *" : ""));
    label.append(input);
    form.append(label);
    return input;
  });
  recordDirty = false;
  form.oninput = () => {
    recordDirty = true;
  };
  const actions = el("div", "data-actions");
  const submit = el("button", "btn btn-primary", "Save record");
  submit.type = "submit";
  actions.append(
    submit,
    button("Cancel", () =>
      confirmLoss(() => {
        recordDirty = false;
        container.replaceChildren();
      }),
    ),
  );
  form.append(actions);
  form.onsubmit = (e) => {
    e.preventDefault();
    const values = inputs.map((input, i) => {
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
        throw e;
      }
      resetData();
      await listRecords(record ? page : 1, record ? q : "");
      await audit();
      if (saved) alertBox("workspace-notice", "Record saved.");
    });
  };
  container.replaceChildren(form);
  requestAnimationFrame(() => inputs[0]?.focus());
}
start();
