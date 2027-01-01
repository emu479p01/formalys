//! The child process: one QuickJS runtime speaking frames on stdin/stdout.

use std::cell::Cell;
use std::fs::File;
use std::io::Write;
use std::mem::ManuallyDrop;
use std::os::fd::FromRawFd;
use std::process::ExitCode;
use std::rc::Rc;

use rquickjs::context::EvalOptions;
use rquickjs::{CatchResultExt, Context, Exception, Function, Object, Runtime};

use crate::client::LOAD_BYTES;
use crate::protocol::{read_frame, write_frame};
use crate::{Limits, sandbox, source_check, web_url};

const PRELUDE: &str = include_str!("prelude.js");

fn thread_cpu_ms() -> u64 {
    let mut time = libc::timespec {
        tv_sec: 0,
        tv_nsec: 0,
    };
    // SAFETY: `time` is a valid out pointer.
    unsafe { libc::clock_gettime(libc::CLOCK_THREAD_CPUTIME_ID, &mut time) };
    time.tv_sec as u64 * 1_000 + time.tv_nsec as u64 / 1_000_000
}

fn pipe(fd: i32) -> ManuallyDrop<File> {
    // SAFETY: stdin and stdout stay open for the life of the process.
    ManuallyDrop::new(unsafe { File::from_raw_fd(fd) })
}

fn fatal(name: &str, message: &str) -> ExitCode {
    let frame = serde_json::json!({ "t": "fatal", "error": { "name": name, "message": message } });
    let _ = write_frame(&mut *pipe(1), frame.to_string().as_bytes());
    ExitCode::FAILURE
}

/// Entry point of the worker process. Call it before starting any thread.
pub fn worker_main() -> ExitCode {
    let Ok(first) = read_frame(&mut *pipe(0), LOAD_BYTES) else {
        return ExitCode::FAILURE;
    };
    let limits: Limits = match serde_json::from_slice(&first) {
        Ok(limits) => limits,
        Err(e) => return fatal("ProtocolError", &e.to_string()),
    };
    // The program is a frame of its own, so that it is not scanned for its end.
    let Some(program) = read_frame(&mut *pipe(0), LOAD_BYTES)
        .ok()
        .and_then(|bytes| String::from_utf8(bytes).ok())
    else {
        return ExitCode::FAILURE;
    };
    if let Err(e) = sandbox::enter(&limits) {
        return fatal("SandboxError", &e);
    }
    match run(limits, program) {
        Ok(()) => ExitCode::SUCCESS,
        Err((name, message)) => fatal(name, &message),
    }
}

