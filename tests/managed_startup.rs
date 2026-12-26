use rubash::managed::{self, Kind};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

#[test]
fn managed_startup_authorizes_until_install_and_notifies_first_denial_once() {
    assert!(!managed::active());
    assert!(!managed::callback_installed());
    managed::begin_startup();
    assert!(managed::active());
    assert!(!managed::callback_installed());

    let cwd = std::env::current_dir().unwrap();
    assert!(
        managed::authorize(Kind::Builtin, "pwd", &[], &cwd),
        "trusted startup must pass before the callback installs"
    );

    let callback_calls = Arc::new(AtomicUsize::new(0));
    let callback_counter = Arc::clone(&callback_calls);
    managed::install(move |_, _, _, _| {
        callback_counter.fetch_add(1, Ordering::SeqCst);
        true
    })
    .expect("managed callback installs once");
    assert!(managed::callback_installed());

    let notified = Arc::new(AtomicUsize::new(0));
    let notified_counter = Arc::clone(&notified);
    managed::install_denial_notifier(move || {
        notified_counter.fetch_add(1, Ordering::SeqCst);
    })
    .expect("denial notifier installs once");
    assert_eq!(notified.load(Ordering::SeqCst), 0);

    assert!(managed::authorize(Kind::Builtin, "pwd", &[], &cwd));
    assert_eq!(callback_calls.load(Ordering::SeqCst), 1);

    managed::deny();
    assert!(managed::denied());
    assert_eq!(notified.load(Ordering::SeqCst), 1);

    assert!(!managed::authorize(Kind::Cwd, "cd", &[], &cwd));
    assert_eq!(
        callback_calls.load(Ordering::SeqCst),
        1,
        "sticky denial must not re-consult the callback"
    );
    managed::deny();
    assert_eq!(
        notified.load(Ordering::SeqCst),
        1,
        "the first denial notification is final"
    );
}
