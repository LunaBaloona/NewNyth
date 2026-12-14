# NewNyth — RPM spec for prebuilt binaries
# Used by packaging/make-packages.sh (and the release workflow) via rpmbuild
# with -E 'newnyth_bindir <dir of release binaries>'. The binaries are built
# by the caller; this spec only lays them out, so it works on any RPM host.
#
# The upstream PKGBUILD is the reference for file layout.

%global pkgname newnyth
%global debug_package %{nil}
%global _binaries_in_noarch_packages_terminate_build 0

Name:           %{pkgname}
Version:        %{?newnyth_version}%{!?newnyth_version:0.0.0}
Release:        1%{?dist}
Summary:        Linux driver, daemon, CLI and GUI for the Roccat Nyth mouse
License:        GPL-2.0-or-later
URL:            https://github.com/LunaBaloona/NewNyth
Source:         dummy
BuildArch:      x86_64

# dlopen()'ed at runtime (the binaries carry no NEEDED entries for them),
# so they must be declared explicitly:
Requires:       glibc >= 2.39, fontconfig, libX11, libXi, libXcursor
Requires:       libxkbcommon >= 1.6.0, libxkbcommon-x11
Requires:       libwayland-client, libwayland-egl, libEGL.so.1()(64bit), libglvnd-glx
# Runtime helpers invoked by the daemon (kept in sync with the PKGBUILD
# and packaging/debian/control):
Requires:       libnotify, xdg-user-dirs, xdg-utils
Recommends:     playerctl, pulseaudio-utils, xdotool, libdrm, mesa-filesystem

%description
Modern Linux driver and configuration tools for the Roccat Nyth gaming
mouse, rewritten in Rust from the original roccat-tools C codebase.
Ships the full configuration GUI (newnyth), a floating profile switcher
(newnyth-mini), a background daemon with D-Bus interface and profile
auto-switch support (nythd), and a CLI for scripts and automation
(nythctl). Includes the udev rule for device access and a systemd user
service for the daemon.

%pre
# Create the device-access group before the udev rule lands (mirrors the
# PKGBUILD post_install; 'roccat' group is intentionally kept on removal).
if [ $1 -eq 1 ] && ! getent group roccat >/dev/null 2>&1; then
    groupadd -f roccat
fi

%install
# _pkgroot = repo root; absolute fallbacks because rpmbuild changes CWD.
%global _pkgroot %{expand:%(echo %{_topdir}/../..)}
BINDIR="%{?newnyth_bindir}%{!?newnyth_bindir:%{_pkgroot}/target/release}"
SRCDIR="%{?newnyth_srcdir}%{!?newnyth_srcdir:%{_pkgroot}}"

install -Dm755 "$BINDIR/newnyth"       "%{buildroot}/usr/bin/newnyth"
install -Dm755 "$BINDIR/newnyth-mini"  "%{buildroot}/usr/bin/newnyth-mini"
install -Dm755 "$BINDIR/nythd"         "%{buildroot}/usr/bin/nythd"
install -Dm755 "$BINDIR/nythctl"       "%{buildroot}/usr/bin/nythctl"

install -Dm644 "$SRCDIR/udev/70-roccat-nyth.rules" \
    "%{buildroot}/usr/lib/udev/rules.d/70-roccat-nyth.rules"
install -Dm644 "$SRCDIR/systemd/roccat.sysusers" \
    "%{buildroot}/usr/lib/sysusers.d/roccat.conf"
install -Dm644 "$SRCDIR/systemd/nythd.service" \
    "%{buildroot}/usr/lib/systemd/user/nythd.service"
install -Dm755 "$SRCDIR/packaging/nythd-user-service" \
    "%{buildroot}/usr/lib/newnyth/nythd-user-service"
install -Dm644 "$SRCDIR/assets/newnyth.png" \
    "%{buildroot}/usr/share/icons/hicolor/128x128/apps/newnyth.png"
install -Dm644 "$SRCDIR/LICENSE" \
    "%{buildroot}/usr/share/licenses/%{pkgname}/LICENSE"

# Desktop entries and AppStream metadata: packaging/ holds the one
# canonical copy every packaging path installs from.
install -Dm644 "$SRCDIR/packaging/io.github.LunaBaloona.NewNyth.desktop" \
    "%{buildroot}/usr/share/applications/io.github.LunaBaloona.NewNyth.desktop"
