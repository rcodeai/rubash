use rubash::executor::{ExecuteError, Executor};
use rubash::lexer::tokenize;
use rubash::managed::{self, Kind};
use rubash::parser::parse;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

fn run(executor: &mut Executor, script: &str) -> Result<(), ExecuteError> {
    let tokens = tokenize(script);
    let ast = parse(&tokens);
    executor.execute_ast(&ast)
}

struct RestoreCwd(PathBuf);
impl Drop for RestoreCwd {
    fn drop(&mut self) {
        let _ = std::env::set_current_dir(&self.0);
    }
}

#[test]
fn managed_pushd_gates_resolved_cwd_before_stack_and_pwd_commit() {
    let root = std::env::temp_dir().join(format!(
        "rubash-managed-pushd-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let allowed = root.join("allowed");
    let denied = root.join("denied");
    std::fs::create_dir_all(&allowed).unwrap();
    std::fs::create_dir_all(&denied).unwrap();
    let root = std::fs::canonicalize(&root).unwrap();
    let allowed = std::fs::canonicalize(&allowed).unwrap();
    let denied = std::fs::canonicalize(&denied).unwrap();
    let old_cwd = std::env::current_dir().unwrap();
    let _restore = RestoreCwd(old_cwd);
    std::env::set_current_dir(&root).unwrap();

    let seen = Arc::new(Mutex::new(Vec::<(Vec<String>, PathBuf)>::new()));
    let recorded = Arc::clone(&seen);
    let denied_string = denied.to_string_lossy().into_owned();
    managed::install(move |kind, target, args, cwd| {
        if kind == Kind::Cwd && target == "pushd" {
            recorded
                .lock()
                .unwrap()
                .push((args.to_vec(), cwd.to_path_buf()));
            return args.first().map(String::as_str) != Some(denied_string.as_str());
        }
        true
    })
    .expect("managed callback installs once");

    let mut executor = Executor::new();
    run(&mut executor, "pushd allowed\n").expect("allowed pushd succeeds");
    assert_eq!(
        std::fs::canonicalize(executor.session_cwd()).unwrap(),
        allowed
    );
    let pwd_before = executor.env_vars_snapshot().get("PWD").cloned();
    let stack_before = executor
        .env_vars_snapshot()
        .get("__RUBASH_DIR_STACK")
        .cloned();

    let script = format!("pushd {}\n", denied.display());
    let result = run(&mut executor, &script);
    assert!(
        matches!(result, Err(ExecuteError::HostCancelled)),
        "denied pushd must unwind, got {result:?}"
    );
    assert!(managed::denied());
    assert_eq!(
        std::fs::canonicalize(executor.session_cwd()).unwrap(),
        allowed
    );
    assert_eq!(
        executor.env_vars_snapshot().get("PWD").cloned(),
        pwd_before
    );
    assert_eq!(
        executor
            .env_vars_snapshot()
            .get("__RUBASH_DIR_STACK")
            .cloned(),
        stack_before
    );
    {
        let seen = seen.lock().unwrap();
        assert_eq!(seen.len(), 2);
        assert_eq!(seen[0].0, vec![allowed.to_string_lossy().into_owned()]);
        assert_eq!(seen[0].1, root);
        assert_eq!(seen[1].0, vec![denied.to_string_lossy().into_owned()]);
        assert_eq!(seen[1].1, allowed);
    }

    drop(_restore);
    let _ = std::fs::remove_dir_all(&root);
}
