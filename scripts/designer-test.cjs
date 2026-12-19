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
w.structuredClone = structuredClone;
w.confirm = () => true;
w.URL.createObjectURL = () => "blob:test";
w.URL.revokeObjectURL = () => {};
let rows = [],
  grant = false,
  exportHits = 0,
  importCommitted = false;
const dataButton = async (label) => {
  const button = [...d.querySelectorAll("#data-pane button")].find(
    (b) => b.textContent === label,
  );
  assert(button, "Missing " + label);
  button.click();
  await tick();
};
let auth = false,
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
  if (path === "/api/context")
    return send({ env: "DEV", instance: "demo", origin: w.location.origin });
  if (path === "/api/login") {
    auth = true;
    return send({ ok: true });
  }
  if (!auth) return send({ error: "no" }, 401);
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
    const data = JSON.parse(opts.body);
    if (data.token) {
      assert.equal(data.token, "tok-import");
      importCommitted = true;
      rows.push({ id: 99, version: 1, values: data.package.rows[0].values });
      return send({ ok: true, count: 1 });
    }
    return send({ token: "tok-import", count: data.package.rows.length });
  }
  if (path.startsWith("/api/records?"))
    return send({
      page: 1,
      total: rows.length,
      records: rows,
      can_write: editable,
      revision: form.revision,
    });
  if (path === "/api/records") {
    const data = JSON.parse(opts.body);
    assert.equal(data.revision, form.revision);
    rows =
      data.op === "delete"
        ? []
        : [{ id: 1, version: (data.version || 0) + 1, values: data.values }];
    return send({ ok: true });
  }
  if (path === "/api/members") {
    if (opts.body) {
      grant = JSON.parse(opts.body).editor;
      return send({ ok: true });
    }
    return send({
      manageable: true,
      members: [{ user: "bob", role: "viewer", editor: grant }],
    });
  }
  if (path === "/api/audit") return send({ events: [] });
  if (opts?.body) {
    assert.equal(opts.headers["X-Formalys-Scope"], "alice/inventory");
    const data = JSON.parse(opts.body);
    if (data.revision !== form.revision)
      return send({ error: "conflict" }, 409);
    form = { ...form, ...data, revision: form.revision + 1 };
  }
  return send({ ...form, editable });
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
  await tick();
  assert(!$("view-login").hidden);
  assert($("catalog-panel"));
  assert(d.querySelector('link[href="/catalog.css"]'));
  await login();
  assert.equal($("tab-records").textContent, "Rows");
  assert.equal($("tab-designer").textContent, "Studio");
  const catalogName = d.querySelector("#catalog-form input");
  fill(catalogName, "Shelf tracker");
  await click("btn-save-catalog");
  assert.equal(catalog.revision, 2);
  assert.equal(catalog.name, "Shelf tracker");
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
  rows = [{ id: 5, version: 1, values: ["parent"] }];
  form.fields.push({
    label: "Parent",
    kind: "reference",
    required: false,
  });
  await click("tab-records");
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
  Object.defineProperty(fileInput, "files", { value: [pick] });
  await dataButton("Preview import");
  assert(d.querySelector(".transfer-import-preview").textContent.includes("1"));
  await dataButton("Confirm import");
  assert(importCommitted);
  console.log(
    "DOM pass: Designer, catalog settings, choice/reference, Records transfer, App Admin",
  );
})().catch((e) => {
  console.error(e);
  process.exitCode = 1;
});