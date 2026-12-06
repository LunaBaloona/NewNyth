//! # nythd --- Roccat Nyth event daemon ---
//!
//!  Reads hardware events from the Nyth's hidraw interface and:
//!
//! - Emits D-Bus signals when the profile changes (for the GUI)
//! - Sends desktop notifications for profile, CPI, and sensitivity changes
//! - Opens folders when folder-open buttons are pressed
//! - Enables driver-managed mode so special events route through the daemon
//!
//! Designed to be started by a systemd user service triggered by our udev.

mod dbus_service;
mod events;
mod session;
mod window_watcher;

use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use roccat_nyth_profile::NythDevice;

use crate::dbus_service::NythDbusServer;
use crate::events::NythEvent;
use crate::session::{Configs, Session, SystemEffects};

/// How often the main loop polls (device state, config files, window
/// events) in ms. D-Bus dispatch no longer needs pumping: zbus drives
/// its own executor thread.
const DBUS_POLL_INTERVAL: Duration = Duration::from_millis(100);

/// How long to wait between device scan retries.
const DEVICE_RETRY_INTERVAL: Duration = Duration::from_secs(2);

fn main() {
    // Parse simple flags (no clap needed for a daemon).
    let args: Vec<String> = std::env::args().collect();
    let foreground = args.iter().any(|a| a == "--foreground" || a == "-f");
    let verbose = args.iter().any(|a| a == "--verbose" || a == "-v");
    let show_help = args.iter().any(|a| a == "--help" || a == "-h");
    let show_version = args.iter().any(|a| a == "--version" || a == "-V");

    if show_version {
        println!("nythd {}", roccat_nyth_profile::version_with_commit());
        return;
    }

    if show_help {
        println!("nythd - NewNyth event daemon for the Roccat Nyth mouse");
        println!();
        println!("Usage: nythd [OPTIONS]");
        println!();
        println!("Options:");
        println!("  -f, --foreground   Run in foreground (don't detach)");
        println!("  -v, --verbose      Enable verbose logging");
        println!("  -V, --version      Print version information");
        println!("  -h, --help         Show this help");
        println!();
        println!("Normally started by systemd. For testing:");
        println!("  nythd --foreground --verbose");
        return;
    }

    // Edition 2024 made `set_var` unsafe; env_logger applies the RUST_LOG
    // default itself, so no environment mutation is needed at startup.
    let default_filter = if verbose {
        "trace"
    } else if foreground {
        "info"
    } else {
        "warn"
    };
    let mut log_builder =
        env_logger::Builder::from_env(env_logger::Env::default().default_filter_or(default_filter));
    // zbus logs an INFO-level dump of every D-Bus message it dispatches
    // (KWin calls us on each window activation), and its span bridge adds
    // `tracing::span` chatter; at the foreground info default those dumps
    // drown the journal. Cap both libraries at warn, but only when RUST_LOG
    // is unset: env_logger replaces same-target directives set earlier, so
    // an explicit RUST_LOG (e.g. `zbus=trace`) must stay fully in control.
    if std::env::var_os("RUST_LOG").is_none() {
        log_builder.filter_module("zbus", log::LevelFilter::Warn);
        log_builder.filter_module("tracing", log::LevelFilter::Warn);
    }
    log_builder.init();

    log::info!(
        "NewNyth daemon (nythd) {} starting",
        roccat_nyth_profile::version_with_commit()
    );

    // Refuse to start a second instance. Every nythd process opens the
    // mouse's hidraw nodes, and Linux delivers each HID report to *every*
    // open reader — two daemons means every button press fires its action
    // twice (twice for media keys, doubled launches, etc.).
    let _instance_lock = match acquire_instance_lock(
        &roccat_nyth_profile::config::config_dir().join("nythd.lock"),
    ) {
        Ok(lock_file) => lock_file,
        Err(e) => {
            log::error!("{}", e);
            std::process::exit(1);
        }
    };

    // Set up signal handler for graceful shutdown.
    let running = Arc::new(AtomicBool::new(true));
    let r = Arc::clone(&running);
    if let Err(e) = ctrlc_handler(r) {
        log::warn!("Could not set signal handler: {}", e);
    }

    // Main daemon loop — reconnects if the device is unplugged/replugged.
    while running.load(Ordering::Relaxed) {
        match run_device_session(&running) {
            Ok(()) => {
                log::info!("Device session ended cleanly");
            }
            Err(e) => {
                log::warn!("Device session error: {}", e);
            }
        }

        if running.load(Ordering::Relaxed) {
            log::info!(
                "Waiting {}s before scanning for device again...",
                DEVICE_RETRY_INTERVAL.as_secs()
            );
            // Sleep in small increments so we can respond to signals.
            for _ in 0..(DEVICE_RETRY_INTERVAL.as_millis() / 100) {
                if !running.load(Ordering::Relaxed) {
                    break;
                }
                std::thread::sleep(Duration::from_millis(100));
            }
        }
    }

    log::info!("nythd stopped");
}

