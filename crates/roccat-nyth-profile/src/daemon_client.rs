//! Calls from the NewNyth tools to the nythd daemon over the session bus.
//!
//! The GUI, nyth-mini and nythctl each used to carry their own copy of
//! these calls. They live here once, so the bus name, object path and
//! timeout cannot drift apart between the tools.
//!
//! Every call opens a short-lived connection with a 500 ms method timeout
//! (zbus sets timeouts per connection, not per proxy). These calls block
//! for up to that long: the GUI runs them off its UI thread.

use std::time::Duration;

use zbus::blocking::{Connection, Proxy, connection, proxy};

/// The daemon's well-known bus name, object path and interface.
pub const DAEMON_NAME: &str = "org.roccat.Nyth";
const DAEMON_PATH: &str = "/org/roccat/Nyth";

/// How long one call may wait for the daemon.
pub const CALL_TIMEOUT: Duration = Duration::from_millis(500);

fn session() -> zbus::Result<Connection> {
    connection::Builder::session()?
        .method_timeout(CALL_TIMEOUT)
        .build()
}

fn proxy<'a>(
    conn: &Connection,
    name: &'a str,
    path: &'a str,
    interface: &'a str,
) -> zbus::Result<Proxy<'a>> {
    proxy::Builder::new(conn)
        .destination(name)?
        .path(path)?
        .interface(interface)?
        .build()
}

fn daemon(conn: &Connection) -> zbus::Result<Proxy<'static>> {
    proxy(conn, DAEMON_NAME, DAEMON_PATH, DAEMON_NAME)
}

/// Tell the daemon about a profile switch it cannot observe itself
/// (`profile_number` is 1-based).
///
/// Writing the active-profile byte on the mouse produces no hardware
/// event, so without this nudge the daemon's record of the current
/// profile goes stale and its later decisions (auto-switch, application
/// buttons) use the wrong profile. Advisory: failures (no daemon, no
/// session bus) are ignored.
pub fn notify_profile_changed(profile_number: u8) {
    let Ok(conn) = session() else {
        return;
    };
    let Ok(proxy) = daemon(&conn) else {
        return;
    };
    let _: zbus::Result<()> = proxy.call("ProfileChangedOutside", &(profile_number,));
}

/// Ask the daemon to reload its config files now.
///
/// Errors when the session bus or the daemon is unreachable. The daemon
/// also polls its config files' modification times, so a failed nudge
/// only delays pickup by about a second; the change is never lost.
pub fn notify_config_changed() -> Result<(), String> {
    let conn = session().map_err(|e| format!("no session D-Bus: {e}"))?;
    daemon(&conn)
        .and_then(|p| p.call::<_, _, ()>("ConfigurationChangedOutside", &()))
        .map_err(|e| format!("daemon call failed: {e}"))
}

/// Whether the running daemon applies the profile lock.
///
/// `None` when no daemon is on the bus (the lock waits until one
/// starts), `Some(false)` when the daemon is a version from before the
/// lock (it has no `LockedProfile` property and ignores the lock),
/// `Some(true)` otherwise.
pub fn lock_support() -> Option<bool> {
    if !daemon_running() {
        return None;
    }
    let supported = session()
        .and_then(|conn| daemon(&conn).and_then(|p| p.get_property::<u8>("LockedProfile")))
        .is_ok();
    Some(supported)
}

/// The warning to show after setting a lock, or `None` when the running
/// daemon applies it.
pub fn lock_warning() -> Option<&'static str> {
    match lock_support() {
        Some(true) => None,
        Some(false) => Some(
            "The running nythd is too old to apply the lock: install this \
             version and restart it (systemctl --user restart nythd)",
        ),
        None => Some("nythd is not running, so the lock takes effect once it starts"),
    }
}

/// Whether the daemon currently owns its bus name.
pub fn daemon_running() -> bool {
    let Ok(conn) = session() else {
        return false;
    };
    proxy(
        &conn,
        "org.freedesktop.DBus",
        "/org/freedesktop/DBus",
        "org.freedesktop.DBus",
    )
    .and_then(|p| p.call("NameHasOwner", &(DAEMON_NAME,)))
    .unwrap_or(false)
}