install -Dm644 "$SRCDIR/packaging/io.github.LunaBaloona.NewNythMini.desktop" \
    "%{buildroot}/usr/share/applications/io.github.LunaBaloona.NewNythMini.desktop"
install -Dm644 "$SRCDIR/packaging/io.github.LunaBaloona.NewNyth.appdata.xml" \
    "%{buildroot}/usr/share/metainfo/io.github.LunaBaloona.NewNyth.appdata.xml"
install -Dm644 "$SRCDIR/packaging/io.github.LunaBaloona.NewNythMini.appdata.xml" \
    "%{buildroot}/usr/share/metainfo/io.github.LunaBaloona.NewNythMini.appdata.xml"

%post
/usr/bin/udevadm control --reload-rules 2>/dev/null || :
/usr/bin/udevadm trigger 2>/dev/null || :
touch --no-create /usr/share/icons/hicolor 2>/dev/null || :
gtk-update-icon-cache -q -t -f /usr/share/icons/hicolor 2>/dev/null || :
# $1 is 1 on a first install, 2 or more on an upgrade.
if [ $1 -eq 1 ]; then
    /usr/lib/newnyth/nythd-user-service install || :
else
    /usr/lib/newnyth/nythd-user-service upgrade || :
fi
if [ $1 -eq 1 ]; then
    echo ""
    echo ">>> Desktop (logind) sessions get device access through the"
    echo ">>> udev rule's uaccess tag. From a TTY or over SSH, grant"
    echo ">>> yourself the group instead:"
    echo ">>>   sudo usermod -aG roccat \$USER"
    echo ">>> (then log out and back in)."
    echo ""
    echo ">>> If nythd was not started above, start the event daemon with:"
    echo ">>>   systemctl --user enable --now nythd"
fi

%preun
# $1 is 0 on removal (not upgrade): stop nythd and drop its enable link
# while the unit still exists.
if [ $1 -eq 0 ]; then
    /usr/lib/newnyth/nythd-user-service remove || :
fi

%postun
/usr/bin/udevadm control --reload-rules 2>/dev/null || :
/usr/bin/udevadm trigger 2>/dev/null || :
gtk-update-icon-cache -q -t -f /usr/share/icons/hicolor 2>/dev/null || :

%files
# NB: plain path, not %license — Ubuntu's rpmbuild relocates %license files
# under <name>-<version>/ and then rejects the spec's literal path.
/usr/share/licenses/newnyth/LICENSE
/usr/bin/newnyth
/usr/bin/newnyth-mini
/usr/bin/nythd
/usr/bin/nythctl
/usr/lib/udev/rules.d/70-roccat-nyth.rules
/usr/lib/sysusers.d/roccat.conf
/usr/lib/systemd/user/nythd.service
/usr/lib/newnyth/nythd-user-service
/usr/share/applications/io.github.LunaBaloona.NewNyth.desktop
/usr/share/applications/io.github.LunaBaloona.NewNythMini.desktop
/usr/share/metainfo/io.github.LunaBaloona.NewNyth.appdata.xml
/usr/share/metainfo/io.github.LunaBaloona.NewNythMini.appdata.xml
/usr/share/icons/hicolor/128x128/apps/newnyth.png

%changelog
* Fri Nov 27 2026 NewNyth Contributors - 1.0.0-1
- First stable release: D-Bus interface, command lines and config file
  formats frozen (see docs/API-STABILITY.md). Documented API freeze,
  versioned JSON configs with atomic saves and .bak recovery,
  exclusive device locking with an echoed-index check, signed apt/dnf
  repositories, review-round runtime hardening, desktop notifications
  switch, packaging/desktop-entry polish.

* Sat Nov 07 2026 NewNyth Contributors - 0.9.4-1
- PC-side profile names with inline rename and tooltips.
- TCU surface-calibration wizard and DCU lift-off keep/discard dialogue.

* Sat Nov 07 2026 NewNyth Contributors - 0.9.3-1
- .deb and .rpm built automatically by the release workflow.
- install.sh uninstall modes; Rust edition 2024; wording pass.

* Thu Nov 05 2026 NewNyth Contributors - 0.9.2-1
- Prebuilt-binary packaging: .deb + .rpm alongside the release tarball
- udev rule, roccat group creation, systemd user service, desktop entries
  (file layout matches the Arch PKGBUILD)