/// Acquire an exclusive non-blocking flock on the given lock file.
///
/// Returns the open file, which **must be held for the process lifetime** —
/// the lock is released automatically when the file is dropped or the
/// process exits (even on a crash, so no stale locks).
///
/// Fails with a human-readable message if another instance already holds
/// the lock.
fn acquire_instance_lock(lock_path: &Path) -> Result<std::fs::File, String> {
    use std::fs::OpenOptions;
    use std::io::Write;

    if let Some(parent) = lock_path.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|e| format!("Could not create config dir {}: {}", parent.display(), e))?;
    }

    let file = OpenOptions::new()
        .create(true)
        // Do NOT truncate on open — that would clobber the lock file
        // contents while another instance still holds the lock. The PID
        // is written below only after we win the lock.
        .truncate(false)
        .read(true)
        .write(true)
        .open(lock_path)
        .map_err(|e| format!("Could not open lock file {}: {}", lock_path.display(), e))?;

    // Non-blocking exclusive advisory lock (released automatically when the
    // file is closed, so a crashed instance cannot leave a stale lock).
    let rc = unsafe {
        use std::os::unix::io::AsRawFd;
        nix::libc::flock(file.as_raw_fd(), nix::libc::LOCK_EX | nix::libc::LOCK_NB)
    };
    if rc != 0 {
        return Err(format!(
            "Another nythd instance is already running (lock held via {}; \
             running duplicate daemons makes every button press fire twice) - \
             find it with 'pgrep -af nythd', stop it (e.g. 'systemctl --user stop nythd' \
             or 'pkill -x nythd') before starting another",
            lock_path.display()
        ));
    }

    // Record our PID for diagnostics (best-effort).
    if file.set_len(0).is_ok() {
        let _ = (&file).write_all(format!("{}\n", std::process::id()).as_bytes());
    }

    Ok(file)
}

/// Last modification time of a file, or `None` if it does not exist or
/// cannot be stat'ed. Used for the daemon's config-file change watch.
fn file_mtime(path: &Path) -> Option<std::time::SystemTime> {
    std::fs::metadata(path).ok().and_then(|m| m.modified().ok())
}

