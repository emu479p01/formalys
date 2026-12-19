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
let rows = [],
  grant = false;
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
  if (opts.body) {
    assert.equal(opts.headers["X-Formalys-Scope"], "alice/inventory");
    const data = JSON.parse(opts.body);
    if (data.revision !== form.revision)
      return send({ error: "conflict" }, 409);
    form = { ...form, ...data, revision: form.revision + 1 };
  }
  return send({ ...form, editable });
};
const tick = () => new Promise((r) => setImmediate(r));
const click = async (id) => {
  $(id).click();
  await tick();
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
  await login();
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
  console.log(
    "DOM pass: Designer, Records (4 types, CRUD), App Admin grants and revocation",
  );
})().catch((e) => {
  console.error(e);
  process.exitCode = 1;
});
