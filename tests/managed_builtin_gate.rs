use rubash::executor::{ExecuteError, Executor};
use rubash::lexer::tokenize;
use rubash::managed::{self, Kind};
use rubash::parser::parse;
use std::sync::{Arc, Mutex};

fn run(executor: &mut Executor, script: &str) -> Result<(), ExecuteError> {
    let tokens = tokenize(script);
    let ast = parse(&tokens);
    executor.execute_ast(&ast)
}

#[test]
fn managed_builtin_denial_precedes_redirect_and_body_effects() {
    let root = std::env::temp_dir().join(format!(
        "rubash-managed-builtin-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir_all(&root).unwrap();
    let root = std::fs::canonicalize(&root).unwrap();
    let old_cwd = std::env::current_dir().unwrap();
    std::env::set_current_dir(&root).unwrap();

    let seen = Arc::new(Mutex::new(Vec::<(Kind, String, Vec<String>)>::new()));
    let recorded = Arc::clone(&seen);
    managed::install(move |kind, target, args, _cwd| {
        recorded
            .lock()
            .unwrap()
            .push((kind, target.to_owned(), args.to_vec()));
        !(kind == Kind::Builtin && target == "printf")
    })
    .expect("managed callback installs once");

    let mut executor = Executor::new();
    let result = run(&mut executor, "printf should-not-write > denied.out\n");
    assert!(
        matches!(result, Err(ExecuteError::HostCancelled)),
        "denied builtin must unwind, got {result:?}"
    );
    assert!(managed::denied());
    assert!(!root.join("denied.out").exists());
    assert!(seen
        .lock()
        .unwrap()
        .iter()
        .any(|(kind, target, args)| *kind == Kind::Builtin
            && target == "printf"
            && args == &["should-not-write".to_string()]));

    let _ = std::env::set_current_dir(old_cwd);
    let _ = std::fs::remove_dir_all(&root);
}
