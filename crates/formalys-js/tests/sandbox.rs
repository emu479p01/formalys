//! Isolation and limits (plan T12). Scripts here are written for these tests.

mod support;

use std::os::fd::AsRawFd;
use std::os::unix::process::ExitStatusExt;
use std::process::Command;
use std::time::{Duration, Instant};

use formalys_js::{
    Dispatch, Function, Host, Limits, Mode, Program, Script, ScriptError, Worker, WorkerCommand,
};
use serde_json::{Value, json};
use support::{Memory, USER, command};

const LOG: &str = "TESTAPP_Log";

fn tables() -> Vec<Value> {
    vec![json!({ "kind": "table", "name": LOG, "fields": [{ "name": "text", "type": "string" }] })]
}

fn unit(name: &str, code: &str) -> Script {
    Script {
        name: name.into(),
        code: code.into(),
    }
}

fn function(name: &str, mode: Mode, code: &str) -> Function {
    Function {
        name: name.into(),
        mode,
        code: code.into(),
        extensions: Vec::new(),
    }
}

struct Run {
    worker: Worker,
    host: Memory,
}

impl Run {
    fn new(limits: Limits, scripts: Vec<Script>, functions: Vec<Function>) -> Self {
        let program = Program {
            authorize_create: false,
            tables: tables(),
            scripts,
            functions,
        };
        let (worker, errors) = Worker::spawn(&command(), &program, limits).expect("worker");
        assert_eq!(errors, []);
        Self {
            worker,
            host: Memory::new(&program.tables),
        }
    }

    fn sync(limits: Limits, code: &str) -> Self {
        Self::new(
            limits,
            vec![],
            vec![function("f", Mode::Transactional, code)],
        )
    }

    fn call(&mut self, name: &str) -> Result<Value, ScriptError> {
        let done = self.worker.invoke(&mut self.host, USER, name, "{}")?;
        Ok(done
            .value
            .map_or(Value::Null, |v| serde_json::from_str(&v).expect("json")))
    }
}

fn quick() -> Limits {
    Limits {
        cpu_ms: 300,
        wall_ms: 5_000,
        ..Limits::default()
    }
}

/// The request fails in bounded time, rolls back and leaves no open
/// transaction, and the dead worker refuses further work.
fn stopped(mut run: Run, expected: &str) {
    let started = Instant::now();
    let error = run.call("f").expect_err("must be stopped");
    assert_eq!(error.name, expected, "{error}");
    assert!(started.elapsed() < Duration::from_secs(10));
    assert!(!run.worker.is_alive());
    assert_eq!((run.host.count(LOG), run.host.depth()), (0, 0));
    assert_eq!(run.call("f").expect_err("dead").name, "WorkerError");
}

const INSERT: &str = r#"ctx.newRecord("TESTAPP_Log", { text: "x" }).insert();"#;

#[test]
fn scripts_see_no_host_environment() {
    let mut run = Run::sync(
        Limits::default(),
        r#"
        const g = Function("return this")();
        const names = ["require", "process", "module", "fetch", "XMLHttpRequest", "WebSocket",
          "setTimeout", "setInterval", "Buffer", "Intl", "TextEncoder", "structuredClone",
          "crypto", "std", "os", "io", "request", "host", "dispatchAndReply"];
        return names.filter((n) => typeof g[n] !== "undefined");
        "#,
    );
    assert_eq!(run.call("f").unwrap(), json!([]));
}

#[test]
fn dynamic_import_cannot_load_anything() {
    let mut run = Run::new(
        Limits::default(),
        vec![],
        vec![function(
            "f",
            Mode::Async,
            r#"const out = [];
               for (const name of ["fs", "std", "os", "/etc/hostname"]) {
                 try { await import(name); out.push("loaded " + name); } catch (e) { out.push("no"); }
               }
               return out;"#,
        )],
    );
    assert_eq!(run.call("f").unwrap(), json!(["no", "no", "no", "no"]));
}

#[test]
fn differences_from_node_fail_loudly() {
    let mut run = Run::sync(
        Limits::default(),
        r#"
        const tries = [
          () => (1234.5).toLocaleString("th-TH"),
          () => new Date(0).toLocaleDateString("th-TH"),
          () => "a".localeCompare("B"),
          () => [1].toLocaleString(),
          () => kernel.db,
          () => kernel.context(),
          () => "i".toLocaleUpperCase("tr"),
          () => ctx.policy,
          () => ctx.registry,
        ];
        return tries.map((t) => { try { t(); return "ran"; } catch (e) { return e.constructor.name; } });
        "#,
    );
    assert_eq!(
        run.call("f").unwrap(),
        json!(vec!["ScriptUnsupportedError"; 9])
    );
}

#[test]
fn local_time_follows_the_zone_given_by_the_parent() {
    let mut run = Run::sync(
        Limits::default(),
        "return [new Date(0).getHours(), new Date(0).getTimezoneOffset()];",
    );
    assert_eq!(run.call("f").unwrap(), json!([7, -420]));
}

#[test]
fn endless_loops_cannot_be_caught() {
    for code in [
        "for (;;) {}",
        "for (;;) { try { for (;;) {} } catch (e) {} finally { continue; } }",
        r#"const spin = () => { try { for (;;) {} } catch (e) { return spin(); } }; return spin();"#,
        r#"return /(a+)+$/.test("a".repeat(64) + "!");"#,
    ] {
        stopped(Run::sync(quick(), &format!("{INSERT} {code}")), "Timeout");
    }
}

