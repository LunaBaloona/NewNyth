# Changelog

All notable changes to NewNyth are documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

## [1.3.0] - 2026-12-14

### Added

- A signed pacman repository for Arch Linux and Arch-based
  distributions, served next to the apt and dnf repositories at
  https://lunabaloona.github.io/NewNyth/. Once it is set up, NewNyth
  updates arrive with `pacman -Syu`; the README has the setup steps.
  Each release also ships the Arch package
  (`newnyth-X.Y.Z-1-x86_64.pkg.tar.zst`) as a download.

### Changed

- The configuration window and NewNyth Mini now use egui 0.38 (from
  0.37). Text rows draw about a pixel taller; nothing else should look
  different. Building from source still needs Rust 1.95.
- The `.deb`, `.rpm` and pacman packages now look after the nythd user
  service themselves: a first install enables and starts it for every
  user in a desktop session, an upgrade restarts it wherever it is
  running (so the new version takes over at once), and removal stops and
  disables it. Before, each user had to run `systemctl --user` by hand,
  and without that, auto-switching and window capture silently did
  nothing.
- The PKGBUILD no longer produces a separate `newnyth-debug` package,
  and it now finds the binaries when `CARGO_TARGET_DIR` points the
  build somewhere else.
- Dependency update: env_logger 0.11.13.

### Fixed

- Adding or capturing an application on the Auto-switch tab no longer
  waits forever when the nythd service is not running. The capture is
  cancelled and the status bar says how to start the service.

## [1.2.1] - 2026-12-11

### Security

- Updated serde_json to 1.0.157, which fixes three advisories in the
  version 1.2.0 shipped with (RUSTSEC-2026-0649, RUSTSEC-2026-0650 and
  RUSTSEC-2026-0659). The most serious lets deeply nested JSON overflow
  the stack. NewNyth reads JSON from config backups and profile files,
  which may come from other people, so updating is recommended.

### Changed

- Dependency updates: serde 1.0.230 (1.0.229 was withdrawn by its
  author) and jiff 1.1.1.
- The security audit in CI now runs cargo-audit directly instead of a
  GitHub Action that GitHub had deprecated.

## [1.2.0] - 2026-12-06

### Added

- Profile lock: a padlock above each profile button, in the
  configuration window's bottom bar and in NewNyth Mini. Click it to
  switch to that profile and keep it active whatever window is in
  front; click it again to release it. It is a hard lock: the other
  profile buttons are disabled, `nythctl profile set` refuses to
  switch, and the daemon switches back if the mouse's own profile
  button moves away. The lock is kept in `profile_lock.json`
  and lasts until released, even across restarts. Both windows warn
  when the running nythd is too old to apply the lock or is not
  running.
- The daemon's D-Bus interface gains a read-only `LockedProfile`
  property (1-5, or 0 when no profile is locked).

### Changed

- Auto-apply now applies your edits by themselves: tick it in the bar
  at the foot of any tab and changes are written to the mouse (or
  saved) a second after the last one, so there is no need to press
  Apply. Selecting another profile with edits pending writes them
  first instead of asking. The switch sits in line with the Apply (or
  Save) and Revert buttons, centred together on every tab, and is off
  until you turn it on.
- The old profile-bar switch is now called "Auto-apply profile": it
  still makes a profile active on the mouse as soon as you select it.
  Both switches are kept in `settings.json`.
- Section titles (the blue card headings on every tab, the Auto-switch
  profile cards and the profile bar label) are bold and a point larger.
- The bar at the foot of each tab has a single line above it instead
  of two.

### Fixed

- Clicking the NewNyth or NewNyth Mini window no longer switches the
  mouse to the auto-switch default profile: the profile you were using
  stays active.

## [1.1.0] - 2026-12-04

### Added

- A simulated Nyth for hardware-free testing: the device layer now talks
  to the mouse through a transport interface, and a test-only simulated
  mouse lets the full profile API run in CI. New integration tests cover
  the select/read and write/verify sequences, the device lock, the
  rejection of replies meant for another profile, a busy or stuck mouse,
  device error statuses and an unplugged mouse. Test-only: the shipped
  programs are unchanged.
- Tests for the daemon's event handling: its decisions (what each mouse
  button does, auto-switching, window capture for the GUI, following
  profile changes made by other programs, the notification switch) are
  now separate from the notifications, launched programs and D-Bus
  signals they cause, and run in CI against the simulated mouse. The
  daemon behaves as before.
- `nythctl` can now change the mouse, not just read it:
  `settings set` changes CPI levels, sensitivity, polling rate and
  lighting; `buttons set` changes what a button does (shortcuts by
  name, such as `ctrl+c`, and open-application commands). Each change
  is listed field by field, and `--dry-run` shows the list without
  writing.
