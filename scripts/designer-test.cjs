const fs = require("fs"),
  { JSDOM } = require("jsdom"),
  assert = require("assert/strict");
const dom = new JSDOM(fs.readFileSync("web/index.html", "utf8"), {
  url: "https://demo.test:8443",
  runScripts: "outside-only",
});
const w = dom.window,
  d = w.document,
  $ = (id) => d.getElementById(id);
w.structuredClone = structuredClone;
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
  console.log(
    "DOM pass: login, edit, reorder, Unicode, escaped labels, save, conflict, recovery, account isolation, logout, read-only",
  );
})().catch((e) => {
  console.error(e);
  process.exitCode = 1;
});
