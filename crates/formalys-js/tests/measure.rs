//! Start time and memory of a worker by amount of code. Run by hand:
//! `cargo test --release -p formalys-js --test measure -- --ignored --nocapture`

mod support;

use std::sync::Arc;
use std::time::{Duration, Instant};

use formalys_js::{Function, Limits, Mode, Prepared, Program, Script, Worker};
use support::{Memory, USER, command};

const UNIT: usize = 8 << 10;

fn body(seed: usize) -> String {
    let mut code = String::new();
    let mut line = 0;
    while code.len() < UNIT {
        code.push_str(&format!(
            "const value{line} = {{ id: {seed} + {line}, name: 'item {line}', total: ({line} * 3) / 2 }};\n\
             if (value{line}.total > 100) {{ value{line}.name = `large \u{e01} ${{value{line}.id}}`; }}\n"
        ));
        line += 1;
    }
    code
}

fn program(mib: usize, scripts: bool) -> Program {
    let count = mib * (1 << 20) / UNIT;
    let mut program = Program {
        authorize_create: true,
        ..Program::default()
    };
    for i in 0..count {
        if scripts {
            program.scripts.push(Script {
                name: format!("s{i}"),
                code: format!(
                    "kernel.events.on('T{i}', 'onInserting', (e) => {{\n{}}});",
                    body(i)
                ),
            });
        } else {
            program.functions.push(Function {
                name: format!("f{i}"),
                code: body(i) + "return 1;",
                mode: Mode::Transactional,
                extensions: Vec::new(),
            });
        }
    }
    if scripts {
        program.functions.push(Function {
            name: "f0".into(),
            code: "return 1;".into(),
            mode: Mode::Transactional,
            extensions: Vec::new(),
        });
    }
    program
}

fn memory_kib(pid: u32, field: &str) -> u64 {
    let status = std::fs::read_to_string(format!("/proc/{pid}/status")).unwrap_or_default();
    status
        .lines()
        .find_map(|l| l.strip_prefix(field))
        .and_then(|v| v.trim().trim_end_matches(" kB").parse().ok())
        .unwrap_or(0)
}

#[test]
#[ignore = "measurement, run by hand"]
fn start_time_and_memory() {
    let sizes: Vec<usize> = std::env::var("MIB")
        .unwrap_or_else(|_| "1,10".into())
        .split(',')
        .map(|s| s.parse().unwrap())
        .collect();
    let heap: Option<usize> = std::env::var("HEAP_MIB").ok().map(|s| s.parse().unwrap());
    let base = Limits {
        load_cpu_ms: 120_000,
        load_wall_ms: 120_000,
        wall_ms: 120_000,
        ..Limits::default()
    };
    for scripts in [false, true] {
        for &mib in &sizes {
            let program = program(mib, scripts);
            // The heap the server gives this much code.
            let limits = Limits {
                memory_bytes: heap.unwrap_or(64 + 8 * mib) << 20,
                ..base
            };
            for check in [false, true] {
                let at = Instant::now();
                let prepared = Arc::new(if check {
                    Prepared::to_check(&program)
                } else {
                    Prepared::to_serve(&program)
                });
                let prepare = at.elapsed();
                let mut times: Vec<Duration> = Vec::new();
                let runs = if check { 1 } else { 5 };
                let (mut peak, mut rss, mut failed) = (0, 0, String::new());
                for _ in 0..runs {
                    let at = Instant::now();
                    match Worker::start_prepared(&command(), prepared.clone(), limits) {
                        Ok((mut worker, errors)) => {
                            if let Some(error) = errors.first() {
                                failed = error.error.clone();
                                break;
                            }
                            worker
                                .invoke(&mut Memory::new(&[]), USER, "f0", "{}")
                                .expect("call");
                            times.push(at.elapsed());
                            peak = memory_kib(worker.id(), "VmHWM:");
                            rss = memory_kib(worker.id(), "VmRSS:");
                        }
                        Err(error) => {
                            failed = error.to_string();
                            break;
                        }
                    }
                }
                times.sort();
                if !check && failed.is_empty() {
                    // Loaded ahead of its request, as the kept workers are.
                    let mut ready: Vec<Worker> = (0..4)
                        .map(|_| {
                            Worker::start_prepared(&command(), prepared.clone(), limits)
                                .expect("worker")
                                .0
                        })
                        .collect();
                    let four: u64 = ready.iter().map(|w| memory_kib(w.id(), "VmRSS:")).sum();
                    let mut calls: Vec<Duration> = ready
                        .iter_mut()
                        .map(|worker| {
                            let at = Instant::now();
                            worker
                                .invoke(&mut Memory::new(&[]), USER, "f0", "{}")
                                .expect("call");
                            at.elapsed()
                        })
                        .collect();
                    calls.sort();
                    println!(
                        "          {mib:3} MiB ready: call median {:?}, four workers rss {} MiB",
                        calls[calls.len() / 2],
                        four / 1024
                    );
                }
                println!(
                    "{:9} {mib:3} MiB {:5}: start+call median {:?}, prepare {prepare:?}, rss {} MiB, peak {} MiB {failed}",
                    if scripts { "scripts" } else { "functions" },
                    if check { "check" } else { "serve" },
                    times.get(times.len() / 2),
                    rss / 1024,
                    peak / 1024,
                );
            }
        }
    }
}
