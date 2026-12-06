//! The daemon's decision layer against a simulated mouse and a recorder in
//! place of notifications, launched programs and D-Bus.

use std::path::{Path, PathBuf};

use roccat_nyth_hid::mock::{Errno, MockNyth};
use roccat_nyth_hid::protocol::DeviceStateReport;
use roccat_nyth_profile::NythDevice;

use super::*;

/// One recorded side effect.
#[derive(Debug, Clone, PartialEq)]
enum Fx {
    Notify(String, String),
    Launch(String, Vec<String>),
    Folder(String),
    Media(u8),
    Publish(u8),
}

fn notify(summary: &str, body: &str) -> Fx {
    Fx::Notify(summary.into(), body.into())
}

fn launch(program: &str, args: &[&str]) -> Fx {
    Fx::Launch(program.into(), args.iter().map(|a| a.to_string()).collect())
}

/// Records every effect. Like the real D-Bus mirror, it remembers the last
/// published profile so tests can feed it back as the bus state.
#[derive(Default)]
struct Recorder {
    fx: Vec<Fx>,
    bus_profile: u8,
    fail_launch: bool,
}

impl Effects for Recorder {
    fn notify(&mut self, summary: &str, body: &str) {
        self.fx.push(notify(summary, body));
    }

    fn launch(&mut self, program: &str, args: &[&str]) -> std::io::Result<()> {
        self.fx.push(launch(program, args));
        if self.fail_launch {
            Err(std::io::Error::new(std::io::ErrorKind::NotFound, "missing"))
        } else {
            Ok(())
        }
    }

    fn open_xdg_folder(&mut self, xdg_name: &str) {
        self.fx.push(Fx::Folder(xdg_name.into()));
    }

    fn media_key(&mut self, action: u8) {
        self.fx.push(Fx::Media(action));
    }

    fn publish_profile(&mut self, number: u8) {
        self.bus_profile = number;
        self.fx.push(Fx::Publish(number));
    }
}

/// A private, empty config dir, removed again when the test ends.
struct TempDir(PathBuf);