- Config backups: save the whole setup (all five profiles with their
  names, launch commands and auto-switch applications, plus the
  auto-switch and notification settings) to one readable JSON file and
  restore it, from the new "Config Backup" card on the GUI's Advanced
  tab or with `nythctl backup` and `nythctl restore`. A restore first
  lists every change for confirmation, and changes nothing if a value
  in the file is wrong. See `docs/CONFIG-BACKUP.md`.
- Profile files: copy a single profile (settings, both button layers,
  commands, name and auto-switch applications) to a file and into any
  slot with `nythctl export` and `nythctl import`. See
  `docs/PROFILE-FILES.md`. Both formats are covered by the stability
  promise.
- `--json` output for `nythctl status`, `profile get`, `settings`,
  `buttons`, `firmware` and `detect`, for scripts.

### Changed

- The configuration window no longer freezes while it talks to the mouse.
  Every read and write now runs on a background thread: the window opens
  at once and shows "Reading the mouse" until the first read is back,
  and Apply, profile switching, the lift-off distance and the
  surface-calibration steps show a spinner while the mouse works. Device
  controls wait for the running write to finish, and closing the window
  during a write waits for it too.
- The value boxes next to the DPI and sensitivity sliders now take typed
  values: click a box, type, then press Enter or click elsewhere. The
  value snaps to the slider's step and stays within its range; Esc or
  anything that is not a number keeps the old value.
- The Auto-switch profile cards are easier to tell apart: they sit a
  shade above the page with rounded corners, a thin accent rule along
  the top and wider, even gaps, and all cards in a row share one height.
  The card of the profile active on the mouse is outlined in the accent
  colour and follows the mouse when it switches.
- Saving auto-switch settings, switching desktop notifications on or
  off and starting the surface-calibration wizard no longer pause the
  window while it reaches the daemon over D-Bus: those calls run in the
  background too, and the wizard shows "Checking the nythd service"
  while it waits.
