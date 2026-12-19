use formalys::Store;
use std::{env, fs::File, io::Read, path::Path, process::ExitCode};

const HELP: &str = "Formalys • local DEV sandbox (simulated actors, synthetic data only)
Usage: formalys DB INSTANCE https://NAME.test ACTOR COMMAND APP [ARGS...]

  operator init system            Create a new database
  operator create APP ADMIN       Create an app with its first admin
  ADMIN grant APP USER            Grant app membership
  USER access APP                 Show own role, revision and active version
  deployer preview APP FILE       Validate JSON and print a preview token
  deployer apply APP FILE TOKEN   Deploy the previewed bytes
  deployer rollback APP REV       Restore the previous version at current REV
  auditor audit APP               Print the app's prior events as JSON lines";

fn read_package(path: &Path) -> Option<Vec<u8>> {
    if !path.symlink_metadata().ok()?.is_file() {
        return None;
    }
    let file = File::open(path).ok()?;
    if !file.metadata().ok()?.is_file() {
        return None;
    }
    let mut body = Vec::new();
    file.take(16_385).read_to_end(&mut body).ok()?;
    Some(body)
}

fn run(args: &[String]) -> Result<String, String> {
    if matches!(args,[flag] if flag=="--help" || flag=="-h") {
        return Ok(HELP.into());
    }
    let [db, instance, url, actor, command, app, params @ ..] = args else {
        return Err(HELP.into());
    };
    // Print only well-formed context. Never echo a malformed URL containing credentials.
    formalys::validate_context(instance, url)?;
    eprintln!("DEV | {instance} | {url}");
    let init = command == "init";
    if init && (actor != "operator" || app != "system" || !params.is_empty()) {
        return Err("expected operator init system".into());
    }
    let mut store = Store::open(Path::new(db), instance, url, init)?;
    if init {
        return Ok("initialized DEV".into());
    }
    let body = match (actor.as_str(), command.as_str(), params) {
        ("deployer", "preview", [file]) | ("deployer", "apply", [file, _]) => {
            read_package(Path::new(file))
        }
        _ => None,
    };
    store.execute(actor, command, app, params, body.as_deref())
}

fn main() -> ExitCode {
    let args = env::args_os()
        .skip(1)
        .map(|arg| {
            arg.into_string()
                .map_err(|_| "arguments must be UTF-8".to_owned())
        })
        .collect::<Result<Vec<_>, _>>();
    match args.and_then(|args| run(&args)) {
        Ok(msg) => {
            if !msg.is_empty() {
                println!("{msg}")
            }
            ExitCode::SUCCESS
        }
        Err(msg) => {
            eprintln!("{msg}");
            ExitCode::FAILURE
        }
    }
}
