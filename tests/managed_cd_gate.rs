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
fn managed_cd_authorizes_resolved_directory_before_change() {
    let root = std::env::temp_dir().join(format!(
        "rubash-managed-cd-{}-{}",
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

    let seen = Arc::new(Mutex::new(Vec::<(String, Vec<String>, PathBuf)>::new()));
    let recorded = Arc::clone(&seen);
    let denied_string = denied.to_string_lossy().into_owned();
    managed::install(move |kind, target, args, cwd| {
        if kind == Kind::Cwd && target == "cd" {
            recorded.lock().unwrap().push((
                target.to_owned(),
                args.to_vec(),
                cwd.to_path_buf(),
            ));
            return args.first().map(String::as_str) != Some(denied_string.as_str());
        }
        true
    })
    .expect("managed callback installs once");

    let mut executor = Executor::new();
    run(&mut executor, "cd allowed\n").expect("allowed cd succeeds");
    assert_eq!(
        std::fs::canonicalize(executor.session_cwd()).unwrap(),
        allowed
    );
    {
        let seen = seen.lock().unwrap();
        let last = seen.last().expect("cd authorization recorded");
        assert_eq!(last.0, "cd");
        assert_eq!(last.1, vec![allowed.to_string_lossy().into_owned()]);
        assert_eq!(last.2, root);
    }

    let script = format!("cd {}\n", denied.display());
    let result = run(&mut executor, &script);
    assert!(
        matches!(result, Err(ExecuteError::HostCancelled)),
        "denied cd must unwind, got {result:?}"
    );
    assert!(managed::denied());
    assert_eq!(
        std::fs::canonicalize(executor.session_cwd()).unwrap(),
        allowed
    );
    {
        let seen = seen.lock().unwrap();
        let last = seen.last().expect("denied cd authorization recorded");
        assert_eq!(last.1, vec![denied.to_string_lossy().into_owned()]);
        assert_eq!(last.2, allowed);
    }

    drop(_restore);
    let _ = std::fs::remove_dir_all(&root);
}
