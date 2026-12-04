# NewNyth config backups

A config backup holds your whole NewNyth setup in one readable JSON
file:

- all five **mouse profiles**: CPI levels, sensitivity, polling rate,
  lighting and both button layers;
- each profile's **name**, the **commands** its "Open application"
  buttons run, and its **auto-switch applications**;
- whether **auto-switching** is on, and its default profile;
- whether **desktop notifications** are on.

Not included: the keystrokes of macros (a `macro` button keeps its
action, but the macro itself stays on the mouse), and the tracking and
lift-off distance settings, which suit the surface the mouse is on
rather than your setup.

## Making and restoring a backup

**In the GUI:** open the **Advanced** tab and use the **Config Backup**
card at the bottom.

- **Export config** saves a file named like
  `NewNyth_Config_Backup_2026-12-04_1.1.0-abc1234.json`: the date, then
  the NewNyth version and build that wrote it.
- **Import config** opens a backup and lists every change it would
  make, in plain words, such as
  `Mouse Profile 4: Auto-switch applications: from firefox, test-app to firefox`.
  Nothing is written until you press **Import**. Unsaved changes in the
  window are discarded.

**On the command line:**

```bash
nythctl backup my-setup.json            # the whole setup to a file
nythctl restore my-setup.json --dry-run # list what would change
nythctl restore my-setup.json           # put it back
```

Either way, the whole file is checked before anything is written. If
any value is wrong, every problem is listed with the field it is in,
and nothing changes.

A restore puts the setup back **exactly**: a launch command, profile
name or auto-switch application added after the backup was made is
removed.

## The file

```json
{
  "format": "newnyth-config-backup",
  "version": 1,
  "created_with": "NewNyth 1.1.0 #abc1234",
  "auto_switch": { "enabled": true, "default_profile": 1 },
  "desktop_notifications": true,
  "profiles": [
    {
      "name": "Desktop",
      "settings": { "...": "as in a profile file" },
      "buttons": { "...": "as in a profile file" },
      "auto_switch_apps": ["dolphin"]
    },
    { "...": "mouse profiles 2 to 5" }
  ]
}
```

| Field | Meaning |
|---|---|
| `format` | Always `"newnyth-config-backup"`. |
| `version` | The file version, currently `1`. |
| `created_with` | Optional, for information: the NewNyth version that wrote the file. Restoring ignores it. |
| `auto_switch.enabled` | Whether auto-switching is on. |
| `auto_switch.default_profile` | The mouse profile (1 to 5) to use when no listed application is in front, or `null` to stay on the current one. |
| `desktop_notifications` | Whether the daemon shows desktop notifications. |
| `profiles` | Exactly five, mouse profile 1 first. |
| `profiles[].name` | Optional. Leaving it out clears the profile's name on restore. |
| `profiles[].settings`, `profiles[].buttons` | Exactly as in a profile file: see [PROFILE-FILES.md](PROFILE-FILES.md). |
| `profiles[].auto_switch_apps` | The applications (window classes) that switch to this profile: at most 10, and an application may appear under one profile only. |

To change a backup by hand, export one and edit that.

## Compatibility

Version 1 backups will be read by every later 1.x release. The rules
are the same as for profile files; see
[API-STABILITY.md](API-STABILITY.md).