/// Run a single device session: find device, enable driver mode, read events.
/// Returns when the device disconnects or a shutdown signal is received.
/// All decisions are made by [`Session`]; this function only wires it to
/// the reader threads, the window poller, the D-Bus mirror and the config
/// files.
fn run_device_session(running: &Arc<AtomicBool>) -> Result<(), Box<dyn std::error::Error>> {
    // Find all Nyth hidraw nodes (sorted: interface 0/mouse first).
    let all_devices = roccat_nyth_hid::device::scan_device_paths();
    if all_devices.is_empty() {
        return Err("No Roccat Nyth device found".into());
    }

    // Open the mouse interface (first in sorted list) for ioctls.
    let nyth = NythDevice::open_first()?;
    let info = nyth.info();
    log::info!(
        "Connected to {} at {} (interface {:?})",
        info.name,
        info.hidraw_path.display(),
        info.interface_number
    );

    // Driver mode on, so the device sends special events to us.
    let active_profile = session::prepare_device(&nyth);

    // Start D-Bus server (optional — daemon still works without it).
    let dbus = NythDbusServer::new(active_profile + 1);

    let configs = Configs::load();
    log_configs("Loaded configs", &configs);

    // Start event readers on ALL Nyth hidraw nodes.
    // The device may send special events on either interface, and
    // which node is "correct" varies between kernel versions and
    // USB host controllers. Reading from all of them is safe — we
    // just ignore non-SpecialReport packets.
    let (merged_tx, event_rx) = std::sync::mpsc::channel();
    let mut reader_count = 0;
    // One press must never act twice if both nodes deliver it.
    let filter = std::sync::Arc::new(events::CrossNodeFilter::default());
    for (node, dev_info) in all_devices.iter().enumerate() {
        let path = dev_info.hidraw_path.to_string_lossy().to_string();
        let tx = merged_tx.clone();
        match events::start_event_reader_with_sender(&path, node, filter.clone(), tx) {
            Ok(()) => {
                reader_count += 1;
                log::info!(
                    "Event reader started on {} (interface {:?})",
                    path,
                    dev_info.interface_number
                );
            }
            Err(e) => {
                log::warn!("Could not start event reader on {}: {}", path, e);
            }
        }
    }
    drop(merged_tx); // Drop our copy so channel closes when all readers exit.

    if reader_count == 0 {
        return Err("Could not start any event readers".into());
    }

    let mut session = Session::new(
        nyth,
        SystemEffects { dbus },
        active_profile,
        configs,
        roccat_nyth_profile::config::config_dir(),
    );
    session.announce();
    session.enforce_lock();
    mirror_lock(&session);

    // Watch the config files for changes so edits are picked up even when
    // the D-Bus reload notification never arrives (or the daemon runs
    // without a session bus). Polling mtimes every loop iteration is cheap.
    let openers_path = roccat_nyth_profile::config::openers_path();
    let autoswitch_path = roccat_nyth_profile::config::autoswitch_path();
    let settings_path = roccat_nyth_profile::config::settings_path();
    let lock_path = roccat_nyth_profile::config::profile_lock_path();
    let config_stamp_now = || {
        (
            file_mtime(&openers_path),
            file_mtime(&autoswitch_path),
            file_mtime(&settings_path),
            file_mtime(&lock_path),
        )
    };
    let mut config_stamp = config_stamp_now();

    // Install KWin watcher script (retries in background if KWin isn't ready yet).
    let kwin_installer = window_watcher::start_kwin_installer();

    let window_rx = window_watcher::start_window_poller();

    // Main event loop.
    while running.load(Ordering::Relaxed) {
        // Profile switches and reload requests from other programs.
        let bus_state = session.effects().dbus.as_ref().map(NythDbusServer::state);
        if let Some(state) = bus_state {
            session.on_bus_profile(state.active_profile);
            if state.config_reload_requested {
                session.set_configs(Configs::load());
                mirror_lock(&session);
                log_configs("Reloaded configs", session.configs());
            }
            if let Some(dbus) = &session.effects().dbus {
                dbus.clear_reload_flags();
            }
        }

        // Pace for the loop. D-Bus dispatch happens on zbus's own
        // executor thread now; this loop just polls (was: the blocking
        // dbus.process(DBUS_POLL_INTERVAL) pump).
        std::thread::sleep(DBUS_POLL_INTERVAL);

        // Config file watch (belt and braces alongside the D-Bus nudge):
        // reload whenever a config file was written — by the GUI, a second
        // instance, or a text editor.
        let stamp = config_stamp_now();
        if stamp != config_stamp {
            config_stamp = stamp;
            session.set_configs(Configs::load());
            mirror_lock(&session);
            log_configs("Config files changed - reloaded", session.configs());
        }

        // Window changes from the poller: capture or auto-switch.
        while let Ok(app_class) = window_rx.try_recv() {
            session.on_window(&app_class);
        }

        // Drain all pending events from the reader thread.
        loop {
            match event_rx.try_recv() {
                Ok(event) => {
                    session.handle_event(&event);

                    if matches!(event, NythEvent::Disconnected) {
                        log::info!("Device disconnected");
                        return Ok(());
                    }
                }
                Err(std::sync::mpsc::TryRecvError::Empty) => break,
                Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                    log::info!("Event reader thread exited");
                    return Ok(());
                }
            }
        }
    }

    // Cleanup. Stop the installer first so no late retry can load the
    // script again after the unload.
    drop(kwin_installer);
    window_watcher::unload_kwin_script();

    // Disable driver mode on shutdown if we still have the device.
    session.shutdown();

    Ok(())
}

