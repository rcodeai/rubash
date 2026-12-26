//! Rubash standalone entry point.

#[cfg(feature = "alloc-counter")]
use std::io::Write;

#[cfg(unix)]
fn mask_parked_initial_thread_signals() -> Option<libc::sigset_t> {
    unsafe {
        let mut block: libc::sigset_t = std::mem::zeroed();
        let mut old: libc::sigset_t = std::mem::zeroed();
        if libc::sigfillset(&mut block) != 0 {
            return None;
        }
        for sig in [
            libc::SIGSEGV, libc::SIGBUS, libc::SIGFPE, libc::SIGILL,
            libc::SIGABRT, libc::SIGTRAP, libc::SIGSYS,
        ] {
            libc::sigdelset(&mut block, sig);
        }
        if libc::pthread_sigmask(libc::SIG_SETMASK, &block, &mut old) != 0 {
            return None;
        }
        Some(old)
    }
}

#[cfg(unix)]
fn presize_descriptor_table() {
    for fd in 0..3 {
        let high = unsafe { libc::fcntl(fd, libc::F_DUPFD_CLOEXEC, 255) };
        if high >= 0 {
            unsafe { libc::close(high) };
            break;
        }
    }
}

#[cfg(feature = "alloc-counter")]
fn emit_alloc_stats_if_configured() {
    let stats = rubash::alloc_stats();
    let Some(target) = std::env::var_os("RUBASH_ALLOC_STATS") else {
        return;
    };
    if target.is_empty() || target == "0" {
        return;
    }
    let line = format!(
        "alloc_count={} dealloc_count={} realloc_count={} alloc_bytes={} live_bytes={} peak_bytes={}\n",
        stats.alloc_count, stats.dealloc_count, stats.realloc_count,
        stats.alloc_bytes, stats.live_bytes, stats.peak_bytes,
    );
    if target == "1" || target == "stderr" || target == "-" {
        let _ = std::io::stderr().write_all(line.as_bytes());
    } else if let Ok(mut file) = std::fs::File::create(&target) {
        let _ = file.write_all(line.as_bytes());
    } else {
        let _ = std::io::stderr().write_all(line.as_bytes());
    }
}

fn main() {
    rubash::cli_driver::prepare_cli_environment();
    #[cfg(unix)]
    let saved_sigmask = mask_parked_initial_thread_signals();
    #[cfg(unix)]
    presize_descriptor_table();

    let code = match std::thread::Builder::new()
        .name("rubash-main".to_string())
        .stack_size(512 * 1024 * 1024)
        .spawn(move || {
            #[cfg(unix)]
            if let Some(old) = saved_sigmask {
                unsafe {
                    libc::pthread_sigmask(libc::SIG_SETMASK, &old, std::ptr::null_mut());
                }
            }
            rubash::cli_driver::run_cli()
        }) {
        Ok(handle) => handle.join().unwrap_or(1),
        Err(err) => {
            eprintln!("rubash: failed to spawn main thread: {err}");
            1
        }
    };
    #[cfg(feature = "alloc-counter")]
    emit_alloc_stats_if_configured();
    std::process::exit(code);
}
