//! Check that the actual distribution binary can start its own isolated runtime.
use formalys_js::{Function, Limits, Mode, Program, Worker, WorkerCommand};

#[test]
fn web_binary_starts_worker_before_tokio() {
    let command = WorkerCommand {
        program: env!("CARGO_BIN_EXE_formalys-web").into(),
        args: vec!["--js-worker".into()],
        time_zone: Some("UTC".into()),
    };
    let program = Program {
        functions: vec![Function {
            name: "Sales_Amount".into(),
            code: "return args.amount;".into(),
            mode: Mode::Transactional,
            extensions: vec![],
        }],
        ..Program::default()
    };
    let (worker, errors) = Worker::spawn(&command, &program, Limits::default()).unwrap();
    assert!(errors.is_empty(), "{errors:?}");
    assert_eq!(worker.actions(), ["Sales_Amount"]);
}