/// Show the lock the session applies on D-Bus (`LockedProfile`).
fn mirror_lock<T: roccat_nyth_hid::transport::Transport>(session: &Session<T, SystemEffects>) {
    if let Some(dbus) = &session.effects().dbus {
        dbus.set_locked_profile(session.configs().lock.locked_profile);
    }
}

/// Log the parts of the configs that change the daemon's behaviour.
fn log_configs(what: &str, configs: &Configs) {
    let on_off = |b: bool| if b { "on" } else { "off" };
    log::info!(
        "{} (auto-switch: {}, default profile: {:?}, notifications: {}, locked profile: {:?})",
        what,
        on_off(configs.autoswitch.enabled),
        configs.autoswitch.default_profile,
        on_off(configs.settings.notifications),
        configs.lock.locked_profile.map(|p| p + 1)
    );
}

/// Set up SIGINT/SIGTERM handler using a simple pipe-based approach.
fn ctrlc_handler(running: Arc<AtomicBool>) -> Result<(), std::io::Error> {
    // Sound by discipline: handle_signal only stores through an atomic,
    // which is async-signal-safe, so registering it with libc signal()
    // is acceptable despite the unsafe call.
    unsafe {
        nix::libc::signal(nix::libc::SIGTERM, handle_signal as *const () as usize);
        nix::libc::signal(nix::libc::SIGINT, handle_signal as *const () as usize);
    }

    // Store the running flag in a static so the signal handler can reach it.
    // This is safe because we only set it once before signals can arrive.
    RUNNING_FLAG.store(Arc::into_raw(running) as usize, Ordering::SeqCst);

    Ok(())
}

static RUNNING_FLAG: AtomicUsize = AtomicUsize::new(0);
use std::sync::atomic::AtomicUsize;

extern "C" fn handle_signal(_sig: i32) {
    let ptr = RUNNING_FLAG.load(Ordering::SeqCst);
    if ptr != 0 {
        let running = unsafe { &*(ptr as *const AtomicBool) };
        running.store(false, Ordering::SeqCst);
    }
}

#[cfg(test)]
mod tests {
    use super::acquire_instance_lock;

    #[test]
    fn instance_lock_rejects_second_holder() {
        // Unique path per test process so parallel tests don't collide.
        let path = std::env::temp_dir().join(format!(
            "newnyth-instance-lock-test-{}.lock",
            std::process::id()
        ));

        let first = acquire_instance_lock(&path).expect("first lock should succeed");
        assert!(
            acquire_instance_lock(&path).is_err(),
            "second lock must fail while the first is held"
        );

        // Lock must be released when the holder's file is dropped.
        drop(first);
        let again =
            acquire_instance_lock(&path).expect("lock should be reacquirable after holder drop");
        drop(again);

        let _ = std::fs::remove_file(&path);
    }
}
