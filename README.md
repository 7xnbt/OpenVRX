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

[**Download**](https://github.com/7xnbt/OpenVRX/releases/latest) ·
[A tour](#a-tour) ·
[What works today](#what-works-today) ·
[How it works](docs/architecture.md)

<img src="docs/images/dashboard.png" width="900" alt="The OpenVRX dashboard in the headset: a curved panel with the game library, a column of buttons on its left and a bar below it">

</div>

> [!NOTE]
> OpenVRX is young. It has been tried on **one PC with three headsets**, and
> [the list of what is missing](#not-there-yet) is honest. If it doesn't work
> with your headset, a report helps more than anything else.

**Contents:** [New in 0.1.2](#new-in-012) · [Why](#why) ·
[A tour](#a-tour) · [Download](#download) ·
[What works today](#what-works-today) ·
[Graphics cards and headsets](#graphics-cards-and-headsets) ·
[Questions](#questions) · [Build it](#build-it-yourself) · [Helping](#helping)

## New in 0.1.2

- **Steadier games.** A game that asked for its next picture a little late used
  to lose a whole refresh. On a Vive, a typical half minute of one game lost 120
  of its 2,685 refreshes before and none now.
- **Motion smoothing**, for late pictures or at half the refresh rate, with a
  strength you choose. For everything or for a single game.
- **Trackers and base stations with any headset.** A tracker on the headset
  joins the two worlds, and calibrates itself while you look around.
- **Your own icons**, from any picture, for devices, buttons, pages and games.
- **Quieter.** Nothing pops up in the headset when a game starts, and the PC
  tells you about problems only, not about every device that comes and goes.
- **A camera with depth**, less waiting for the virus scanner when a game opens,
  and light on controllers that you can turn down.

[All releases](https://github.com/7xnbt/OpenVRX/releases)

## Why

SteamVR is good, and it is closed. When tracking feels late, a headset stays
black or a setting is missing, all you can do is wait. OpenVRX does the same
job in the open: every step from the driver's first pose to the last pixel on
the panel is here to be read, measured and changed.

It runs the drivers you have. SteamVR's drivers load unmodified into OpenVRX:
Lighthouse, Oasis for Windows Mixed Reality, PlayStation VR2 and others. And it
runs the games you have: its own libraries answer OpenVR and OpenXR 1.1, with
Direct3D 11 and 12, Vulkan and OpenGL.

## A tour

### In the headset

Your library with covers, your desktop, quick settings, a keyboard, and every
setting that matters without taking the headset off. The desktop can be a
theater, or hang on one of your controllers.

<table>
<tr>
<td width="50%"><img src="docs/images/playing.png" alt="The page of the running game in the dashboard, with its frame rate and settings of its own"></td>
<td width="50%"><img src="docs/images/customize.png" alt="The Customize page in the headset, with switches and arrows for each button"></td>
</tr>
<tr>
<td align="center"><sub>The running game, with settings of its own</sub></td>
<td align="center"><sub>Changing the dashboard from inside VR</sub></td>
</tr>
</table>

**One game at a time.** Start another game and the one that runs is closed
first: asked, then its window, then by force. You can switch that off. While a
game loads and draws nothing, you stand in your surroundings and not in front
of a frozen picture.

**The headset's camera** comes with a double click of the system button, or in
a window on the desktop. In VR the room is drawn from where your eyes are, with
the floor and the walls at about their real distance.

### A steady picture

Prediction, smoothing, render scale and frame limits, for everything or for a
single game, with graphs that show what a change did. The refresh rate is picked
from those your headset really has.

**Motion smoothing** compares a game's last two pictures and moves hands,
objects and scenery on until the next one comes. It takes about half a
millisecond for each new picture on an RTX 4060, and works on every maker's
card.

<table>
<tr>
<td width="50%"><img src="docs/images/smoothing.png" alt="The Video settings in the headset, with motion smoothing for late frames"></td>
<td width="50%"><img src="docs/images/app-game.png" alt="The page of one game in the desktop app, where it has motion smoothing of its own"></td>
</tr>
<tr>
<td align="center"><sub>Video settings, in the headset</sub></td>
<td align="center"><sub>A game with its own settings, on the PC</sub></td>
</tr>
</table>

**Shorter waits.** Windows' virus scanner checks a game's libraries one after
the other while the game loads. OpenVRX opens them ahead and several at once, so
the same checks are done sooner. Nothing is skipped.

### Your room and your devices

**Set up step by step.** Pick room scale or stationary, lay a controller on the
floor, and draw the edge, mark its corners or pick a size. The line appears on
the floor as you go. Nothing changes until you save it.

**Base stations with a headset that tracks itself.** Fix a tracker to the
headset and turn it on, and your trackers and lighthouse controllers are in the
same room as the headset. It gets better as you play, and notices when the
tracker has slipped.

<table>
<tr>
<td width="50%"><img src="docs/images/room.png" alt="The room page while a boundary is being drawn"></td>
<td width="50%"><img src="docs/images/app-tracker.png" alt="The tracker on the headset in the desktop app, with its calibration and the difference now"></td>
</tr>
<tr>
<td align="center"><sub>Drawing the boundary, seen from above</sub></td>
<td align="center"><sub>A tracker on the headset, calibrating itself</sub></td>
</tr>
</table>

**The hardware.** OpenVRX turns controllers and trackers off, switches base
stations on and off with VR, shows your IPD while you move the slider, and says
in plain words what a plugged-in headset is still missing.

### Make it yours

A theme changes the app, the status window **and** the dashboard in the
headset. Eight come with it; colors, corners, fonts, backgrounds, the logo and
single elements can be changed, and a theme is a small text file to share.

<div align="center">
<img src="docs/images/themes.webp" width="820" alt="The dashboard in four looks, one after the other">
</div>

Every icon can be replaced on its own, with any picture you have: PNG, JPEG,
SVG, GIF, WebP, HEIC and more. The dashboard's buttons can be hidden, sorted and
moved to the other side. You choose what the bar shows, how large the tiles are,
and what opens first.

<table>
<tr>
<td width="50%"><img src="docs/images/app-dashboard.png" alt="The dashboard's settings in the desktop app, with a preview of the layout"></td>
<td width="50%"><img src="docs/images/app-themes.png" alt="The Personalize page in the desktop app"></td>
</tr>
<tr>
<td align="center"><sub>The dashboard's layout, with a live preview</sub></td>
<td align="center"><sub>Themes in the desktop app</sub></td>
</tr>
</table>

<sub>All pictures are drawn by OpenVRX itself. The games in them are made up.</sub>

## Download

1. Get `openvrx-0.1.2-setup.exe` from the
   [latest release](https://github.com/7xnbt/OpenVRX/releases/latest) and open
   it. It installs OpenVRX for your account, without administrator rights.
2. Have **Steam and SteamVR installed**. OpenVRX takes the headset drivers,
   device icons and backgrounds from there; it contains none of them.
3. Close SteamVR, plug in the headset and start OpenVRX. Headsets
   with base stations are asked for a play area at the first start. All others
   bring their own, and can set one up if they want to.
4. For SteamVR games, turn on **Act as SteamVR** in the settings and start the
   game from Steam or from OpenVRX's library. What was there before is put back
   when you quit.

To update, open the installer of the new version: your settings and your room
stay. To remove OpenVRX, use Windows' list of installed apps.

If you would rather not install it, rename the file to `openvrx.exe`. It is the
whole program, and runs from any folder.

The file isn't signed by a known publisher, so Windows may warn. You can check
it against `SHA256SUMS.txt` in the release, or
[build it yourself](#build-it-yourself).

Settings and logs are in `%LOCALAPPDATA%\OpenVRX`. Nothing is sent anywhere.

## What works today

Checked on one Windows 11 PC with an NVIDIA RTX 4060.

| | |
|---|---|
| **HTC Vive** with wands | picture, tracking, controllers and the camera; steady at its 89.5 pictures a second in a game |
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
- **Motion smoothing** is off by default and has run on a Vive only. Edges of
  things that move fast can wobble.
- **A tracker on the headset** has been tried with one real setup, a Windows
  Mixed Reality headset. The calibration of 0.1.2 is new and has been measured
  with simulated devices only.
- **Anti-cheat.** Online games may refuse any runtime they don't know. OpenVRX
  points out games that ship an anti-cheat and never tries to get around one.
- **Linux and macOS.** The runtime is for Windows only: it draws with Direct3D
  and loads the Windows versions of the headset drivers. Linux needs a port of
  both. For macOS there are no drivers to load, because SteamVR left it in 2020.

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

## Questions

**Does it replace SteamVR?** While it runs, yes. SteamVR has to stay installed,
because the headset drivers come from there, and it can't start as long as
OpenVRX is open. After you quit, everything is as it was.

**Will I be banned for using it?** Nobody can promise anything for a game with
an anti-cheat. OpenVRX marks those games and hides nothing from them. If in
doubt, play them with SteamVR.

**Why does Windows warn about the file?** It isn't signed by a known publisher.
Check it against `SHA256SUMS.txt`, or build it yourself.

**Something is wrong. What now?** "Create system report" in the menu collects
what is needed. Then [open an issue](https://github.com/7xnbt/OpenVRX/issues).

## Build it yourself

You need 64-bit Windows, [Rust](https://rustup.rs) 1.88 or newer (MSVC) and the
Visual Studio Build Tools with the Windows SDK.

```console
git clone https://github.com/7xnbt/OpenVRX
cd OpenVRX
cargo dist
```

That makes `target\dist\openvrx.exe`. A copy of it with `setup` in its name is
the installer. Use `cargo dist` and not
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

24 crates, each with one job, about 250,000 lines of Rust and more than 2,600
tests. [docs/architecture.md](docs/architecture.md) goes through them, shows
how tracking works and how it is measured, and explains how to run the tests.

## Helping

- **Try it on your hardware** and open an issue with what happened. The file
  that "Create system report" in the menu makes helps, also after a crash. It
  replaces the names and serial numbers it recognizes, but look through it
  before you post it.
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