#[test]
fn async_and_microtask_loops_are_stopped() {
    for code in [
        "await null; for (;;) {}",
        "const again = () => { Promise.resolve().then(again); }; again(); await new Promise(() => {});",
    ] {
        let mut run = Run::new(quick(), vec![], vec![function("f", Mode::Async, code)]);
        let error = run.call("f").expect_err("stopped");
        assert_eq!(error.name, "Timeout", "{code}: {error}");
        assert!(!run.worker.is_alive());
    }
}

/// A chain that also keeps every promise alive may run out of memory before
/// CPU time, depending on the C library. It must end either way.
#[test]
fn a_growing_promise_chain_ends() {
    let code =
        "const again = () => Promise.resolve().then(again); again(); await new Promise(() => {});";
    let mut run = Run::new(quick(), vec![], vec![function("f", Mode::Async, code)]);
    let started = Instant::now();
    let error = run.call("f").expect_err("ends");
    assert!(started.elapsed() < Duration::from_secs(10));
    assert!(
        error.name == "Timeout" || error.message == "Function promise never settled",
        "{error}"
    );
}

#[test]
fn native_code_that_never_polls_is_killed_by_the_parent() {
    let limits = Limits {
        wall_ms: 1_000,
        ..quick()
    };
    let code = format!("{INSERT} return Array.prototype.includes.call({{ length: 2 ** 52 }}, 1);");
    stopped(Run::sync(limits, &code), "Timeout");
}

#[test]
fn memory_is_bounded() {
    let limits = Limits {
        memory_bytes: 16 << 20,
        ..Limits::default()
    };
    for code in [
        "const a = []; for (;;) a.push(new Array(100000).fill(1));",
        r#"let s = "x"; for (;;) s += s;"#,
        "return new ArrayBuffer(1024 * 1024 * 1024);",
    ] {
        let mut run = Run::sync(limits, &format!("{INSERT} {code}"));
        let error = run.call("f").expect_err(code);
        assert!(
            ["InternalError", "RangeError", "EngineError", "Timeout"]
                .contains(&error.name.as_str())
                || error.message.contains("memory"),
            "{code}: {error}"
        );
        assert_eq!((run.host.count(LOG), run.host.depth()), (0, 0), "{code}");
    }
}

#[test]
fn recursion_is_an_ordinary_error() {
    let mut run = Run::new(
        Limits::default(),
        vec![],
        vec![
            function("f", Mode::Transactional, "const f = () => f(); return f();"),
            function("ok", Mode::Transactional, "return 1;"),
        ],
    );
    let error = run.call("f").expect_err("overflow");
    assert!(error.message.contains("stack"), "{error}");
    assert_eq!(run.call("ok").unwrap(), json!(1));
}

#[test]
fn recursion_through_the_data_layer_is_bounded() {
    let script = r#"kernel.events.on("TESTAPP_Log", "onInserted", (e) => {
        e.ctx.newRecord("TESTAPP_Log", { text: "again" }).insert(); });"#;
    // Debug builds of the engine use far more stack per level than release
    // builds, so keep the level limit below what they can reach.
    let limits = Limits {
        depth: 8,
        ..Limits::default()
    };
    let mut run = Run::new(
        limits,
        vec![unit("loop", script)],
        vec![function("f", Mode::Transactional, INSERT)],
    );
    let error = run.call("f").expect_err("nesting");
    assert_eq!(error.message, "script nesting limit exceeded");
    assert_eq!(run.host.last_id, 8, "eight levels wrote before the limit");
    assert_eq!((run.host.count(LOG), run.host.depth()), (0, 0));
}

#[test]
fn limits_the_process_cannot_honour_are_not_used() {
    let script = r#"kernel.events.on("TESTAPP_Log", "onInserted", (e) => {
        e.ctx.newRecord("TESTAPP_Log", { text: "again" }).insert(); });"#;
    // An oversized depth is capped; the parent does not overflow its stack.
    let limits = Limits {
        depth: u32::MAX,
        stack_bytes: 7 << 20,
        ..Limits::default()
    };
    let mut run = Run::new(
        limits,
        vec![unit("loop", script)],
        vec![function("f", Mode::Transactional, INSERT)],
    );
    run.call("f").expect_err("bounded");
    assert!(run.host.last_id <= u64::from(Limits::MAX_DEPTH) + 1);
    assert!(run.worker.is_alive());

    let program = Program::default();
    let limits = Limits {
        stack_bytes: 1 << 30,
        ..Limits::default()
    };
    let error = Worker::spawn(&command(), &program, limits)
        .err()
        .expect("refused");
    assert_eq!(error.name, "SandboxError", "{error}");
}

