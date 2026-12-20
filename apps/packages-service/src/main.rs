//! denial-packages: pacman's repositories for Denial's Packages app.
//!
//! | Started as | What it is |
//! |---|---|
//! | `denial-packages` | The system service, `org.denialwm.Packages1`, as root; D-Bus starts it and it leaves after ten idle minutes |
//! | `denial-packages --session` | The same service on the session bus, as the user, for developing the app: it searches and plans, never changes anything |
//! | `denial-packages --notifier` | The user's notifier, started with the graphical session |

mod boot;
mod bus;
mod notifier;
mod pacman;

use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use async_io::Timer;
use futures_lite::future;

/// The service leaves after this long without a call.
const IDLE: Duration = Duration::from_secs(10 * 60);

static TERMINATE: AtomicBool = AtomicBool::new(false);

extern "C" fn on_terminate(_: libc::c_int) {
    TERMINATE.store(true, Ordering::SeqCst);
}

fn main() -> ExitCode {
    let mode = std::env::args().nth(1);
    let result = match mode.as_deref() {
        None => {
            pacman::ensure_user_agent();
            future::block_on(serve(false))
        }
        Some("--session") => {
            pacman::ensure_user_agent();
            future::block_on(serve(true))
        }
        Some("--notifier") => {
            denial_look::words::register_chinese(notifier::CHINESE);
            future::block_on(notifier::run()).map_err(|error| error.to_string())
        }
        Some(other) => Err(format!("unknown option {other}; see the README")),
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("denial-packages: {error}");
            ExitCode::FAILURE
        }
    }
}

/// The copy of the databases: systemd's StateDirectory for the service,
/// the user's cache for the session one.
fn copy_dir(session: bool) -> Result<PathBuf, String> {
    if session {
        let cache = std::env::var_os("XDG_CACHE_HOME")
            .map(PathBuf::from)
            .or_else(|| std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".cache")))
            .ok_or("no HOME")?;
        return Ok(cache.join("denial-packages"));
    }
    Ok(std::env::var_os("STATE_DIRECTORY")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("/var/lib/denial-packages")))
}

async fn serve(session: bool) -> Result<(), String> {
    if !session && unsafe { libc::geteuid() } != 0 {
        return Err("the system service runs as root; --session runs as you".into());
    }
    // A stop asked for during a change waits for its end: an interrupted
    // transaction leaves a broken system.
    unsafe {
        libc::signal(libc::SIGTERM, on_terminate as *const () as libc::sighandler_t);
        libc::signal(libc::SIGINT, on_terminate as *const () as libc::sighandler_t);
    }
    let conf = pacman::config()?;
    let busy = Arc::new(AtomicBool::new(false));
    let last_call = Arc::new(Mutex::new(Instant::now()));
    let service = bus::Service::new(
        conf,
        copy_dir(session)?,
        session,
        busy.clone(),
        last_call.clone(),
    )?;
    let builder = if session {
        zbus::connection::Builder::session()
    } else {
        zbus::connection::Builder::system()
    };
    let _connection = builder
        .and_then(|builder| builder.name(bus::NAME))
        .and_then(|builder| builder.serve_at(bus::PATH, service))
        .map_err(|error| error.to_string())?
        .build()
        .await
        .map_err(|error| format!("taking {} on the bus: {error}", bus::NAME))?;
    loop {
        Timer::after(Duration::from_secs(1)).await;
        if busy.load(Ordering::SeqCst) {
            continue;
        }
        let idle = last_call.lock().expect("not poisoned").elapsed() > IDLE;
        if TERMINATE.load(Ordering::SeqCst) || (idle && !session) {
            return Ok(());
        }
    }
}
