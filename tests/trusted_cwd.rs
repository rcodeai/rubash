use rubash::api::Session;
use rubash::managed;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

struct RestoreCwd(PathBuf);
impl Drop for RestoreCwd {
    fn drop(&mut self) {
        let _ = std::env::set_current_dir(&self.0);
    }
}

#[test]
fn trusted_cwd_updates_shell_and_process_state_without_authorization() {
    let root = std::env::temp_dir().join(format!(
        "rubash-trusted-cwd-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let target = root.join("target");
    std::fs::create_dir_all(&target).unwrap();
    std::fs::write(root.join("file"), b"x").unwrap();
    let root = std::fs::canonicalize(&root).unwrap();
    let target = std::fs::canonicalize(&target).unwrap();
    let old_cwd = std::env::current_dir().unwrap();
    let _restore = RestoreCwd(old_cwd);
    std::env::set_current_dir(&root).unwrap();

    managed::begin_startup();
    let callback_calls = Arc::new(AtomicUsize::new(0));
    let counter = Arc::clone(&callback_calls);
    managed::install(move |_, _, _, _| {
        counter.fetch_add(1, Ordering::SeqCst);
        false
    })
    .expect("managed callback installs once");

    let mut session = Session::builder().build().expect("session builds");
    let pwd_before = session
        .environment_full()
        .into_iter()
        .find_map(|(name, value)| (name == "PWD").then_some(value));

    session
        .set_trusted_cwd(&target)
        .expect("trusted post-startup cwd succeeds");
    assert_eq!(callback_calls.load(Ordering::SeqCst), 0);
    assert_eq!(std::fs::canonicalize(session.cwd()).unwrap(), target);
    assert_eq!(
        std::fs::canonicalize(std::env::current_dir().unwrap()).unwrap(),
        target
    );
    let environment: HashMap<String, String> = session.environment_full().into_iter().collect();
    let session_cwd = session.cwd().to_string_lossy().into_owned();
    let expected_pwd = Session::shell_pwd_display_path(&session_cwd);
    assert_eq!(environment.get("PWD"), Some(&expected_pwd));
    assert_eq!(environment.get("OLDPWD"), pwd_before.as_ref());

    let missing = root.join("missing");
    assert!(session.set_trusted_cwd(Path::new("relative")).is_err());
    assert!(session.set_trusted_cwd(&root.join("file")).is_err());
    assert!(session.set_trusted_cwd(&missing).is_err());
    assert_eq!(callback_calls.load(Ordering::SeqCst), 0);
    assert_eq!(std::fs::canonicalize(session.cwd()).unwrap(), target);
    assert_eq!(
        std::fs::canonicalize(std::env::current_dir().unwrap()).unwrap(),
        target
    );
    let unchanged: HashMap<String, String> = session.environment_full().into_iter().collect();
    assert_eq!(unchanged.get("PWD"), environment.get("PWD"));
    assert_eq!(unchanged.get("OLDPWD"), environment.get("OLDPWD"));

    drop(session);
    drop(_restore);
    let _ = std::fs::remove_dir_all(&root);
}
