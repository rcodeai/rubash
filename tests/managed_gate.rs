use rubash::executor::{ExecuteError, Executor};
use rubash::lexer::tokenize;
use rubash::managed::{self, Kind};
use rubash::parser::parse;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

#[derive(Clone, Debug)]
struct Operation {
    kind: Kind,
    target: String,
    args: Vec<String>,
    cwd: PathBuf,
}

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
fn managed_gate_allows_then_denies_before_effects() {
    let root = std::env::temp_dir().join(format!(
        "rubash-managed-gate-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir_all(&root).unwrap();
    let root = std::fs::canonicalize(&root).unwrap();
    let old_cwd = std::env::current_dir().unwrap();
    let _restore = RestoreCwd(old_cwd);
    std::env::set_current_dir(&root).unwrap();

    let operations = Arc::new(Mutex::new(Vec::<Operation>::new()));
    let recorded = Arc::clone(&operations);
    managed::install(move |kind, target, args, cwd| {
        recorded.lock().unwrap().push(Operation {
            kind,
            target: target.to_owned(),
            args: args.to_vec(),
            cwd: cwd.to_path_buf(),
        });
        !(kind == Kind::Function && target == "blocked")
    })
    .expect("managed callback installs once");
    assert!(managed::active());
    assert!(managed::install(|_, _, _, _| true).is_err());

    let mut executor = Executor::new();
    run(
        &mut executor,
        "f() { printf f-body > func.out; }\n\
         f arg\n\
         :\n\
         [ 1 = 1 ] && printf test > test.out\n\
         eval 'printf eval > eval.out'\n\
         command printf cmd > cmd.out\n\
         builtin printf bi > bi.out\n",
    )
    .expect("allowed script runs");

    assert_eq!(std::fs::read_to_string(root.join("func.out")).unwrap(), "f-body");
    assert_eq!(std::fs::read_to_string(root.join("test.out")).unwrap(), "test");
    assert_eq!(std::fs::read_to_string(root.join("eval.out")).unwrap(), "eval");
    assert_eq!(std::fs::read_to_string(root.join("cmd.out")).unwrap(), "cmd");
    assert_eq!(std::fs::read_to_string(root.join("bi.out")).unwrap(), "bi");

    let recorded_ops = operations.lock().unwrap();
    let has = |kind: Kind, target: &str| {
        recorded_ops
            .iter()
            .any(|operation| operation.kind == kind && operation.target == target)
    };
    assert!(has(Kind::Function, "f"));
    assert!(has(Kind::Builtin, ":"));
    assert!(has(Kind::Builtin, "["));
    assert!(has(Kind::Builtin, "eval"));
    assert!(has(Kind::Builtin, "command"));
    assert!(has(Kind::Builtin, "builtin"));
    assert!(has(Kind::Builtin, "printf"));
    let function = recorded_ops
        .iter()
        .find(|operation| operation.kind == Kind::Function && operation.target == "f")
        .unwrap();
    assert_eq!(function.args, vec!["arg".to_string()]);
    assert_eq!(function.cwd, root);
    drop(recorded_ops);

    let result = run(
        &mut executor,
        "blocked() { printf should-not-run > blocked.out; }\nblocked\n",
    );
    assert!(
        matches!(result, Err(ExecuteError::HostCancelled)),
        "denied function must unwind, got {result:?}"
    );
    assert!(managed::denied());
    assert!(!root.join("blocked.out").exists());

    let called = Arc::clone(&operations);
    let before = called.lock().unwrap().len();
    let result = run(&mut executor, "printf after > after.out\n");
    assert!(matches!(result, Err(ExecuteError::HostCancelled)));
    assert!(!root.join("after.out").exists());
    assert_eq!(
        called.lock().unwrap().len(),
        before,
        "sticky denial must not consult the callback again"
    );
    drop(_restore);
    let _ = std::fs::remove_dir_all(&root);
}