fn run(limits: Limits, program: String) -> Result<(), (&'static str, String)> {
    let engine = |e: rquickjs::Error| ("EngineError", e.to_string());
    let runtime = Runtime::new().map_err(engine)?;
    runtime.set_memory_limit(limits.memory_bytes);
    runtime.set_max_stack_size(limits.stack_bytes);

    // Once the budget is spent the handler stays true, so the interrupt cannot
    // be swallowed: every further instruction fails until the process exits.
    let deadline = Rc::new(Cell::new(u64::MAX));
    let expired = Rc::new(Cell::new(false));
    {
        let (deadline, expired) = (deadline.clone(), expired.clone());
        runtime.set_interrupt_handler(Some(Box::new(move || {
            if thread_cpu_ms() > deadline.get() {
                expired.set(true);
            }
            expired.get()
        })));
    }

    let context = Context::full(&runtime).map_err(engine)?;
    let limit = limits.frame_bytes;
    let entry = context.with(|ctx| -> Result<_, (&'static str, String)> {
        let io = Object::new(ctx.clone()).map_err(engine)?;
        let send = Function::new(
            ctx.clone(),
            move |ctx: rquickjs::Ctx<'_>, frame: String| -> rquickjs::Result<()> {
                if frame.len() > limit {
                    return Err(Exception::throw_range(
                        &ctx,
                        "output exceeds the frame limit",
                    ));
                }
                write_frame(&mut *pipe(1), frame.as_bytes()).map_err(|_| std::process::exit(1))
            },
        );
        // The parent is trusted, and the code of one function may pass the
        // limit of a request's frames.
        let recv = Function::new(ctx.clone(), move || -> String {
            read_frame(&mut *pipe(0), LOAD_BYTES)
                .ok()
                .and_then(|bytes| String::from_utf8(bytes).ok())
                .unwrap_or_else(|| std::process::exit(1))
        });
        let url = Function::new(ctx.clone(), |input: String, base: Option<String>| {
            web_url::parts(&input, base.as_deref())
        });
        let query = Function::new(ctx.clone(), |input: String| web_url::query(&input));
        let check = Function::new(ctx.clone(), |code: String| source_check::check(&code));
        io.set("check", check.map_err(engine)?).map_err(engine)?;
        io.set("url", url.map_err(engine)?).map_err(engine)?;
        io.set("query", query.map_err(engine)?).map_err(engine)?;
        io.set("send", send.map_err(engine)?).map_err(engine)?;
        io.set("recv", recv.map_err(engine)?).map_err(engine)?;

        let mut options = EvalOptions::default();
        options.strict = true;
        let prelude: Function = ctx
            .eval_with_options(PRELUDE, options)
            .catch(&ctx)
            .map_err(|e| ("EngineError", e.to_string()))?;
        deadline.set(thread_cpu_ms() + limits.load_cpu_ms);
        let entry: Object = prelude
            .call((io, program))
            .catch(&ctx)
            .map_err(|e| ("EngineError", e.to_string()))?;
        Ok((
            rquickjs::Persistent::save(&ctx, entry.get::<_, Function>("handle").map_err(engine)?),
            rquickjs::Persistent::save(&ctx, entry.get::<_, Function>("finish").map_err(engine)?),
            rquickjs::Persistent::save(&ctx, entry.get::<_, Function>("loaded").map_err(engine)?),
        ))
    });
    let (handle, finish, loaded) = entry.map_err(|e| check(&expired, e))?;
    // Asked outside `with`, which holds the runtime.
    let pending = runtime.is_job_pending();
    context
        .with(|ctx| {
            let loaded = loaded.restore(&ctx).map_err(engine)?;
            loaded
                .call::<_, ()>((pending,))
                .catch(&ctx)
                .map_err(|e| ("EngineError", e.to_string()))
        })
        .map_err(|e| check(&expired, e))?;
    deadline.set(u64::MAX);

    loop {
        let Ok(frame) = read_frame(&mut *pipe(0), limit) else {
            // The parent closed the pipe. Exit without tearing the engine down.
            std::process::exit(0);
        };
        let frame = String::from_utf8(frame).map_err(|e| ("ProtocolError", e.to_string()))?;
        deadline.set(thread_cpu_ms() + limits.cpu_ms);
        let call = |f: &rquickjs::Persistent<Function<'static>>, argument: Option<&str>| {
            context.with(|ctx| {
                let f = f.clone().restore(&ctx).map_err(engine)?;
                match argument {
                    Some(argument) => f.call::<_, ()>((argument,)),
                    None => f.call::<_, ()>(()),
                }
                .catch(&ctx)
                .map_err(|e| ("EngineError", e.to_string()))
            })
        };
        call(&handle, Some(&frame)).map_err(|e| check(&expired, e))?;
        // Promise continuations of async functions. A failing job is consumed,
        // so carry on until the queue is empty or the budget is spent.
        context.with(|ctx| while !expired.get() && ctx.drain_jobs().is_err() {});
        if expired.get() {
            return Err(("Timeout", "CPU time limit exceeded".into()));
        }
        call(&finish, None).map_err(|e| check(&expired, e))?;
        deadline.set(u64::MAX);
        std::io::stdout().flush().ok();
    }
}

fn check(expired: &Cell<bool>, error: (&'static str, String)) -> (&'static str, String) {
    if expired.get() {
        ("Timeout", "CPU time limit exceeded".into())
    } else {
        error
    }
}