impl TempDir {
    fn new(name: &str) -> Self {
        let dir = std::env::temp_dir().join(format!(
            "nythd-session-test-{}-{}",
            std::process::id(),
            name
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

type TestSession = Session<MockNyth, Recorder>;

/// A session on a fresh simulated mouse with profile `active` (0-based)
/// already active, the device log cleared.
fn session_with(dir: &TempDir, active: u8, configs: Configs) -> TestSession {
    let mock = MockNyth::new();
    mock.set_active_profile(active);
    let info = mock.device_info();
    let nyth = NythDevice::with_transport(mock, info);
    let mut session = Session::new(
        nyth,
        Recorder {
            bus_profile: active + 1,
            ..Recorder::default()
        },
        active,
        configs,
        dir.path().to_path_buf(),
    );
    session.mock().take_ops();
    session.effects_mut().fx.clear();
    session
}

fn session(dir: &TempDir) -> TestSession {
    session_with(dir, 0, Configs::default())
}

impl TestSession {
    fn mock(&self) -> &MockNyth {
        self.device().transport()
    }

    fn effects_mut(&mut self) -> &mut Recorder {
        &mut self.effects
    }

    /// Effects recorded since the last call.
    fn take_fx(&mut self) -> Vec<Fx> {
        std::mem::take(&mut self.effects_mut().fx)
    }
}

/// Auto-switch on, `firefox` bound to profile 3 (index 2).
fn autoswitch_configs(default_profile: Option<u8>) -> Configs {
    let mut configs = Configs::default();
    configs.autoswitch.enabled = true;
    configs.autoswitch.default_profile = default_profile;
    configs
        .autoswitch
        .apps_for_profile_mut(2)
        .push("firefox".into());
    configs
}

// ── Connecting ──────────────────────────────────────────────────────

#[test]
fn prepare_device_turns_on_driver_mode_and_reads_profile() {
    let mock = MockNyth::new();
    mock.set_active_profile(3);
    let info = mock.device_info();
    let nyth = NythDevice::with_transport(mock, info);

    assert_eq!(prepare_device(&nyth), 3);
    assert_eq!(nyth.transport().driver_mode(), DeviceStateReport::STATE_ON);
}

#[test]
fn prepare_device_on_dead_mouse_falls_back_to_profile_1() {
    let mock = MockNyth::new();
    mock.set_active_profile(3);
    mock.unplug();
    let info = mock.device_info();
    let nyth = NythDevice::with_transport(mock, info);

    assert_eq!(prepare_device(&nyth), 0);
}

#[test]
fn announce_names_the_active_profile() {
    let dir = TempDir::new("announce");
    let mut s = session_with(&dir, 4, Configs::default());
    s.announce();
    assert_eq!(s.take_fx(), [notify("Roccat Nyth connected", "Profile 5")]);
}

#[test]
fn shutdown_turns_driver_mode_off_and_survives_a_dead_mouse() {
    let dir = TempDir::new("shutdown");
    let s = session(&dir);
    prepare_device(s.device());
    s.shutdown();
    assert_eq!(s.mock().driver_mode(), DeviceStateReport::STATE_OFF);

    s.mock().unplug();
    s.shutdown(); // logged and ignored
}

// ── Profile tracking ────────────────────────────────────────────────

#[test]
fn profile_button_is_adopted_published_and_notified() {
    let dir = TempDir::new("profile-event");
    let mut s = session(&dir);
    s.handle_event(&NythEvent::ProfileChanged { profile_index: 2 });

    assert_eq!(s.current_profile(), 2);
    assert_eq!(
        s.take_fx(),
        [Fx::Publish(3), notify("Profile changed", "Profile 3")]
    );
    assert!(
        s.mock().ops().is_empty(),
        "the mouse already switched itself"
    );
}

#[test]
fn own_profile_change_is_not_mistaken_for_an_external_one() {
    // The main loop feeds the D-Bus mirror back every 100 ms. After a
    // change the daemon made or saw itself, the mirror must agree with
    // it, or the loop would "follow" its own stale value.
    let dir = TempDir::new("no-echo");
    let mut s = session(&dir);
    s.handle_event(&NythEvent::ProfileChanged { profile_index: 1 });
    s.take_fx();

    let bus = s.effects().bus_profile;
    s.on_bus_profile(bus);
    assert_eq!(s.current_profile(), 1);
    assert!(s.take_fx().is_empty());
}

#[test]
fn external_profile_change_is_followed() {
    let dir = TempDir::new("external");
    let mut s = session(&dir);
    s.on_bus_profile(4);

    assert_eq!(s.current_profile(), 3);
    assert_eq!(
        s.take_fx(),
        [Fx::Publish(4), notify("Profile changed", "Profile 4")]
    );
    assert!(
        s.mock().ops().is_empty(),
        "the other program already wrote the mouse"
    );

    // Reporting the same profile again is not news.
    s.on_bus_profile(4);
    assert!(s.take_fx().is_empty());
}

#[test]
fn bus_report_of_zero_is_ignored() {
    let dir = TempDir::new("bus-zero");
    let mut s = session_with(&dir, 2, Configs::default());
    s.on_bus_profile(0);
    assert_eq!(s.current_profile(), 2);
    assert!(s.take_fx().is_empty());
}

// ── Notifications ───────────────────────────────────────────────────

#[test]
fn cpi_notification_reads_the_current_profiles_settings() {
    let dir = TempDir::new("cpi");
    let mut s = session(&dir);
    for (profile, cpi) in [(0, 800), (2, 1600)] {
        let mut settings = s.mock().settings(profile);
        settings.set_cpi_level(1, cpi);
        settings.finalize(profile);
        s.mock().set_settings(profile, settings);
    }

    s.handle_event(&NythEvent::CpiChanged { cpi_index: 1 });
    assert_eq!(s.take_fx(), [notify("CPI changed", "800 DPI (level 2)")]);

    s.handle_event(&NythEvent::ProfileChanged { profile_index: 2 });
    s.take_fx();
    s.handle_event(&NythEvent::CpiChanged { cpi_index: 1 });
    assert_eq!(s.take_fx(), [notify("CPI changed", "1600 DPI (level 2)")]);
}

#[test]
fn cpi_notification_falls_back_to_the_level_when_the_read_fails() {
    let dir = TempDir::new("cpi-fail");
    let mut s = session(&dir);
    s.mock().fail_next_ioctl(Errno::EIO);
    s.handle_event(&NythEvent::CpiChanged { cpi_index: 3 });
    assert_eq!(s.take_fx(), [notify("CPI changed", "Level 4")]);
}

#[test]
fn notification_switch_silences_popups_only() {
    let dir = TempDir::new("quiet");
    let mut configs = Configs::default();
    configs.settings.notifications = false;
    let mut s = session_with(&dir, 0, configs);

    s.announce();
    s.handle_event(&NythEvent::ProfileChanged { profile_index: 1 });
    s.handle_event(&NythEvent::TimerStop);
    s.on_bus_profile(5);
    // Profile tracking and the D-Bus mirror carry on regardless.
    assert_eq!(s.current_profile(), 4);
    assert_eq!(s.take_fx(), [Fx::Publish(2), Fx::Publish(5)]);

    // A config reload switching them back on takes effect at once.
    s.set_configs(Configs::default());
    s.handle_event(&NythEvent::TimerStop);
    assert_eq!(s.take_fx(), [notify("Timer stopped", "")]);
}

#[test]
fn status_events_notify() {
    let dir = TempDir::new("status");
    let mut s = session(&dir);
    s.handle_event(&NythEvent::SensitivityChanged { x: 3, y: 7 });
    s.handle_event(&NythEvent::TimerStart { button_index: 4 });
    s.handle_event(&NythEvent::TimerStop);
    s.handle_event(&NythEvent::Disconnected);
    assert_eq!(
        s.take_fx(),
        [
            notify("Sensitivity changed", "X=3 Y=7"),
            notify("Timer started", ""),
            notify("Timer stopped", ""),
            notify("Roccat Nyth", "Device disconnected"),
        ]
    );
}

#[test]
fn unsupported_events_do_nothing() {
    let dir = TempDir::new("ignored");
    let mut s = session(&dir);
    s.handle_event(&NythEvent::EasyShift {
        button_index: 2,
        action: 0,
    });
    s.handle_event(&NythEvent::OpenAction {
        subtype: 0x01,
        button_index: 5,
    });
    s.handle_event(&NythEvent::WindowsAction { subtype: 0x42 });
    assert!(s.take_fx().is_empty());
    assert!(s.mock().ops().is_empty());
    assert_eq!(s.current_profile(), 0);
}

// ── Buttons that start things ───────────────────────────────────────

#[test]
fn open_application_runs_the_current_profiles_command() {
    let dir = TempDir::new("opener");
    let mut configs = Configs::default();
    configs.openers.set(1, 8, "kate  --new-window  notes.txt");
    let mut s = session_with(&dir, 0, configs);

    // Profile 1 has nothing on button 8.
    s.handle_event(&NythEvent::OpenApplication { button_index: 8 });
    assert!(s.take_fx().is_empty());

    s.handle_event(&NythEvent::ProfileChanged { profile_index: 1 });
    s.take_fx();
    s.handle_event(&NythEvent::OpenApplication { button_index: 8 });
    assert_eq!(
        s.take_fx(),
        [launch("kate", &["--new-window", "notes.txt"])]
    );
}

#[test]
fn open_application_failure_is_reported() {
    let dir = TempDir::new("opener-fail");
    let mut configs = Configs::default();
    configs.openers.set(0, 9, "no-such-program --flag");
    let mut s = session_with(&dir, 0, configs);
    s.effects_mut().fail_launch = true;

    s.handle_event(&NythEvent::OpenApplication { button_index: 9 });
    assert_eq!(
        s.take_fx(),
        [
            launch("no-such-program", &["--flag"]),
            notify("Launch failed", "Could not run: no-such-program --flag"),
        ]
    );
}

#[test]
fn open_driver_starts_the_gui_without_fallback() {
    let dir = TempDir::new("gui");
    let mut s = session(&dir);
    s.effects_mut().fail_launch = true;
    s.handle_event(&NythEvent::OpenDriver);
    // Exactly one attempt, and no popup: the failure is only logged.
    assert_eq!(s.take_fx(), [launch("newnyth", &[])]);
}

#[test]
fn folder_and_media_buttons() {
    let dir = TempDir::new("folder-media");
    let mut s = session(&dir);
    s.handle_event(&NythEvent::WindowsAction { subtype: 0x05 });
    s.handle_event(&NythEvent::Multimedia { action: 0x22 });
    assert_eq!(
        s.take_fx(),
        [Fx::Folder("DOCUMENTS".into()), Fx::Media(0x22)]
    );
}

#[test]
fn tcu_event_is_forwarded_once_per_watch_request() {
    let dir = TempDir::new("tcu");
    let mut s = session(&dir);
    let watch = dir.path().join("tcu_watch.txt");
    let event = dir.path().join("tcu_event.txt");

    // No armed watch: the event is dropped silently.
    s.handle_event(&NythEvent::Tcu);
    assert!(!event.exists());

    // Armed watch: forwards once and consumes the request.
    std::fs::write(&watch, "1").unwrap();
    s.handle_event(&NythEvent::Tcu);
    assert!(!watch.exists(), "watch request must be consumed");
    assert_eq!(std::fs::read_to_string(&event).unwrap(), "1");

    // One-shot: a second event without a new request is dropped.
    std::fs::remove_file(&event).unwrap();
    s.handle_event(&NythEvent::Tcu);
    assert!(!event.exists());
    assert!(s.take_fx().is_empty());
}

// ── Auto-switch ─────────────────────────────────────────────────────

#[test]
fn autoswitch_moves_the_mouse_to_the_bound_profile() {
    let dir = TempDir::new("autoswitch");
    let mut s = session_with(&dir, 0, autoswitch_configs(None));

    s.on_window("Firefox"); // window classes match case-insensitively
    assert_eq!(s.mock().active_profile(), 2);
    assert_eq!(s.current_profile(), 2);
    assert_eq!(s.take_fx(), [Fx::Publish(3)]);

    // Already there: no write at all.
    s.mock().take_ops();
    s.on_window("firefox");
    assert!(s.mock().ops().is_empty());
    assert!(s.take_fx().is_empty());
}

#[test]
fn autoswitch_uses_the_default_profile_for_unbound_apps() {
    let dir = TempDir::new("autoswitch-default");
    let mut s = session_with(&dir, 2, autoswitch_configs(Some(0)));

    s.on_window("kate");
    assert_eq!(s.mock().active_profile(), 0);
    assert_eq!(s.current_profile(), 0);
    assert_eq!(s.take_fx(), [Fx::Publish(1)]);
}

#[test]
fn autoswitch_without_default_stays_put_for_unbound_apps() {
    let dir = TempDir::new("autoswitch-stay");
    let mut s = session_with(&dir, 2, autoswitch_configs(None));
    s.on_window("kate");
    assert_eq!(s.current_profile(), 2);
    assert!(s.mock().ops().is_empty());
    assert!(s.take_fx().is_empty());
}

#[test]
fn autoswitch_off_never_touches_the_mouse() {
    let dir = TempDir::new("autoswitch-off");
    let mut configs = autoswitch_configs(Some(4));
    configs.autoswitch.enabled = false;
    let mut s = session_with(&dir, 0, configs);

    s.on_window("firefox");
    s.on_window("kate");
    assert_eq!(s.current_profile(), 0);
    assert!(s.mock().ops().is_empty());
    assert!(s.take_fx().is_empty());
}

#[test]
fn failed_autoswitch_keeps_the_old_profile() {
    let dir = TempDir::new("autoswitch-fail");
    let mut s = session_with(&dir, 0, autoswitch_configs(None));
    s.mock().unplug();

    s.on_window("firefox");
    assert_eq!(s.current_profile(), 0, "the write never took");
    assert!(s.take_fx().is_empty(), "nothing to publish");
}

#[test]
fn autoswitch_follows_a_profile_button_press() {
    // The user pressed the profile button while firefox has focus: the
    // next focus change back to firefox must switch again, because the
    // daemon knows the mouse is no longer on firefox's profile.
    let dir = TempDir::new("autoswitch-button");
    let mut s = session_with(&dir, 0, autoswitch_configs(None));
    s.on_window("firefox");
    s.mock().set_active_profile(4);
    s.handle_event(&NythEvent::ProfileChanged { profile_index: 4 });
    s.take_fx();

    s.on_window("firefox");
    assert_eq!(s.mock().active_profile(), 2);
    assert_eq!(s.take_fx(), [Fx::Publish(3)]);
}

#[test]
fn focusing_newnyth_keeps_the_current_profile() {
    // In firefox (profile 3), then the user clicks the NewNyth window:
    // the default profile must not take over.
    let dir = TempDir::new("autoswitch-own");
    let mut s = session_with(&dir, 0, autoswitch_configs(Some(0)));
    s.on_window("firefox");
    s.take_fx();
    s.mock().take_ops();

    s.on_window("newnyth");
    s.on_window("NewNyth-Mini");
    assert_eq!(s.current_profile(), 2);
    assert!(s.mock().ops().is_empty());
    assert!(s.take_fx().is_empty());

    // Another unlisted app still uses the default.
    s.on_window("kate");
    assert_eq!(s.current_profile(), 0);
}

// ── Profile lock ────────────────────────────────────────────────────

fn locked(mut configs: Configs, index: u8) -> Configs {
    configs.lock.locked_profile = Some(index);
    configs
}

#[test]
fn setting_a_lock_moves_the_mouse_and_holds_it_against_windows() {
    let dir = TempDir::new("lock");
    let mut s = session_with(&dir, 0, autoswitch_configs(Some(0)));

    s.set_configs(locked(autoswitch_configs(Some(0)), 3));
    assert_eq!(s.mock().active_profile(), 3);
    assert_eq!(s.take_fx(), [Fx::Publish(4)]);

    s.mock().take_ops();
    s.on_window("firefox");
    s.on_window("kate");
    assert_eq!(s.current_profile(), 3);
    assert!(s.mock().ops().is_empty());
    assert!(s.take_fx().is_empty());

    // A hard lock: the mouse's own profile button is undone at once.
    s.mock().set_active_profile(1);
    s.handle_event(&NythEvent::ProfileChanged { profile_index: 1 });
    assert_eq!(s.mock().active_profile(), 3);
    assert_eq!(s.current_profile(), 3);
    assert_eq!(
        s.take_fx(),
        [
            Fx::Publish(4),
            notify(
                "Profile locked",
                "Profile 4 stays active until you unlock it"
            )
        ]
    );

    // So is a switch from a program that does not know about the lock.
    s.mock().set_active_profile(0);
    s.on_bus_profile(1);
    assert_eq!(s.mock().active_profile(), 3);
    assert_eq!(s.current_profile(), 3);
    s.take_fx();

    // Released: auto-switching is back.
    s.set_configs(autoswitch_configs(Some(0)));
    s.on_window("firefox");
    assert_eq!(s.current_profile(), 2);
}

#[test]
fn a_lock_found_on_connect_is_applied() {
    let dir = TempDir::new("lock-connect");
    let mut s = session_with(&dir, 0, locked(Configs::default(), 4));
    s.enforce_lock();
    assert_eq!(s.mock().active_profile(), 4);
    assert_eq!(s.take_fx(), [Fx::Publish(5)]);
    s.enforce_lock();
    assert!(s.take_fx().is_empty(), "already there");
}

// ── Window capture for the GUI ──────────────────────────────────────

#[test]
fn capture_records_the_window_instead_of_switching() {
    let dir = TempDir::new("capture");
    let mut s = session_with(&dir, 0, autoswitch_configs(None));
    let request = dir.path().join("capture_request.txt");
    std::fs::write(&request, "").unwrap();

    s.on_window("firefox");
    assert_eq!(
        std::fs::read_to_string(dir.path().join("captured_app.txt")).unwrap(),
        "firefox"
    );
    assert!(!request.exists(), "capture request must be consumed");
    assert_eq!(s.current_profile(), 0, "capture must not auto-switch");
    assert!(s.mock().ops().is_empty());

    // With the request consumed, the next focus change switches again.
    s.on_window("firefox");
    assert_eq!(s.current_profile(), 2);
}

#[test]
fn capture_skips_our_own_windows() {
    let dir = TempDir::new("capture-own");
    let mut s = session_with(&dir, 0, autoswitch_configs(Some(4)));
    let request = dir.path().join("capture_request.txt");
    std::fs::write(&request, "").unwrap();

    s.on_window("newnyth");
    s.on_window("newnyth-mini");
    assert!(request.exists(), "still waiting for a real app");
    assert!(!dir.path().join("captured_app.txt").exists());
    // The pending capture also holds auto-switch off.
    assert_eq!(s.current_profile(), 0);
    assert!(s.mock().ops().is_empty());

    s.on_window("kate");
    assert_eq!(
        std::fs::read_to_string(dir.path().join("captured_app.txt")).unwrap(),
        "kate"
    );
}