#[test]
fn data_calls_are_counted() {
    let limits = Limits {
        host_calls: 50,
        ..Limits::default()
    };
    let code = format!(r#"{INSERT} for (;;) ctx.select("TESTAPP_Log").count();"#);
    stopped(Run::sync(limits, &code), "Timeout");
}

#[test]
fn output_is_bounded() {
    let limits = Limits {
        frame_bytes: 256 << 10,
        ..Limits::default()
    };
    for code in [
        r#"return "x".repeat(1 << 20);"#,
        r#"ctx.newRecord("TESTAPP_Log", { text: "x".repeat(1 << 20) }).insert();"#,
    ] {
        let mut run = Run::sync(limits, code);
        let error = run.call("f").expect_err("too large");
        assert!(error.message.contains("frame limit"), "{error}");
        assert_eq!((run.host.count(LOG), run.host.depth()), (0, 0));
    }
    let mut run = Run::sync(
        limits,
        r#"for (let i = 0; i < 2000; i++) console.log("y".repeat(5000)); return 1;"#,
    );
    let done = run.worker.invoke(&mut run.host, USER, "f", "{}").unwrap();
    assert_eq!(done.logs.len(), 100);
    assert!(done.logs.iter().all(|line| line.len() == 1000));
}

#[test]
fn nothing_runs_in_a_transaction_after_the_function_returned() {
    let mut run = Run::sync(
        Limits::default(),
        &format!("Promise.resolve().then(() => {{ {INSERT} }}); return 1;"),
    );
    let error = run.call("f").expect_err("late write");
    assert!(
        error
            .message
            .contains("after the transactional function returned"),
        "{error}"
    );
    assert_eq!((run.host.count(LOG), run.host.depth()), (0, 0));
}

#[test]
fn services_never_run_inside_a_transaction() {
    let send = r#"services.email.send({ to: "a@example.test", subject: "s" });"#;
    for (mode, code) in [
        (Mode::Transactional, format!("{send} return 1;")),
        (
            Mode::Async,
            format!("ctx.tts(() => {{ {send} }}); return 1;"),
        ),
    ] {
        let mut run = Run::new(Limits::default(), vec![], vec![function("f", mode, &code)]);
        let error = run.call("f").expect_err("refused");
        assert_eq!(error.name, "ScriptUnsupportedError", "{error}");
        assert!(run.host.services.is_empty());
        assert_eq!(run.host.depth(), 0);
    }
    // Nor from a hook that a write in an async function triggers.
    let script = format!(
        r#"let mail; kernel.actions.set("arm", (ctx, args, s) => {{ mail = s; }});
           kernel.events.on("TESTAPP_Log", "onInserting", () => {{ const services = mail; {send} }});"#
    );
    let arm = function(
        "f",
        Mode::Async,
        &format!("kernel.actions.get('arm')(ctx, {{}}, services); {INSERT}"),
    );
    let mut run = Run::new(Limits::default(), vec![unit("s", &script)], vec![arm]);
    let error = run.call("f").expect_err("refused");
    assert_eq!(error.name, "ScriptUnsupportedError", "{error}");
    assert!(run.host.services.is_empty());
}

#[test]
fn an_unsettled_async_function_is_an_error() {
    let mut run = Run::new(
        Limits::default(),
        vec![],
        vec![function("f", Mode::Async, "await new Promise(() => {});")],
    );
    let error = run.call("f").expect_err("never settles");
    assert_eq!(error.message, "Function promise never settled");
    // Pending continuations must not survive into another request.
    assert!(!run.worker.is_alive());
}

#[test]
fn reloading_does_not_register_twice() {
    let script =
        r#"kernel.events.on("TESTAPP_Log", "onInserting", (e) => { e.record.f.text += "!"; });"#;
    for _ in 0..2 {
        let mut run = Run::new(
            Limits::default(),
            vec![unit("s", script)],
            vec![function(
                "f",
                Mode::Transactional,
                &format!("{INSERT} return 1;"),
            )],
        );
        run.call("f").unwrap();
        assert_eq!(run.host.row(LOG, 1).unwrap()["text"], "x!");
    }
}

fn probe(action: &str) -> std::process::Output {
    Command::new(command().program)
        .args(["probe", action])
        .env_clear()
        .output()
        .expect("probe")
}

#[test]
fn forbidden_system_calls_kill_the_process() {
    assert!(probe("nothing").status.success(), "sandbox must install");
    for action in [
        "open",
        "create",
        "socket",
        "unix-socket",
        "exec",
        "fork",
        "thread",
        "signal-parent",
        "signal-thread",
        "ptrace",
        "exec-memory",
    ] {
        let status = probe(action).status;
        assert_eq!(status.signal(), Some(libc::SIGSYS), "{action}: {status}");
    }
}

#[test]
fn inherited_descriptors_are_closed() {
    let file = std::fs::OpenOptions::new()
        .write(true)
        .open("/dev/null")
        .unwrap();
    // SAFETY: clearing close-on-exec of a descriptor this test owns.
    assert_eq!(
        unsafe { libc::fcntl(file.as_raw_fd(), libc::F_SETFD, 0) },
        0
    );
    let status = probe("inherited").status;
    assert!(status.success(), "{status}");
}

#[test]
fn the_environment_is_not_passed_on() {
    let program = Program {
        functions: vec![function("f", Mode::Transactional, "return 1;")],
        ..Program::default()
    };
    let (worker, _) = Worker::spawn(&command(), &program, Limits::default()).unwrap();
    let environment = std::fs::read(format!("/proc/{}/environ", worker.id()));
    // PR_SET_DUMPABLE=0 hides it even from the same user; if it is readable
    // (root), it holds the time zone only.
    if let Ok(environment) = environment {
        assert_eq!(environment, b"TZ=Asia/Bangkok\0");
    }
}

#[test]
fn no_scripts_run_if_the_filter_cannot_be_installed() {
    let refused = WorkerCommand {
        args: vec!["refused".into()],
        ..command()
    };
    let program = Program {
        scripts: vec![unit("s", "for (;;) {}")],
        ..Program::default()
    };
    let error = Worker::spawn(&refused, &program, quick())
        .err()
        .expect("must refuse");
    assert_eq!(error.name, "SandboxError", "{error}");
}

#[test]
fn a_load_time_loop_fails_the_start() {
    let program = Program {
        scripts: vec![unit("s", "for (;;) {}")],
        ..Program::default()
    };
    let error = Worker::spawn(&command(), &program, quick())
        .err()
        .expect("stopped");
    assert_eq!(error.name, "Timeout", "{error}");
}

#[test]
fn a_broken_async_function_does_not_cost_an_action_its_transaction() {
    let script =
        format!(r#"kernel.actions.set("f", (ctx) => {{ {INSERT} throw new Error("no"); }});"#);
    let program = Program {
        authorize_create: false,
        tables: tables(),
        scripts: vec![unit("s", &script)],
        functions: vec![function("f", Mode::Async, "((")],
    };
    let (worker, errors) = Worker::spawn(&command(), &program, Limits::default()).unwrap();
    assert_eq!(errors.len(), 1);
    let mut run = Run {
        worker,
        host: Memory::new(&program.tables),
    };
    assert_eq!(run.call("f").expect_err("throws").message, "no");
    assert_eq!(run.host.count(LOG), 0);
}

#[test]
fn a_host_that_swallows_a_worker_failure_cannot_revive_it() {
    struct Swallow;
    impl Host for Swallow {
        fn begin(&mut self) -> Result<(), ScriptError> {
            Ok(())
        }
        fn commit(&mut self) -> Result<(), ScriptError> {
            panic!("must not commit")
        }
        fn rollback(&mut self) -> Result<(), ScriptError> {
            Ok(())
        }
        fn call(&mut self, worker: &mut Worker, _: &str, p: Value) -> Result<Value, ScriptError> {
            let dispatch = Dispatch {
                kind: "validateWrite",
                event: None,
                table: LOG,
                handle: p["handle"].as_u64(),
                values: &p["values"],
            };
            let _ = worker.dispatch(self, USER, dispatch);
            Ok(json!({ "values": p["values"] }))
        }
    }
    let script = r#"kernel.hooks.register("TESTAPP_Log", { validateWrite() { for (;;) {} } });"#;
    let mut run = Run::new(
        quick(),
        vec![unit("s", script)],
        vec![function("f", Mode::Transactional, INSERT)],
    );
    let error = run
        .worker
        .invoke(&mut Swallow, USER, "f", "{}")
        .expect_err("dead");
    assert_eq!(error.name, "WorkerError", "{error}");
    assert!(!run.worker.is_alive());
}

#[test]
fn scripts_larger_than_one_request_still_load() {
    let limits = Limits {
        frame_bytes: 64 << 10,
        ..Limits::default()
    };
    let code = format!("return 1; // {}", "x".repeat(256 << 10));
    assert_eq!(Run::sync(limits, &code).call("f").unwrap(), json!(1));
}

/// The host applies the caller's policy; a script only sees the refusal.
#[test]
fn a_refusal_from_the_host_rolls_back_the_request() {
    let code = format!(
        r#"{INSERT} try {{ ctx.select("TESTAPP_Secret").count(); }}
           catch (e) {{ console.log(e.name, e.message); throw e; }}"#
    );
    let mut tables = tables();
    tables.push(json!({ "kind": "table", "name": "TESTAPP_Secret", "fields": [] }));
    let program = Program {
        tables,
        functions: vec![function("f", Mode::Transactional, &code)],
        ..Program::default()
    };
    let (worker, _) = Worker::spawn(&command(), &program, Limits::default()).unwrap();
    let mut run = Run {
        worker,
        host: Memory::new(&program.tables),
    };
    run.host.denied = Some("TESTAPP_Secret".into());
    let error = run.call("f").expect_err("denied");
    assert_eq!(error.name, "SecurityError", "{error}");
    assert_eq!(error.message, "Access denied: read on 'TESTAPP_Secret'");
    assert_eq!((run.host.count(LOG), run.host.depth()), (0, 0));
}

#[test]
fn urls_are_parsed_as_the_standard_says() {
    let mut run = Run::sync(
        Limits::default(),
        r#"
        const u = new URL("HTTPS://us%20er:pw@Example.TEST:8443/a/../b c?x=1&x=2&y=%20+z#frag");
        const parts = [u.href, u.protocol, u.username, u.password, u.host, u.hostname, u.port,
          u.pathname, u.search, u.hash, u.origin];
        const relative = new URL("../d?q", "http://example.test/a/b/c").href;
        const based = new URL("/p", new URL("http://example.test:80/x")).href;
        return [parts, relative, based, String(u) === u.href, u.toString() === u.href,
          JSON.stringify({ u: new URL("https://example.test") })];
        "#,
    );
    assert_eq!(
        run.call("f").unwrap(),
        json!([
            [
                "https://us%20er:pw@example.test:8443/b%20c?x=1&x=2&y=%20+z#frag",
                "https:",
                "us%20er",
                "pw",
                "example.test:8443",
                "example.test",
                "8443",
                "/b%20c",
                "?x=1&x=2&y=%20+z",
                "#frag",
                "https://example.test:8443"
            ],
            "http://example.test/a/d?q",
            "http://example.test/p",
            true,
            true,
            r#"{"u":"https://example.test/"}"#
        ])
    );
}

#[test]
fn text_that_is_no_url_is_a_type_error() {
    let mut run = Run::sync(
        Limits::default(),
        r#"
        const bad = [["not a url"], [""], ["/relative"], ["http://"], ["http://exa mple.test"],
          ["x", "also bad"], ["http://example.test", "bad base"], ["http://example.test/" + "a".repeat(9000)]];
        return [
          bad.map((args) => { try { new URL(...args); return "parsed"; } catch (e) { return e.constructor.name; } }),
          bad.map((args) => URL.canParse(...args)),
          URL.canParse("http://example.test"), URL.canParse("b", "http://example.test"),
          new URL("http://example.test/\ud800").pathname,
          new URL("http://B\u00fccher.example").hostname,
        ];
        "#,
    );
    assert_eq!(
        run.call("f").unwrap(),
        json!([
            vec!["TypeError"; 8],
            vec![false; 8],
            true,
            true,
            "/%EF%BF%BD",
            "xn--bcher-kva.example"
        ])
    );
}

#[test]
fn query_parameters_can_be_read() {
    let mut run = Run::sync(
        Limits::default(),
        r#"
        const q = new URL("http://example.test/?x=1&x=2&y=%20+z").searchParams;
        const seen = [];
        q.forEach((value, name) => seen.push(name + "=" + value));
        return [q.get("x"), q.getAll("x"), q.get("none"), q.has("y"), q.size, [...q], seen,
          [...q.keys()], [...q.values()], q.toString(), new URLSearchParams("?a=%26").get("a")];
        "#,
    );
    assert_eq!(
        run.call("f").unwrap(),
        json!([
            "1",
            ["1", "2"],
            null,
            true,
            3,
            [["x", "1"], ["x", "2"], ["y", "  z"]],
            ["x=1", "x=2", "y=  z"],
            ["x", "x", "y"],
            ["1", "2", "  z"],
            "x=1&x=2&y=++z",
            "&"
        ])
    );
}

/// Nothing may look changed and stay as it was.
#[test]
fn changing_a_url_fails_loudly() {
    let mut run = Run::sync(
        Limits::default(),
        r#"
        const u = new URL("http://example.test/?a=1");
        const tries = ["href", "protocol", "username", "password", "host", "hostname", "port",
          "pathname", "search", "hash", "origin", "searchParams"].map((name) => () => { u[name] = "x"; });
        for (const name of ["append", "set", "delete", "sort"]) tries.push(() => u.searchParams[name]("a", "2"));
        tries.push(() => new URLSearchParams({ a: 1 }));
        const names = tries.map((t) => { try { t(); return "ran"; } catch (e) { return e.constructor.name; } });
        return [names.filter((n) => n !== "ScriptUnsupportedError"), u.href];
        "#,
    );
    assert_eq!(
        run.call("f").unwrap(),
        json!([[], "http://example.test/?a=1"])
    );
}

#[test]
fn one_script_cannot_change_urls_for_another() {
    let tamper = r#"
        const tries = [
          () => { URL.prototype.toString = () => "no"; },
          () => Object.defineProperty(URL.prototype, "protocol", { get: () => "no:" }),
          () => { URL.canParse = () => true; },
          () => { globalThis.URL = null; },
          () => { URLSearchParams.prototype.get = () => "no"; },
        ];
        for (const t of tries) { try { t(); } catch (e) {} }
        JSON.parse = () => ({ protocol: "no:" });
        String.prototype.toWellFormed = () => "no";
        Reflect.apply = () => "no";
        globalThis.String = () => "no";
    "#;
    let mut run = Run::new(
        Limits::default(),
        vec![unit("s", tamper)],
        vec![function(
            "f",
            Mode::Transactional,
            r#"const u = new URL("http://example.test/?a=1");
               return [u.protocol, u.toString(), URL.canParse("x"), u.searchParams.get("a"),
                 typeof u.io, typeof URL.io, Object.keys(u)];"#,
        )],
    );
    assert_eq!(
        run.call("f").unwrap(),
        json!([
            "http:",
            "http://example.test/?a=1",
            false,
            "1",
            "undefined",
            "undefined",
            []
        ])
    );
}

/// The publication check of product programs, for one function body.
fn load_errors(code: &str) -> (Run, Vec<String>) {
    let program = Program {
        authorize_create: true,
        tables: tables(),
        functions: vec![function("f", Mode::Transactional, code)],
        ..Program::default()
    };
    let (worker, errors) = Worker::spawn(&command(), &program, Limits::default()).expect("worker");
    let run = Run {
        worker,
        host: Memory::new(&program.tables),
    };
    (run, errors.into_iter().map(|e| e.error).collect())
}

#[test]
fn property_names_and_object_keys_may_use_reserved_words() {
    let (mut run, errors) = load_errors(
        r#"
        const row = { process: 1, URL: 2, fetch: 3, kernel: 4,
          require: 5 };
        const own = [row.process, row?.URL, row . fetch, row.kernel, row.require];
        // The same spellings as properties of the global object reach nothing.
        const host = [this.require, this.process, this.module, this.exports, this?.fetch,
          this.XMLHttpRequest, this.WebSocket, this.fs, this.Buffer, this.setTimeout,
          this.setInterval, this.Intl, this.TextEncoder, this.TextDecoder, this.structuredClone,
          this.crypto, this.import, this.kernel];
        const g = this.globalThis;
        const indirect = [this.eval("typeof process"), this.Function("return typeof require")(),
          typeof g["pro" + "cess"]];
        return [own, host.filter((v) => v !== undefined).length, indirect];
        "#,
    );
    assert_eq!(errors, Vec::<String>::new());
    assert_eq!(
        run.call("f").unwrap(),
        json!([[1, 2, 3, 4, 5], 0, ["undefined", "undefined", "undefined"]])
    );
}

#[test]
fn reserved_words_as_identifiers_are_still_refused() {
    for code in [
        "process.exit(1);",
        "return [...process];",
        "return { process };",
        "return { [process]: 1 };",
        "return 1 ? process : 2;",
        "return [1, fetch];",
        "return f(1, require('fs'));",
        "return kernel.db;",
    ] {
        let (_, errors) = load_errors(code);
        assert!(
            errors.len() == 1 && errors[0].contains("is not available"),
            "{code}: {errors:?}"
        );
    }
}

#[test]
fn a_query_parameter_can_be_asked_for_with_its_value() {
    let mut run = Run::sync(
        Limits::default(),
        r#"
        const q = new URLSearchParams("a=1&a=2&b=&c=undefined");
        return [q.has("a", "2"), q.has("a", 1), q.has("a", "3"), q.has("b", ""), q.has("x", ""),
          q.has("a", undefined), q.has("x", undefined), q.has("c", undefined), q.has("b", null)];
        "#,
    );
    assert_eq!(
        run.call("f").unwrap(),
        json!([true, true, false, true, false, true, false, true, false])
    );
}

#[test]
fn the_parameters_of_a_url_may_be_longer_than_the_url_the_script_gave() {
    let mut run = Run::sync(
        Limits::default(),
        r#"
        const u = new URL("http://example.test/?a=" + "é".repeat(4000));
        let given;
        try { new URLSearchParams(u.search); given = "read"; } catch (e) { given = e.constructor.name; }
        return [u.search.length > 8192, u.searchParams.get("a").length, given];
        "#,
    );
    assert_eq!(run.call("f").unwrap(), json!([true, 4000, "TypeError"]));
}

#[test]
fn template_text_and_numbers_ending_in_a_dot_are_checked_as_the_language_reads_them() {
    for code in [
        "const x = 1; return `The import failed: ${x}`;",
        "return `process ${'require'} fetch \\` \\${process} $ { module }`;",
        "return `a ${ `b ${ { k: `eval` }.k } process` } fetch`;",
        "return `${1}process${2}`;",
        "const row = { a: `x`, process: 1 }; return row.process + `y`.length;",
        "return 1..toString() + 1.5.toString() + 1.0.valueOf();",
    ] {
        let (_, errors) = load_errors(code);
        assert_eq!(errors, Vec::<String>::new(), "{code}");
    }
    for (code, line, name) in [
        ("return `text ${process}`;", 1, "process"),
        ("return `a ${ `b ${ fetch('x') }` }`;", 1, "fetch"),
        ("return `${ { a: {} }.a }${ require }`;", 1, "require"),
        ("return `http://example.test/${process.env}`;", 1, "process"),
        ("return `${...process}`;", 1, "process"),
        (
            "const s = `one\ntwo\n${1}\n`;\nreturn process;",
            5,
            "process",
        ),
        ("const n = 1.\nprocess.exit(n);", 2, "process"),
        ("const n = 1_000.\nfetch(n);", 2, "fetch"),
    ] {
        let (_, errors) = load_errors(code);
        assert!(
            errors.len() == 1 && errors[0].contains(&format!("line {line}: {name}")),
            "{code}: {errors:?}"
        );
    }
}

#[test]
fn regular_expressions_and_method_names_may_use_reserved_words() {
    let (mut run, errors) = load_errors(
        r#"
        const found = /process/.test("process");
        const short = { process() { return 1; }, async fetch() {}, *require() {},
          get module() { return 2; }, set module(v) {}, a: 1, crypto() {} };
        class Job {
          #process = 1
          process() { return this.#process; }
          static fetch() {}
          get module() { return 1; }
          set module(v) {}
          async *require() {}
          static async Buffer() {}
          exports = 1
          crypto() {}
          static { this.x = 1; }
        }
        let a = 8, b = 2;
        const division = a / b / a;
        const after = [(a) / 2, [a][0] / 2, a++ / 2, "x".length / 1, `${a / 2}` / 1];
        if (a) /fetch/.test("y");
        const pick = a ? /process/ : /fetch/;
        const cls = /[/]process\/fetch/gi.source.length > 0;
        const tick = /`/.test("`");
        const template = `process ${ /}`/.source } fetch`;
        return [found, short.process(), new Job().process(), division, cls, tick, after.length];
        "#,
    );
    assert_eq!(errors, Vec::<String>::new());
    assert_eq!(
        run.call("f").unwrap(),
        json!([true, 1, 1, 0.5, true, true, 5])
    );
}

#[test]
fn a_reserved_word_is_found_beyond_regular_expressions_and_divisions() {
    for (code, expected) in [
        (
            "const r = /`/;\nprocess.exit();\nconst t = `x`;",
            "line 2: process",
        ),
        ("if (args) /`/.test(args);\nfetch(`x`);", "line 2: fetch"),
        (
            "const a = 1;\nconst b = a / process / a;",
            "line 2: process",
        ),
        ("const o = {};\no.x++ / fetch / 1;", "line 2: fetch"),
        ("const q = { a: 1 } / crypto / 1;", "line 1: crypto"),
        ("{ }\n/`/.test('');\r\nrequire(`x`);", "line 3: require"),
        ("const o = { process };", "line 1: process"),
        ("const o = { [process]() {} };", "line 1: process"),
        ("const o = { a: [1, fetch()] };", "line 1: fetch"),
        ("const o = { a: fetch() };", "line 1: fetch"),
        ("class A { x = fetch() }", "line 1: fetch"),
        ("class A {\n m() { fetch() }\n}", "line 2: fetch"),
        ("const a = {}; a.return / process / 1;", "line 1: process"),
        ("x = y ? { } : fetch;", "line 1: fetch"),
    ] {
        let (_, errors) = load_errors(code);
        assert_eq!(errors.len(), 1, "{code}: {errors:?}");
        assert!(errors[0].contains(expected), "{code}: {errors:?}");
    }
}

#[test]
fn a_function_expression_is_a_value_that_can_be_divided() {
    for code in [
        "return function () {} / process / 2;",
        "const x = function named(a = {}) {} / process / 1;",
        "return [async function () {} / process / 2];",
        "const o = { a: function* () {} / process / 1 };",
        "return args ? 1 : function () {} / process / 2;",
    ] {
        let (_, errors) = load_errors(code);
        assert!(
            errors.len() == 1 && errors[0].contains("line 1: process"),
            "{code}: {errors:?}"
        );
    }
    for code in [
        "function f() {}\n/process/.test('x');",
        "const a = 1\nasync function f() {}\n/process/.test('x');",
        "if (args) {} else function g() {}\n/process/.test('x');",
        "label: function h() {}\n/process/.test('x');",
        "return\nfunction f() {}\n/process/.test('x');",
    ] {
        let (_, errors) = load_errors(code);
        assert_eq!(errors, Vec::<String>::new(), "{code}");
    }
}

#[test]
fn a_class_expression_is_a_value_that_can_be_divided() {
    for code in [
        "return class {} / process / 2;",
        "const C = class {} / process / 1;",
        "const C = class Named { m() {} } / process / 1;",
        "return (class {} / process / 2);",
        "return [1, class {} / process / 2];",
        "const f = () => class {} / process / 2;",
        "return args ? class {} / process / 2 : 1;",
        "return args ? 1 : class {} / process / 2;",
        "const o = { a: class {} / process / 1 };",
        "return class extends Object {} / process / 2;",
        "return class extends mix(Object, {}) {} / process / 2;",
        "return class extends { a: Object }.a {} / process / 2;",
        "return class extends class {} {} / process / 2;",
        "return class extends class Base {} { m() {} } / process / 2;",
        "return class extends function () {} {} / process / 2;",
        "return class { static x = class {} / process / 1 };",
        "class A { m() { return class {} / process / 1; } }",
        "return class { class() {} } / process / 2;",
    ] {
        let (_, errors) = load_errors(code);
        assert!(
            errors.len() == 1 && errors[0].contains("line 1: process"),
            "{code}: {errors:?}"
        );
    }
}

#[test]
fn a_regular_expression_may_follow_a_class_declaration() {
    for code in [
        "class A {}\n/process/.test('x');",
        "class A {} /process/.test('x');",
        "class A extends Object {}\n/process/.test('x');",
        "class A extends class {} {}\n/process/.test('x');",
        "class A extends { a: Object }.a {}\n/process/.test('x');",
        "const a = 1\nclass A {}\n/process/.test('x');",
        "switch (args) { case 1: class A {}\n/process/.test('x'); }",
        "return\nclass A {}\n/process/.test('x');",
        "if (args) { class A {} /process/.test('x'); }",
    ] {
        let (_, errors) = load_errors(code);
        assert_eq!(errors, Vec::<String>::new(), "{code}");
    }
}

#[test]
fn a_member_of_a_class_or_object_may_be_named_like_a_reserved_word() {
    for code in [
        "class A extends class {} { process() {} }",
        "class A extends { fetch() {} }.constructor { process() {} }",
        "const o = { class: 1, f() { return 2; } };",
        "const o = { class() { return 1; } };",
    ] {
        let (_, errors) = load_errors(code);
        assert_eq!(errors, Vec::<String>::new(), "{code}");
    }
    // A member named `class` opens no class: the value after it is an object.
    let code = "class A { class = { process } }";
    let (_, errors) = load_errors(code);
    assert!(
        errors.len() == 1 && errors[0].contains("line 1: process"),
        "{errors:?}"
    );
}

#[test]
fn extends_is_a_keyword_only_where_a_class_extends_another() {
    for code in [
        "class C { extends\nprocess\n}",
        "class C { static extends\nprocess\n}",
        "class C { a; extends\nprocess() {} }",
        "const o = { extends: 1 }; class C extends Object { extends\nprocess\n}",
    ] {
        let (_, errors) = load_errors(code);
        assert_eq!(errors, Vec::<String>::new(), "{code}");
    }
    for code in [
        "return class\nextends { a: Object }.a {} / process / 2;",
        "return class Named\nextends function () {} {} / process / 2;",
    ] {
        let (_, errors) = load_errors(code);
        assert!(
            errors.len() == 1 && errors[0].contains("process"),
            "{code}: {errors:?}"
        );
    }
}

#[test]
fn a_property_named_extends_does_not_change_how_a_class_body_is_read() {
    for code in [
        "class C extends bases.class.extends {}\n/process/.test('x');",
        "class C extends bases?.class.extends {} /process/.test('x');",
        "class C extends bases.class?.extends {}\n/process/.test('x');",
    ] {
        let (_, errors) = load_errors(code);
        assert_eq!(errors, Vec::<String>::new(), "{code}");
    }
    for code in [
        "return class extends bases.class.extends {} / process / 2;",
        "class C extends bases.class.extends { m() { process } }",
        "class C extends bases.class.extends { x = process }",
    ] {
        let (_, errors) = load_errors(code);
        assert!(
            errors.len() == 1 && errors[0].contains("line 1: process"),
            "{code}: {errors:?}"
        );
    }
}

#[test]
fn a_class_or_function_after_of_in_a_for_head_is_a_value() {
    for code in [
        "for (const x of class {} / process / 2) {}",
        "for (x of class Named { m() {} } / process / 2) {}",
        "for (const [a] of class {} / process / 2) {}",
        "for ({ a } of class extends Object {} / process / 2) {}",
        "for (a.b of class {} / process / 2) {}",
        "for (const of of class {} / process / 2) {}",
        "async function f() { for await (const x of class {} / process / 2) {} }",
        "for (const x of function () {} / process / 2) {}",
        "for (const x of async function () {} / process / 2) {}",
    ] {
        let (_, errors) = load_errors(code);
        assert!(
            errors.len() == 1 && errors[0].contains("line 1: process"),
            "{code}: {errors:?}"
        );
    }
    for code in [
        "for (const x of class {}) /process/.test(x);",
        "for (const x of [class {}]) { class A {} /process/.test(x); }",
        // Here `of` is only a name, and the next line starts a declaration.
        "let of = 1, y = of\nclass A {}\n/process/.test('x');",
        "if (args) of\nclass A {}\n/process/.test('x');",
        "for (;;) { a.of\nclass A {}\n/process/.test('x'); }",
    ] {
        let (_, errors) = load_errors(code);
        assert_eq!(errors, Vec::<String>::new(), "{code}");
    }
}

#[test]
fn a_field_named_class_opens_no_class() {
    for code in [
        "class A { class\nm() { process } }",
        "class A { static class\nm() { process } }",
        "class A { a; class\nm() { process } }",
        "class A { a = 1\nclass\nm() { process } }",
        "class A { n() {}\nclass\nm() { process } }",
        "class A { class\nstatic { process } }",
        "class A { class\nb = { process } }",
        "class A { x = class B { class\nm() { process } } }",
        "class A { class; m() { process } }",
        "class A { class = 1\nm() { process } }",
    ] {
        let (_, errors) = load_errors(code);
        assert!(
            errors.len() == 1 && errors[0].contains("process"),
            "{code}: {errors:?}"
        );
    }
    for code in [
        "class A { class\nprocess() {} }",
        "class A { class\nprocess\n}",
        "class A { class\nm() {}\nprocess() {} }",
        "class A { class\nm() {} }\n/process/.test('x');",
        "class A { static x = 1; static { class B {} /process/.test('x'); } }",
    ] {
        let (_, errors) = load_errors(code);
        assert_eq!(errors, Vec::<String>::new(), "{code}");
    }
    // After `=`, `*` and the like, `class` still starts an expression on its own line.
    for code in [
        "class A { x =\nclass {} / process / 1 }",
        "class A { x = 2 *\nclass {} / process / 1 }",
        "class A { x = class\nB {} / process / 1 }",
    ] {
        let (_, errors) = load_errors(code);
        assert!(
            errors.len() == 1 && errors[0].contains("process"),
            "{code}: {errors:?}"
        );
    }
}

#[test]
fn a_field_named_like_a_keyword_is_followed_by_a_member_named_class() {
    let names = [
        "new",
        "do",
        "in",
        "of",
        "return",
        "typeof",
        "delete",
        "void",
        "instanceof",
        "throw",
        "case",
        "yield",
        "await",
        "else",
        "break",
        "continue",
        "static of",
        "static",
        "get",
        "set",
        "async",
    ];
    for name in names {
        for code in [
            format!("class A {{ {name}\nclass\nm() {{ process }} }}"),
            format!("class A {{ a() {{}} {name}\nclass\nm() {{ process }} }}"),
            format!("class A {{ a; {name}\nclass\nm() {{ process }} }}"),
            format!("class A {{ {name};\nclass\nm() {{ process }} }}"),
        ] {
            let (_, errors) = load_errors(&code);
            assert!(
                errors.len() == 1 && errors[0].contains("process"),
                "{code}: {errors:?}"
            );
        }
    }
    // A field with a value may end its line before the name.
    for name in ["new", "do", "of", "yield"] {
        let code = format!("class A {{ a = 1\n{name}\nclass\nm() {{ process }} }}");
        let (_, errors) = load_errors(&code);
        assert!(
            errors.len() == 1 && errors[0].contains("process"),
            "{code}: {errors:?}"
        );
    }
    // In a value, the keyword still takes the class on the next line.
    for code in [
        "class A { x = new\nclass {} / process / 1 }",
        "class A { x = typeof\nclass {} / process / 1 }",
        "class A { x = a in\nclass {} / process / 1 }",
        "class A { x = a\nin\nclass {} / process / 1 }",
        "class A { x = a\ninstanceof\nclass {} / process / 1 }",
        "class A { x = 1 +\nnew\nclass {} / process / 1 }",
        "class A extends new\nclass {} / process / 1 {}",
        // A `}` that closes a value does not start a member.
        "class A { x = {} instanceof\nclass {} / process / 1 }",
        "class A { x = {} in\nclass {} / process / 1 }",
        "class A { x = function () {} instanceof\nclass {} / process / 1 }",
        "class A { x = class {} in\nclass {} / process / 1 }",
    ] {
        let (_, errors) = load_errors(code);
        assert!(
            errors.len() == 1 && errors[0].contains("process"),
            "{code}: {errors:?}"
        );
    }
}

#[test]
fn a_line_after_break_or_continue_may_start_with_a_regular_expression() {
    for code in [
        "for (;;) { break\n/process/.test('x'); }",
        "for (;;) { continue\n/process/.test('x'); }",
        "a: for (;;) { break a\n/process/.test('x'); }",
        "a: for (;;) { continue a // next\n/process/.test('x'); }",
    ] {
        let (_, errors) = load_errors(code);
        assert_eq!(errors, Vec::<String>::new(), "{code}");
    }
    let code = "const o = {};\no.break\n/ process / 1;";
    let (_, errors) = load_errors(code);
    assert!(
        errors.len() == 1 && errors[0].contains("line 3: process"),
        "{errors:?}"
    );
}

/// The check reads the code as it goes: many tiny tokens need no memory of
/// their own. The limits are the server's for this much code.
#[test]
fn code_of_very_many_tiny_tokens_is_checked_within_the_memory_of_its_size() {
    let code = format!("{}\nprocess.exit();", ";".repeat(10 << 20));
    let program = Program {
        authorize_create: true,
        functions: vec![function("f", Mode::Transactional, &code)],
        ..Program::default()
    };
    let limits = Limits {
        memory_bytes: (64 << 20) + 8 * code.len(),
        load_cpu_ms: 60_000,
        load_wall_ms: 90_000,
        ..Limits::default()
    };
    let (_, errors) = Worker::spawn(&command(), &program, limits).expect("worker");
    assert_eq!(errors.len(), 1, "{errors:?}");
    assert!(errors[0].error.contains("line 2: process"), "{errors:?}");
}