- Buttons and drop-down boxes in the configuration window now use the
  theme's blue-grey instead of egui's neutral grey, at the same
  brightness. The alternating rows on the Buttons and Auto-switch tabs
  are darker (#121416 and #1B1D20, starting with the darker), so the boxes on them stand out and
  the rows stay clearly separated.
- The Arch package no longer depends on `dbus`: nothing links libdbus
  since the move to zbus.

### Fixed

- One press of a special mouse button can no longer act twice if both
  of the mouse's USB interfaces report it.
- Stopping the daemon while it is still waiting for KWin to start can
  no longer leave its window-tracking script loaded in KWin.
- A wrongly sized HID report is now reported as an error instead of
  crashing the program that sent it.

## [1.0.0] - 2026-11-27

First stable release. NewNyth is feature complete for the Roccat Nyth,
and its public surface - the D-Bus interface, the command lines and the
config file formats - is frozen for all of 1.x
([stability promise](docs/API-STABILITY.md)).

### Added

- Signed apt and dnf package repositories served from GitHub Pages
  (`https://lunabaloona.github.io/NewNyth/`): every published release is
  mirrored automatically, so Debian/Ubuntu and Fedora/RHEL/openSUSE
  machines get NewNyth updates through `apt upgrade` / `dnf upgrade`.
  Repository metadata is GPG-signed; the signing key setup and rotation
  procedure live in `docs/RELEASING.md`.
- Every binary reports its build revision (`newnyth --version` prints
  `1.0.0 #<commit>`), rebuilt working trees are marked `-dirty`, so a
  bug report can name the exact code that ran.
- Exclusive device access: a file lock on the hidraw node plus an
  echoed profile-index check mean the GUI, Mini, daemon and `nythctl`
  can no longer write to the mouse on top of each other.
- A keep/discard prompt when unsaved edits would otherwise be lost.
- Versioned config files: every JSON carries a `version` field, and a
  file that fails to parse is copied to `<name>.bak` before NewNyth
  replaces it, so a broken hand edit is never lost without trace.
- AppStream metainfo and reverse-DNS desktop entries
  (`io.github.LunaBaloona.*`) installed by every channel, with
  `StartupWMClass` so Plasma groups the windows correctly.
- A "Desktop notifications" switch on the Auto-Switch tab
  (`settings.json`): the daemon's profile, CPI and sensitivity pop-ups
  can be silenced without a systemd override, and the daemon picks the
  switch up live.
- A headless GUI layout test suite runs in CI: the centring rules of
  `docs/GUI-LAYOUT.md`, the Buttons-tab strip math and the scrollbar
  invariants are asserted on painted shapes at fixed viewports and any
  text scale.
- CONTRIBUTING.md and issue/PR templates for contributors.

### Changed

- The D-Bus transport in the daemon, GUI, and `nythctl` now uses the
  pure-Rust `zbus` crate instead of the C-based `dbus` bindings. Nothing
  links libdbus anymore, the daemon's 100 ms D-Bus pump is gone, and
  external profile changes and config nudges travel over the same
  connection as before.
- `nythd` now caps `zbus`'s and `tracing`'s log output at warn level
  unless `RUST_LOG` is set, so the systemd journal no longer fills with
  one full D-Bus message dump per window activation. Set `RUST_LOG`
  (e.g. `zbus=trace`) to capture library internals while debugging.
- GUI polish: alternating row bands in the Button Assignment grids now
  span the full card width instead of stopping at the row content, the
  Auto-Switch profile cards use the same card-width bands behind their
  application rows, and the Advanced tab arranges its four cards in a
  two-column grid when the window is wide enough (still stacked when
  narrow).
- GUI polish: the Apply/Save and Revert buttons now sit centred in
  their own row inside a pinned bottom strip on every section (the
  Buttons tab already had such a dedicated bottom section; Settings,
  Advanced and Lighting now share one, and the Auto-Switch save bar
  moved there from the top of its tab). Each Auto-Switch Mouse Profile
  card gained a second header: the "+ Add application" button centred
  directly below the profile title, closed off by a card-wide rule, so
  captured slots appear right underneath it. The placeholder note
  below the Button Assignment grids ("Click a button name above to
  configure it.") is gone; the panel stays blank until a button is
  picked.
- GUI polish: the Tracking and Distance Control Unit radio rows centre
  within their cards, and the small grey helper texts on the Advanced
  tab (polling rate, TCU and DCU descriptions plus the mouse-wide
  settings note) use the normal font size while staying grey. The
  centring was then finished properly: the Apply/Save and Revert
  buttons hug the centre line at any font scale, and horizontal rows
  (DPI levels, sensitivity, advanced sensitivity, lighting colours and
  effects, TCU and DCU radios) are measured and parked on the card's
  centre line instead of packing against a fixed-width strip's left
  edge. The "+ Add application" buttons and the Mouse Profile card
  header titles centre on their cards the same way. The Mouse Profile
  headers are now two lines tall: the fixed "Mouse Profile N" caption
  centred above the custom name, spanning the full width between the
  pencil button and the Default checkbox, each line ellipsised only
  if even it cannot fit.
- The udev rule tags the device with systemd's `uaccess` and the group
  is declared via sysusers: a desktop (logind) session gets device
  access with no group setup at all. The `roccat` group remains for
  raw TTY and SSH sessions, and every installer message now says so
  instead of demanding the group.
- Applications launched by mouse buttons run in their own systemd
  scope, so they survive an `nythd` restart.
- Re-running either installer restarts a running daemon so the new
  binary takes over immediately instead of at the next login; for
  `.deb`/`.rpm` upgrades, `systemctl --user restart nythd` does it.
- Launch targets are resolved before `systemd-run` wraps them, so a
  missing or typo'd "Open application" program now produces a journal
  warning and a "Launch failed" pop-up instead of silently doing
  nothing.

### Removed

- The `libdbus-1-dev` build dependency and the `libdbus-1-3` /
  `dbus-libs` runtime package requirements, for .deb and .rpm alike.

### Fixed

- An application can now only be auto-switch-assigned to one mouse
  profile. Capturing a window whose class is already assigned elsewhere
  is refused with a status message naming the owning profile, instead of
  silently creating a duplicate whose winning profile was arbitrary.
  Duplicates left in hand-edited configs now resolve deterministically
  to the lowest-numbered profile that lists the app.
- The daemon keeps in step with profile changes made by the GUI, Mini
  or `nythctl`, and no longer reverts a hardware profile switch it did
  not make itself.
- Long labels containing multi-byte characters no longer crash the GUI
  when truncated.
- Child processes (media keys, launch helpers) are reaped: no more
  zombie entries in `ps`.
- A device stuck answering "busy" can no longer freeze every NewNyth
  tool: the control-register wait gives up after five seconds and the
  failed write is reported.
- Out-of-range profile numbers on D-Bus (outside 1..=5) are ignored
  with a warning instead of corrupting the daemon's view of the active
  profile.
- "Capture window" no longer captures the Mini switcher as if it were
  an ordinary application.
- Atomic config saves write through symlinked files (stow/chezmoi
  dotfile setups) instead of replacing the link with a regular file.

## [0.9.4] - 2026-11-07

### Added

- PC-side profile names: rename profiles inline from the profile card
  header (the device has no name field, names live in the config dir).
- Profile slot buttons and the five Mini window profile buttons now carry
  tooltips showing the profile names.
- Step-by-step wizard for the TCU surface calibration, driving the
  one-shot daemon handshake.
- A keep/discard dialogue after a new DCU lift-off distance is measured.

### Fixed

- Mini window profile tooltips open above their buttons, including the
  buttons at the window edges.
- The rename pencil stays pinned to the left edge of the card header.

## [0.9.3] - 2026-11-07

### Added

- `.deb` and `.rpm` packages built automatically by the release workflow
  and attached to every GitHub Release.
- `install.sh` gained uninstall modes and now finishes by starting the
  user daemon.
- Buttons tab: the action bar stays pinned while scrolling, and the main
  button rows are numbered and left-aligned to match the mouse.

### Changed

- Workspace moved to Rust edition 2024.
- Wording pass over headings, card titles, log strings and documentation.

## [0.9.2] - 2026-11-05

### Added

- Button Assignment tab rebuilt around self-rendered flat-vector
  illustrations of the Nyth (top view plus side keypad), replacing the
  borrowed store photos. Three strips: standard combos, EasyShift combos
  and the numbered mouse art, height-aligned with the cards beside them.

### Changed

- Auto-switch cards are numbered row-major, matching the physical button
  order; compact combo columns separated by accent rules; the top-view
  mouse is pinned larger and scales with the window.

### Fixed

- Buttons tab scrolls exactly like every other tab (worked around the
  egui 0.37 scrollbar squeeze); the keypad art is capped in size and the
  strip is kept inside the viewport.

## [0.9.1] - 2026-11-05

### Added

- Advanced tab with split X/Y sensitivity, polling rate and the TCU/DCU
  controls.
- Lighting tab preview card showing the mouse zones.
- Swarm-style segmented slider; rebuilt DPI and sensitivity cards.

### Changed

- Hardware feedback polish: even segment gaps, calmer scrollbars, bigger
  Colours heading.

## [0.9.0] - 2026-11-04

### Changed

- Swarm-inspired dark theme and window chrome.
- Embedded UI font switched from Play to Ubuntu.
- Section cards, centred button quadrants and a reflowing auto-switch
  grid.

### Fixed

- Settings and Lighting contents really centred; accent on slider hover.

## [0.8.1] - 2026-11-04

### Added

- The GUI now follows the profile selected on the device.

### Fixed

- The auto-switch save bar is reachable again, and the daemon reliably
  picks up config changes.
- The xdotool bootstrap no longer overrides KWin window activations.
- Profile button row centred in the Mini window.

## [0.8.0] - 2026-10-29

### Changed

- GUI migrated from eframe 0.27 to 0.37; monochrome glyph icons keep
  rendering on the new egui.

### Removed

- The temporary RustSec audit ignore (fixed upstream).

## [0.7.2] - 2026-10-29

### Added

- CI: Dependabot config, lockfile-aware caching, `--locked` builds and a
  RustSec audit job.

### Changed

- Dependency versions and workspace build config refreshed.

### Fixed

- The daemon refuses to start when another instance is already running
  (instance lock).
- Install-time papercuts in the packaging scripts.

## [0.7.1] - 2026-04-19

### Added

- First tagged release (on Github): the `nythd` user daemon and the `newnyth` config
  GUI with profile, button, DPI, sensitivity and lighting support, KDE
  Wayland app auto-switch and Arch packaging. Earlier history was not
  tracked in a changelog.

[Unreleased]: https://github.com/LunaBaloona/NewNyth/compare/v1.3.0...HEAD
[1.3.0]: https://github.com/LunaBaloona/NewNyth/compare/v1.2.1...v1.3.0
[1.2.1]: https://github.com/LunaBaloona/NewNyth/compare/v1.2.0...v1.2.1
[1.2.0]: https://github.com/LunaBaloona/NewNyth/compare/v1.1.0...v1.2.0
[1.1.0]: https://github.com/LunaBaloona/NewNyth/compare/v1.0.0...v1.1.0
[1.0.0]: https://github.com/LunaBaloona/NewNyth/compare/v0.9.4...v1.0.0
[0.9.4]: https://github.com/LunaBaloona/NewNyth/compare/v0.9.3...v0.9.4
[0.9.3]: https://github.com/LunaBaloona/NewNyth/compare/v0.9.2...v0.9.3
[0.9.2]: https://github.com/LunaBaloona/NewNyth/compare/v0.9.1...v0.9.2
[0.9.1]: https://github.com/LunaBaloona/NewNyth/compare/v0.9.0...v0.9.1
[0.9.0]: https://github.com/LunaBaloona/NewNyth/compare/v0.8.1...v0.9.0
[0.8.1]: https://github.com/LunaBaloona/NewNyth/compare/v0.8.0...v0.8.1
[0.8.0]: https://github.com/LunaBaloona/NewNyth/compare/v0.7.2...v0.8.0
[0.7.2]: https://github.com/LunaBaloona/NewNyth/compare/v0.7.1...v0.7.2
[0.7.1]: https://github.com/LunaBaloona/NewNyth/tree/v0.7.1
