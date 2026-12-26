//! Process-wide authorization gate for managed (worker) shells.
//!
//! A host installs one callback once after the trusted startup files have
//! finished. Every shell-visible operation that can have an effect asks
//! [`authorize`] immediately before that effect. Without an installed
//! callback the interpreter keeps its ordinary behavior. A denial is sticky
//! for the lifetime of the process.

use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::OnceLock;

/// The shell-visible operation class being authorized.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    External,
    Builtin,
    Function,
    Source,
    Redirect,
    /// A resolved working-directory commit (`cd`, `pushd`, `popd`); the
    /// target is the invoking builtin and `args` is exactly `[resolved path]`.
    /// Kept distinct from `Builtin` so a host can enforce cwd-boundary rules
    /// without confusing stack-only/option invocations.
    Cwd,
}

type Callback = dyn Fn(Kind, &str, &[String], &Path) -> bool + Send + Sync + 'static;
type DenialNotifier = dyn Fn() + Send + Sync + 'static;
type JobLauncher = dyn Fn() -> std::io::Result<std::io::PipeReader> + Send + Sync + 'static;

static CALLBACK: OnceLock<Box<Callback>> = OnceLock::new();
static DENIAL_NOTIFIER: OnceLock<Box<DenialNotifier>> = OnceLock::new();
static JOB_LAUNCHER: OnceLock<Box<JobLauncher>> = OnceLock::new();
static SCRATCH_DIRECTORY: OnceLock<std::path::PathBuf> = OnceLock::new();
static STARTUP: AtomicBool = AtomicBool::new(false);
static DENIED: AtomicBool = AtomicBool::new(false);
static NOTIFIED: AtomicBool = AtomicBool::new(false);

/// Mark this process as a supervised managed shell from the start of its
/// trusted startup phase, before the authorization callback is installed.
///
/// This changes dispatch supervision (managed shortcuts stay disabled) without
/// changing authorization: before [`install`], [`authorize`] allows the trusted
/// startup work. Standalone shells never call this and keep their ordinary
/// behavior.
pub fn begin_startup() {
    STARTUP.store(true, Ordering::Release);
}

/// Whether managed dispatch supervision is active, either because trusted
/// startup has begun or because an authorization callback is installed.
pub fn active() -> bool {
    STARTUP.load(Ordering::Acquire) || CALLBACK.get().is_some()
}

/// Whether the authorization callback has been installed.
///
/// Unlike [`active`], this stays false during trusted startup before
/// [`install`], so hooks that must wait for policy enforcement can distinguish
/// the two phases.
pub fn callback_installed() -> bool {
    CALLBACK.get().is_some()
}

/// Install the host's authenticated launcher for internal shell jobs.
pub fn install_job_launcher(
    launcher: impl Fn() -> std::io::Result<std::io::PipeReader> + Send + Sync + 'static,
) -> Result<(), String> {
    JOB_LAUNCHER.set(Box::new(launcher))
        .map_err(|_| "managed job launcher is already installed".to_string())
}

/// Prepare an authenticated bootstrap pipe for an internal shell job.
pub fn prepare_job() -> std::io::Result<std::io::PipeReader> {
    let launcher = JOB_LAUNCHER.get().ok_or_else(|| {
        std::io::Error::new(std::io::ErrorKind::PermissionDenied, "managed job launcher is not installed")
    })?;
    launcher()
}

/// Capture the trusted process temporary directory before managed input runs.
pub fn capture_scratch_directory() -> std::io::Result<()> {
    let path = std::env::temp_dir().canonicalize()?;
    if !path.is_dir() {
        return Err(std::io::Error::new(std::io::ErrorKind::NotFound, "managed scratch directory is not a directory"));
    }
    import_scratch_directory(path)
}

/// Export the trusted scratch directory for an authenticated child.
pub fn export_scratch_directory() -> std::io::Result<std::path::PathBuf> {
    SCRATCH_DIRECTORY.get().cloned().ok_or_else(|| {
        std::io::Error::new(std::io::ErrorKind::PermissionDenied, "managed scratch directory is not installed")
    })
}

