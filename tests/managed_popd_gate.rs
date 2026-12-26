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
fn managed_popd_gates_resolved_cwd_before_move_and_stack_commit() {
    let root = std::env::temp_dir().join(format!(
        "rubash-managed-popd-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let allowed = root.join("allowed");
    std::fs::create_dir_all(&allowed).unwrap();
    let root = std::fs::canonicalize(&root).unwrap();
    let allowed = std::fs::canonicalize(&allowed).unwrap();
    let old_cwd = std::env::current_dir().unwrap();
    let _restore = RestoreCwd(old_cwd);
    std::env::set_current_dir(&root).unwrap();

    let seen = Arc::new(Mutex::new(Vec::<(String, Vec<String>, PathBuf)>::new()));
    let recorded = Arc::clone(&seen);
    let root_string = root.to_string_lossy().into_owned();
    managed::install(move |kind, target, args, cwd| {
        if kind == Kind::Cwd && (target == "pushd" || target == "popd") {
            recorded
                .lock()
                .unwrap()
                .push((target.to_owned(), args.to_vec(), cwd.to_path_buf()));
            return !(target == "popd" && args.first().map(String::as_str) == Some(root_string.as_str()));
        }
        true
    })
    .expect("managed callback installs once");

    let mut executor = Executor::new();
    run(&mut executor, "pushd allowed\n").expect("allowed pushd succeeds");
    let pwd_before = executor.env_vars_snapshot().get("PWD").cloned();
    let stack_before = executor
        .env_vars_snapshot()
        .get("__RUBASH_DIR_STACK")
        .cloned();

    let result = run(&mut executor, "popd\n");
    assert!(
        matches!(result, Err(ExecuteError::HostCancelled)),
        "denied popd must unwind, got {result:?}"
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
        assert_eq!(seen[0].0, "pushd");
        assert_eq!(seen[0].1, vec![allowed.to_string_lossy().into_owned()]);
        assert_eq!(seen[0].2, root);
        assert_eq!(seen[1].0, "popd");
        assert_eq!(seen[1].1, vec![root.to_string_lossy().into_owned()]);
        assert_eq!(seen[1].2, allowed);
    }

    drop(_restore);
    let _ = std::fs::remove_dir_all(&root);
}
