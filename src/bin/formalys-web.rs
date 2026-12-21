#[path = "../web/mod.rs"]
mod web;

fn main() -> std::process::ExitCode {
    // Enter the isolated worker before Tokio creates any runtime threads.
    if std::env::args_os()
        .skip(1)
        .eq([std::ffi::OsStr::new("--js-worker")])
    {
        return formalys_js::worker_main();
    }
    run_server()
}

#[tokio::main(worker_threads = 2)]
async fn run_server() -> std::process::ExitCode {
    let args = std::env::args_os()
        .skip(1)
        .map(|s| s.into_string().ok())
        .collect::<Option<Vec<_>>>();
    let args = args.unwrap_or_default();
    if args == ["--about"] {
        println!("{}", web::about_json());
        return std::process::ExitCode::SUCCESS;
    }
    if args == ["--update-protocol"] {
        println!("{{\"v\":1}}");
        return std::process::ExitCode::SUCCESS;
    }
    if args.first().map(String::as_str) == Some("instance") {
        return match formalys::server::instance(&args[1..]).await {
            Ok(()) => std::process::ExitCode::SUCCESS,
            Err(e) => {
                eprintln!("{}", e.1);
                std::process::ExitCode::from(e.0)
            }
        };
    }
    match web::run(&args).await {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("{}", e.1);
            if e.1.starts_with("FORMALYS_ACTIVATION_FD") {
                std::process::ExitCode::from(2)
            } else {
                std::process::ExitCode::FAILURE
            }
        }
    }
}
