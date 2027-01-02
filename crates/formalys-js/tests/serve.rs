//! A worker that serves published code: only scripts load at the start, and a
//! function is compiled when it is first asked for.

mod support;

use std::sync::Arc;

use formalys_js::{Function, Limits, Mode, Prepared, Program, Script, ScriptError, Worker};
use serde_json::{Value, json};
use support::{Memory, USER, command};

fn function(name: &str, mode: Mode, code: &str) -> Function {
    Function {
        name: name.into(),
        mode,
        code: code.into(),
        extensions: Vec::new(),
    }
}

fn serve(scripts: &[&str], functions: Vec<Function>) -> Worker {
    let program = Program {
        authorize_create: true,
        tables: Vec::new(),
        scripts: scripts
            .iter()
            .enumerate()
            .map(|(i, code)| Script {
                name: format!("s{i}"),
                code: (*code).into(),
            })
            .collect(),
        functions,
    };
    let prepared = Arc::new(Prepared::to_serve(&program));
    let (worker, errors) =
        Worker::start_prepared(&command(), prepared, Limits::default()).expect("worker");
    assert_eq!(errors, []);
    worker
}

fn call(worker: &mut Worker, name: &str) -> Result<Value, ScriptError> {
    let done = worker.invoke(&mut Memory::new(&[]), USER, name, "{}")?;
    Ok(done
        .value
        .map_or(Value::Null, |v| serde_json::from_str(&v).expect("json")))
}

#[test]
fn a_function_is_compiled_when_it_is_asked_for() {
    let mut outer = function(
        "outer",
        Mode::Transactional,
        "return [kernel.actions.has('inner'), kernel.actions.get('inner')(ctx, args, services)];",
    );
    outer.extensions.push(Script {
        name: "more".into(),
        code: "return next().concat('extended');".into(),
    });
    let functions = vec![
        outer,
        function("inner", Mode::Transactional, "return 'inner';"),
        function(
            "waits",
            Mode::Async,
            "return await Promise.resolve('async');",
        ),
        // Refused at publication; a worker that serves does not look again.
        function(
            "named",
            Mode::Transactional,
            "const process = 1; return process;",
        ),
        function("broken", Mode::Transactional, "return (;"),
    ];
    let mut worker = serve(&[], functions);
    assert_eq!(
        worker.actions(),
        ["outer", "inner", "waits", "named", "broken"]
    );
    assert_eq!(
        call(&mut worker, "outer").unwrap(),
        json!([true, "inner", "extended"])
    );
    assert_eq!(call(&mut worker, "waits").unwrap(), json!("async"));
    assert_eq!(call(&mut worker, "named").unwrap(), json!(1));
    let error = call(&mut worker, "broken").unwrap_err();
    assert_eq!(error.name, "ScriptLoadError", "{error}");
    assert!(error.message.contains("'broken'"), "{error}");
}

#[test]
fn scripts_see_the_functions_they_list() {
    let mut worker = serve(
        &["kernel.actions.set('list', () => {
            const names = [...kernel.actions.keys()];
            const types = [...kernel.actions.values()].map((f) => typeof f);
            return [names, types];
        });"],
        vec![function("f", Mode::Transactional, "return 1;")],
    );
    assert_eq!(
        call(&mut worker, "list").unwrap(),
        json!([["list", "f"], ["function", "function"]])
    );
}

#[test]
fn the_map_methods_read_a_function_that_is_not_loaded_yet() {
    let mut worker = serve(
        &["kernel.actions.set('read', (ctx, args, s) =>
            Map.prototype.get.call(kernel.actions, 'f')(ctx, args, s));"],
        vec![function("f", Mode::Transactional, "return 7;")],
    );
    assert_eq!(call(&mut worker, "read").unwrap(), json!(7));
}

#[test]
fn listing_the_functions_does_not_load_them() {
    let mut worker = serve(
        &["kernel.actions.set('list', (ctx, args, s) => {
            const all = new Map(kernel.actions.entries());
            const types = [];
            kernel.actions.forEach((f) => types.push(typeof f));
            return [all.get('good')(ctx, args, s), types.length, [...kernel.actions.values()].length];
        });"],
        vec![
            function("good", Mode::Transactional, "return 1;"),
            function("broken", Mode::Transactional, "return ("),
        ],
    );
    assert_eq!(call(&mut worker, "list").unwrap(), json!([1, 3, 3]));
    let error = call(&mut worker, "broken").unwrap_err();
    assert_eq!(error.name, "ScriptLoadError", "{error}");
}

