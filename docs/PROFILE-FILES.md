# NewNyth profile files

A profile file holds one mouse profile as readable JSON. Use them to
back up profiles, move a profile to another slot, share a setup, or keep
profiles under version control.

**In the GUI:** open the **Advanced** tab for the profile you want and
use the **Profile file** card at the bottom. **Export profile N…** saves
it; **Import into profile N…** opens a file, lists every change it
would make, and writes only when you press **Import**.

**On the command line:**

```bash
nythctl export -p 2 gaming.json          # slot 2 to a file
nythctl import -p 4 gaming.json --dry-run  # list what would change
nythctl import -p 4 gaming.json          # write it to slot 4
```

Either way, an import checks the whole file before anything is
written. If any value is wrong, every problem is listed with the field
it is in, and nothing changes on the mouse.

## What is in a file

- The profile's **settings**: CPI levels, sensitivity, polling rate and
  lighting.
- Both **button layers**: the standard buttons and the EasyShift layer.
- For buttons that open an application, the **command** the daemon runs.
- The profile's **name**, when one is set.
- The **auto-switch applications**: the windows that make NewNyth
  switch to this profile.

Not included: the keystrokes of macros (a `macro` button keeps its
action, but the macro itself stays on the mouse), and settings shared
by all profiles, such as the lift-off distance and whether
auto-switching is turned on.

Importing a file sets the profile's auto-switch applications to the
file's list. An application can switch to one profile only, so if
another profile lists one of them, it moves to this profile; the
confirmation names each one that moves.

## Example

```json
{
  "format": "newnyth-profile",
  "version": 1,
  "name": "Gaming",
  "settings": {
    "cpi": {
      "levels": [
        { "value": 800, "enabled": true },
        { "value": 1600, "enabled": true },
        { "value": 3200, "enabled": true },
        { "value": 6400, "enabled": true },
        { "value": 12000, "enabled": true }
      ],
      "active_level": 1
    },
    "sensitivity": { "x": 0, "y": 0, "separate_axes": false },
    "polling_rate": "500hz",
    "lighting": {
      "effect": "breathing",
      "effect_speed": 2,
      "colour_effect": "simultaneously",
      "logo": { "on": true, "custom_colour": false, "colour": "#0064fa", "palette_index": 1 },
      "bottom": { "on": true, "custom_colour": false, "colour": "#0064fa", "palette_index": 1 }
    }
  },
  "buttons": {
    "standard": {
      "left": { "action": "left_click" },
      "right": { "action": "right_click" },
      "side_1": { "action": "shortcut", "shortcut": "ctrl+c" },
      "side_2": { "action": "open_application", "command": "steam" },
      "...": "every button is listed; see below"
    },
    "easyshift": { "...": "the same 20 buttons" }
  },
  "auto_switch_apps": ["steam", "org.kde.krita"]
}
```

This example is shortened to fit: a real file lists all 20 buttons in
both layers, with each object over several lines, and has no `"..."`
entries. To make a file by hand, export a profile and edit that.

## Fields

### Top level

| Field | Meaning |
|---|---|
| `format` | Always `"newnyth-profile"`. |
| `version` | The file version, currently `1`. |
| `name` | Optional. The profile's display name. Importing a file without a name keeps the slot's current name. |
| `settings` | See below. |
| `buttons` | See below. |
| `auto_switch_apps` | Optional. The application names (window classes) that switch to this profile, at most 10, each once. `[]` clears the list; a file without the field keeps the profile's current list. |

### `settings`

| Field | Values |
|---|---|
| `cpi.levels` | Exactly five levels in order. `value` is the DPI, 200 to 12000 in steps of 10; `enabled` says whether the CPI button cycles through it. |
| `cpi.active_level` | The level in use, 1 to 5. |
| `sensitivity.x`, `sensitivity.y` | -5 to 5, where 0 is neutral (as in the GUI). |
| `sensitivity.separate_axes` | `true` to use different X and Y values. |
| `polling_rate` | `"125hz"`, `"250hz"`, `"500hz"` or `"1000hz"`. |
| `lighting.effect` | `off`, `fully_lit`, `blinking`, `breathing` or `heartbeat`. |
| `lighting.effect_speed` | 1 to 3, for `blinking`, `breathing` and `heartbeat`. |
| `lighting.colour_effect` | `off`, `simultaneously`, `up` or `down`. |
| `lighting.logo`, `lighting.bottom` | `on`; `custom_colour` (use `colour` instead of the palette colour); `colour` as `#rrggbb`; `palette_index`, the entry of the mouse's built-in palette. |

### `buttons`

`standard` and `easyshift` each list all 20 buttons by name: `left`,
`right`, `middle`, `wheel_up`, `wheel_down`, `top`, `fin_left`,
`fin_right` and `side_1` to `side_12`.

Each button has an `action`, plus:

- `shortcut` for the `shortcut` action: modifiers and one key joined by
  `+`, such as `ctrl+shift+a` or `super+f5`. Modifiers are `ctrl`,
  `shift`, `alt` and `super`.
- `command` for the `open_application` action: the command the daemon
  runs.
- `data`, two numbers, only present when the mouse stores extra bytes
  for an action. Leave it as exported.

`nythctl buttons set --help` lists every action and key name.

### Values without a name

A value this version of NewNyth has no name for is written as `raw:N`,
the stored byte in decimal (for example `"action": "raw:224"`).
Importing the file puts the same byte back, so nothing is lost.

## Compatibility

Version 1 files will be read by every later 1.x release. A future
release that adds fields will write a higher version number; an older
NewNyth refuses such a file with a message saying so, rather than
silently leaving settings out. See
[API-STABILITY.md](API-STABILITY.md).
