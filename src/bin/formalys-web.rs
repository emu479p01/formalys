#[path = "../web/mod.rs"]
mod web;

#[tokio::main(worker_threads = 2)]
async fn main() -> std::process::ExitCode {
    let args = std::env::args_os()
        .skip(1)
        .map(|s| s.into_string().ok())
        .collect::<Option<Vec<_>>>();
    match web::run(&args.unwrap_or_default()).await {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("{}", e.1);
            std::process::ExitCode::FAILURE
        }
    }
}
