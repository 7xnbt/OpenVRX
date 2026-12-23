<div align="center">

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="assets/brand/openvrx-logo-on-dark.svg">
  <img src="assets/brand/openvrx-logo-on-light.svg" width="150" alt="The OpenVRX logo: VR goggles with a gear">
</picture>

# OpenVRX

**An open-source alternative to SteamVR, written in Rust.**

One program that runs your headset's SteamVR driver, draws the picture,<br>
and lets OpenVR and OpenXR games play on it.

[![Windows 10 and 11](https://img.shields.io/badge/Windows-10%20%7C%2011-6D929B)](#download)
[![Rust 1.88 or newer](https://img.shields.io/badge/Rust-1.88%2B-B7AFA3)](#build-it-yourself)
[![License: MIT or Apache-2.0](https://img.shields.io/badge/license-MIT%20or%20Apache--2.0-C1DAD6)](#license)
[![Status: early](https://img.shields.io/badge/status-early-E8D0A9)](#what-works-today)

[Download](https://github.com/7xnbt/OpenVRX/releases/latest) ·
[What works today](#what-works-today) ·
[Build it](#build-it-yourself) ·
[How it works](docs/architecture.md)

<img src="docs/images/dashboard.png" width="900" alt="The OpenVRX dashboard in the headset: a curved panel with the game library, a column of buttons on its left and a bar below it">

</div>

> [!NOTE]
> OpenVRX is young. It has been tried on **one PC with three headsets**, and
> [the list of what is missing](#not-there-yet) is honest. If it doesn't work
> with your headset, a report helps more than anything else.

## Why

SteamVR is good, and it is closed. When tracking feels late, a headset stays
black or a setting is missing, all you can do is wait. OpenVRX does the same
job in the open: every step from the driver's first pose to the last pixel on
the panel is here to be read, measured and changed.

## What it does

**Runs the drivers you have.** SteamVR's drivers load unmodified into
OpenVRX: Lighthouse, Oasis for Windows Mixed Reality, PlayStation VR2 and
others. A driver that crashes is noted and left out the next time.

**Plays OpenVR and OpenXR programs.** Its own libraries answer both. OpenXR
1.1 comes with Direct3D 11 and 12, Vulkan and OpenGL. *Act as SteamVR* is off
until you turn it on, and what was there before is put back when you quit.

**Has a dashboard of its own.** Your library with covers, your desktop,
quick settings, a keyboard, and every setting that matters without taking the
headset off.

**One game at a time.** Start another game and the one that runs is closed
first: asked, then its window, then by force. You can switch that off.

**Sets up your room step by step.** Pick room scale or stationary, lay a
controller on the floor, and draw the edge, mark its corners or pick a size.
The line appears on the floor as you go. Nothing changes until you save it.

**Tunes tracking and picture.** Prediction, smoothing, render scale and frame
limits, for everything or for a single game, with graphs that show what a
change did. The refresh rate is picked from those your headset really has.

**Shows the headset's camera.** In VR with a double click of the system button,
or in a window on the desktop.

**Handles the hardware.** Turns controllers and trackers off, switches base
stations on and off with VR, shows your IPD while you move the slider, and
says in plain words what a plugged-in headset is still missing.

<div align="center">
<img src="docs/images/themes.webp" width="820" alt="The dashboard in four looks, one after the other">
</div>

### Make it yours

A theme changes the app, the status window **and** the dashboard in the
headset. Eight come with it; colors, corners, fonts, backgrounds, the logo and
single elements can be changed, and a theme is a small text file to share.

The dashboard's buttons can be hidden, sorted and moved to the other side. You
choose what the bar shows, how large the tiles are, and what opens first.

<table>
<tr>
<td width="50%"><img src="docs/images/room.png" alt="The room page while a boundary is being drawn"></td>
<td width="50%"><img src="docs/images/customize.png" alt="The Customize page in the headset, with switches and arrows for each button"></td>
</tr>
<tr>
<td align="center"><sub>Drawing the boundary, seen from above</sub></td>
<td align="center"><sub>Changing the dashboard from inside VR</sub></td>
</tr>
<tr>
<td><img src="docs/images/app-dashboard.png" alt="The dashboard's settings in the desktop app, with a preview of the layout"></td>
<td><img src="docs/images/app-themes.png" alt="The Personalize page in the desktop app"></td>
</tr>
<tr>
<td align="center"><sub>The same settings on the PC, with a live preview</sub></td>
<td align="center"><sub>Themes in the desktop app</sub></td>
</tr>
</table>

<sub>All pictures are drawn by OpenVRX itself. The games in them are made up.</sub>

## Download

1. Get `openvrx.exe` from the
   [latest release](https://github.com/7xnbt/OpenVRX/releases/latest). It is
   one file, with everything in it.
2. Have **Steam and SteamVR installed**. OpenVRX takes the headset drivers,
   device icons and backgrounds from there; it contains none of them.
3. Close SteamVR, plug in the headset and start `openvrx.exe`. Headsets
   with base stations are asked for a play area at the first start. All others
   bring their own, and can set one up if they want to.
4. For SteamVR games, turn on **Act as SteamVR** in the settings and start the
   game from Steam or from OpenVRX's library.

It runs from any folder. `openvrx.exe setup` installs it for your account,
without administrator rights, and `openvrx.exe /uninstall` removes it again.

The file isn't signed by a known publisher, so Windows may warn. You can check
it against `SHA256SUMS.txt` in the release, or
[build it yourself](#build-it-yourself).

Settings and logs are in `%LOCALAPPDATA%\OpenVRX`. Nothing is sent anywhere.

## What works today

Checked on one Windows 11 PC with an NVIDIA RTX 4060.

| | |
|---|---|
| **HTC Vive** with wands | picture, tracking, controllers and the camera |
| **Dell Visor** through the Oasis driver | picture and tracking |
| **PICO 4** through ALVR | a game was played on it |
| **SteamVR games** | tested with games from Steam, and it works in them |
| **OpenXR** | Blender's VR view on a simulated headset: 80 frames per second, none missed |
| **Dashboard and desktop app** | used on that PC with real headsets; the newest parts, drawing the boundary and themes in the headset, are tested with simulated devices |

### Not there yet

- **Valve Index.** A tester ran 0.1.0 on one and saw the same picture with both
  eyes and a stretched camera. Both are repaired in 0.1.1, but not yet confirmed
  on an Index.
- **Other headsets.** Any that Windows shows as a monitor, or that Windows or
  NVIDIA's driver keeps for VR, should work, and none has been tried. For
  PlayStation VR2 the picture path is written and waits for a test.
- **AMD and Intel graphics cards.** They are supported in code and untested:
  see [below](#graphics-cards-and-headsets).
- **Quest over Steam Link**, the cameras of headsets other than the Vive and
  the Index, pairing, firmware updates and base stations 2.0 are written and
  haven't met real devices.
- **Fixed foveated rendering** needs Direct3D 11 and an NVIDIA GTX 16 or RTX
  card, and has been measured with test programs, not games.
- **Light games** repeated a picture about once a second on the Vive. The repair
  in 0.1.1 has been tested with a simulated headset, not yet in a game.
- **Motion smoothing** doesn't exist. A game that is too slow is reprojected.
- **Anti-cheat.** Online games may refuse any runtime they don't know. OpenVRX
  points out games that ship an anti-cheat and never tries to get around one.
- **Linux.** The runtime is for Windows only.

> [!WARNING]
> On NVIDIA cards the picture goes through a "direct mode" that NVIDIA doesn't
> document. A new driver may break it. `OPENVRX_NVIDIA_DIRECT=0` turns it off.

## Graphics cards and headsets

OpenVRX draws with Direct3D 11 and doesn't need a particular maker's card. How
the picture gets onto a headset depends on who holds its display:

| | Graphics card | What it needs |
|---|---|---|
| **Windows keeps it for headsets** | any | nothing; Windows has an interface for it |
| **NVIDIA's driver keeps it** ("direct mode") | NVIDIA | nothing |
| **It is an ordinary monitor** ("extended mode") | any | the desktop extended onto it, in its own resolution and not turned |
| **AMD's driver keeps it** for SteamVR | AMD | OpenVRX can't use it like that: quit OpenVRX, turn on "Advanced Settings" in SteamVR's settings, press "Disable Direct Mode" under "Developer", close SteamVR |
| **Its driver shows the pictures**, as wireless ones do | whatever the driver supports | that driver |

OpenVRX finds out by itself which one it is, and says what to change when none
of them works. A headset it has no name for is treated like every other.

With two graphics cards it draws on the one that the headset is plugged into,
except when the headset is a monitor there and the other card has more memory.
When the headset's driver shows the pictures, it draws on the card that driver
uses.
Games have to draw on the same card, and are told which one it is.

Tried with real headsets, all on an RTX 4060: an HTC Vive and a Dell Visor
through NVIDIA's direct mode, and a PICO 4 whose driver, ALVR, shows the
pictures itself. The way for monitors has been tested on an ordinary one. The
way through Windows' interface for headsets has never lit up a real panel, only
its parts are tested. No AMD or Intel card has run OpenVRX yet. If you have one,
a [report](https://github.com/7xnbt/OpenVRX/issues) helps, also when everything
works.

## Build it yourself

You need 64-bit Windows, [Rust](https://rustup.rs) 1.88 or newer (MSVC) and the
Visual Studio Build Tools with the Windows SDK.

```console
git clone https://github.com/7xnbt/OpenVRX
cd OpenVRX
cargo dist
```

That makes `target\dist\openvrx.exe`. Use `cargo dist` and not
`cargo build`: it puts the libraries that games load into the program.

No headset? Start one that isn't there:

```console
target\dist\openvrx.exe daemon --simulate index
target\dist\openvrx.exe ctl devices
```

`openvrx.exe ctl help` lists everything the command line can do.

## How it is built

```mermaid
flowchart LR
    H[Headset, controllers,<br>base stations] --> D[SteamVR's drivers]
    D --> R[Runtime<br><i>tracking, input, room</i>]
    G[OpenVR and<br>OpenXR games] <--> R
    R --> C[Compositor<br><i>distortion, reprojection</i>]
    G -- images --> C
    B[Dashboard] -- overlay --> C
    C --> P[Panel]
    A[Desktop app] <--> R
```

24 crates, each with one job, about 230,000 lines of Rust and more than 2,300
tests. [docs/architecture.md](docs/architecture.md) goes through them, shows
how tracking works and how it is measured, and explains how to run the tests.

## Helping

- **Try it on your hardware** and open an issue with what happened. The
  logs in `%LOCALAPPDATA%\OpenVRX\logs` help. Look through them before you
  post them: they contain your PC's name and your devices' serial numbers.
- **Send changes.** `cargo test -p <crate>` for what you touched, a test for
  what you fixed, and only claims that were tried.
- Please don't send files, art or code of Valve or of headset makers.

## License

[MIT](LICENSE-MIT) or [Apache-2.0](LICENSE-APACHE), whichever you prefer.
What others made is listed in [THIRD-PARTY-NOTICES.txt](THIRD-PARTY-NOTICES.txt).

OpenVRX is an independent project. It isn't made, supported or approved by
Valve or by any headset's maker. SteamVR, Steam and all other names belong to
their owners.

Thanks to the people behind Monado, libsurvive, lighthouse-manager, egui and
the Khronos specifications. Their work made this one possible.