#[test]
fn each_function_is_one_object_however_it_is_read() {
    let mut worker = serve(
        &["kernel.actions.set('same', () => {
            const map = kernel.actions;
            const read = () => [
                Map.prototype.get.call(map, 'f'),
                [...map.values()][1],
                [...map.entries()][1][1],
                [...map][1][1],
                new Map(map).get('f'),
                (() => { let found; map.forEach((v, k) => { if (k === 'f') found = v; }); return found; })(),
            ];
            const before = read();
            const got = map.get('f');
            const all = [...before, got, ...read(), map.get('f')];
            return [all.every((f) => f === got), got()];
        });"],
        vec![function("f", Mode::Transactional, "return 7;")],
    );
    assert_eq!(call(&mut worker, "same").unwrap(), json!([true, 7]));
    assert_eq!(call(&mut worker, "f").unwrap(), json!(7));
    assert_eq!(call(&mut worker, "same").unwrap(), json!([true, 7]));
}

#[test]
fn a_function_that_does_not_load_says_so_when_it_is_asked_for() {
    let mut worker = serve(
        &["kernel.actions.set('ask', () => {
            const listed = [...kernel.actions.values()][1];
            const messages = [];
            for (const read of [() => kernel.actions.get('broken'), () => listed()]) {
                try { read(); } catch (error) { messages.push(error.message.split(':')[0]); }
            }
            return messages;
        });"],
        vec![function("broken", Mode::Transactional, "return (")],
    );
    assert_eq!(
        call(&mut worker, "ask").unwrap(),
        json!(["Function 'broken'", "Function 'broken'"])
    );
}

#[test]
fn an_async_function_with_extensions_is_still_seen_as_async_when_asked_for() {
    let mut waits = function("waits", Mode::Async, "return 1;");
    waits.extensions.push(Script {
        name: "more".into(),
        code: "return await next();".into(),
    });
    let mut worker = serve(
        &["kernel.actions.set('kind', () => kernel.actions.get('waits').constructor.name);"],
        vec![waits],
    );
    assert_eq!(call(&mut worker, "kind").unwrap(), json!("AsyncFunction"));
    assert_eq!(call(&mut worker, "waits").unwrap(), json!(1));
}

#[test]
fn an_async_function_is_not_registered_as_a_handler_whatever_was_done_to_it() {
    // Each change is made to the listed function before anything has loaded it.
    for change in [
        "Object.freeze(listed)",
        "Object.preventExtensions(listed)",
        "Object.defineProperty(listed, 'constructor', { value: Function })",
        "Object.setPrototypeOf(listed, Function.prototype)",
        "WeakSet.prototype.has = () => false",
    ] {
        let mut extended = function("extended", Mode::Async, "return 1;");
        extended.extensions.push(Script {
            name: "more".into(),
            code: "return await next();".into(),
        });
        let script = format!(
            "kernel.actions.set('register', () => {{
                const refused = [];
                for (const name of ['extended', 'plain']) {{
                    const listed = new Map(kernel.actions.entries()).get(name);
                    {change};
                    for (const read of [() => listed, () => kernel.actions.get(name)]) {{
                        try {{ kernel.events.on('T', 'onInserting', read()); refused.push(false); }}
                        catch (error) {{ refused.push(error.message.includes('async lifecycle')); }}
                    }}
                }}
                return refused;
            }});"
        );
        let mut worker = serve(
            &[&script],
            vec![extended, function("plain", Mode::Async, "return 2;")],
        );
        assert_eq!(
            call(&mut worker, "register").unwrap(),
            json!([true, true, true, true]),
            "{change}"
        );
        assert_eq!(call(&mut worker, "extended").unwrap(), json!(1), "{change}");
    }
}

#[test]
fn a_load_tells_what_the_scripts_listen_to() {
    let worker = serve(
        &[
            "kernel.events.on('A', 'onInserting', () => {});",
            "Map.prototype.keys = () => []; kernel.hooks.register('B', { initValue: () => {} });",
        ],
        Vec::new(),
    );
    let listens = worker.listens().expect("told");
    assert!(listens.handles("A", Some("onInserting")));
    assert!(!listens.handles("A", Some("onUpdating")));
    assert!(!listens.handles("A", None));
    assert!(listens.handles("B", None));
    // A promise that still waits may register more.
    let later = serve(
        &["Promise.resolve().then(() => kernel.events.on('A', 'onInserting', () => {}));"],
        Vec::new(),
    );
    assert!(later.listens().is_none());
}