/// Install the scratch directory supplied by the authenticated parent.
pub fn import_scratch_directory(path: std::path::PathBuf) -> std::io::Result<()> {
    SCRATCH_DIRECTORY.set(path).map_err(|_| {
        std::io::Error::new(std::io::ErrorKind::AlreadyExists, "managed scratch directory is already installed")
    })
}

/// Export the trusted external-launch environment for an authenticated child.
pub fn export_launch_environment() -> Result<Vec<(String, String)>, String> {
    crate::executor::export_managed_launch_environment()
}

/// Restore the trusted external-launch environment in an authenticated child.
pub fn import_launch_environment(entries: Vec<(String, String)>) -> Result<(), String> {
    crate::executor::import_managed_launch_environment(entries)
}

/// Run an authenticated internal job using the ordinary Rubash CLI driver.
pub fn run_job(args: Vec<std::ffi::OsString>) -> i32 {
    if !callback_installed() || JOB_LAUNCHER.get().is_none()
        || export_launch_environment().is_err() || SCRATCH_DIRECTORY.get().is_none()
    {
        return 1;
    }
    let args: Result<Vec<String>, _> = args.into_iter().map(|arg| arg.into_string()).collect();
    match args {
        Ok(args) if !args.is_empty() => crate::cli_driver::run_managed_job(args),
        _ => 1,
    }
}

/// Install the process-wide authorization callback.
///
/// The callback can be installed only once. It receives the operation kind,
/// the actual target, the arguments (excluding the command word; for
/// redirections, the first argument is the operator) and the actual working
/// directory immediately before the operation's effect.
pub fn install(
    callback: impl Fn(Kind, &str, &[String], &Path) -> bool + Send + Sync + 'static,
) -> Result<(), String> {
    CALLBACK
        .set(Box::new(callback))
        .map_err(|_| "managed shell callback is already installed".to_string())
}

/// Install the process-wide hook notified once when the first denial becomes
/// sticky, including out-of-band [`deny`] calls.
///
/// The notifier performs no policy decision and receives no operation data; it
/// exists so a supervisor can terminate the worker without waiting for the
/// interpreter to unwind.
pub fn install_denial_notifier(
    notifier: impl Fn() + Send + Sync + 'static,
) -> Result<(), String> {
    DENIAL_NOTIFIER
        .set(Box::new(notifier))
        .map_err(|_| "managed shell denial notifier is already installed".to_string())?;
    if DENIED.load(Ordering::Acquire) {
        NOTIFIED.store(true, Ordering::Release);
        notify_denial();
    }
    Ok(())
}

/// Record a denial without consulting the policy callback.
///
/// The denial is sticky and notifies the installed denial notifier once.
pub fn deny() {
    DENIED.store(true, Ordering::Release);
    notify_denial_once();
}

/// Authorize an operation before its effect.
///
/// Returns true while trusted startup is in progress before [`install`], and
/// in an ordinary shell with no callback installed. Once any operation has
/// been denied, every later authorization fails without consulting the
/// callback again.
pub fn authorize(kind: Kind, target: &str, args: &[String], cwd: &Path) -> bool {
    if DENIED.load(Ordering::Acquire) {
        return false;
    }
    let Some(callback) = CALLBACK.get() else {
        return true;
    };
    let allowed = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        callback(kind, target, args, cwd)
    }))
    .unwrap_or(false);
    if !allowed {
        DENIED.store(true, Ordering::Release);
        notify_denial_once();
    }
    allowed
}

/// Whether any operation has been denied in this process.
pub fn denied() -> bool {
    DENIED.load(Ordering::Acquire)
}

fn notify_denial_once() {
    if !NOTIFIED.swap(true, Ordering::AcqRel) {
        notify_denial();
    }
}

fn notify_denial() {
    if let Some(notifier) = DENIAL_NOTIFIER.get() {
        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| notifier()));
    }
}

/// Authorize an operation, turning a denial into an unwind that no shell
/// control-flow frame absorbs.
pub(crate) fn require(
    kind: Kind,
    target: &str,
    args: &[String],
    cwd: &Path,
) -> Result<(), crate::executor::ExecuteError> {
    if authorize(kind, target, args, cwd) {
        Ok(())
    } else {
        Err(crate::executor::ExecuteError::HostCancelled)
    }
}
