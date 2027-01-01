<div align="center">

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="assets/brand/openvrx-logo-on-dark.svg">
  <img src="assets/brand/openvrx-logo-on-light.svg" width="130" alt="The OpenVRX logo: VR goggles with a gear">
</picture>

# OpenVRX

**Play your PC VR games without SteamVR running.**

OpenVRX is an open-source alternative to SteamVR for Windows, written in Rust.<br>
It uses the headset drivers you already have and opens the games you already own.<br>
Linux has a preview for testers.

[![Windows 10 and 11](https://img.shields.io/badge/Windows-10%20%7C%2011-6D929B)](#download)
[![Linux: preview](https://img.shields.io/badge/Linux-preview-ACD1E9)](#linux)
[![Rust 1.88 or newer](https://img.shields.io/badge/Rust-1.88%2B-B7AFA3)](#build-it-yourself)
[![License: MIT or Apache-2.0](https://img.shields.io/badge/license-MIT%20or%20Apache--2.0-C1DAD6)](#license)
[![Status: early](https://img.shields.io/badge/status-early-E8D0A9)](#what-works-today)

[**Download**](https://github.com/7xnbt/OpenVRX/releases/latest) ·
[A tour](#a-tour) ·
[What works today](#what-works-today) ·
[New in 0.1.4](#new-in-014) ·
[Linux](#linux) ·
[Questions](#questions)

<img src="docs/images/dashboard.webp" width="900" alt="The OpenVRX dashboard in the headset: a curved panel with a library of games, a column of buttons on its left and a bar below it">

</div>

> [!NOTE]
> OpenVRX is young. It has been tried on **one PC with three headsets**: an HTC
> Vive, a Dell Visor and a PICO 4. Read [what is missing](#not-there-yet) before
> you count on it.

## Why

SteamVR is closed. When tracking feels late, a headset stays black or a setting
is missing, all you can do is wait for somebody to fix it. OpenVRX does the same
job in the open, so you can look, measure and change it.

- **Your headset's driver.** SteamVR's drivers load into OpenVRX as they are:
  Lighthouse, Oasis for Windows Mixed Reality, PlayStation VR2 and others.
- **Your games.** OpenVR and OpenXR 1.1, with Direct3D 11 and 12, Vulkan and
  OpenGL.
- **Your settings.** Resolution, frame rate, motion smoothing and more, for
  everything or for a single game.
- **Your data.** There is no account, and nothing about you is sent anywhere.
  OpenVRX only asks GitHub twice a day whether there is a newer version, and you
  can switch that off.

## A tour

### In the headset

The dashboard has your library, your desktop, a keyboard and the settings that
matter, so the headset can stay on. You can watch the desktop on a big cinema
screen, or pin it to one of your controllers.

**The desktop goes where you want it.** Detach it, hold the bar below it and
carry it anywhere: up, down and around you, at the distance you chose. Its
buttons are right under it, and it works while you play.

<div align="center">
<img src="docs/images/detached.webp" width="720" alt="The detached desktop beside the player, with two rows of buttons and a bar to move it right below">
</div>

<table>
<tr>
<td width="50%"><img src="docs/images/playing.webp" alt="The page of the running game in the dashboard, with its frame rate, resolution and field of view"></td>
<td width="50%"><img src="docs/images/room.webp" alt="The room page in the dashboard while a boundary is being drawn, seen from above"></td>
</tr>
<tr>
<td align="center"><sub>The running game, with settings of its own</sub></td>
<td align="center"><sub>Drawing the boundary</sub></td>
</tr>
</table>

- **One game at a time.** Start another, and the one that runs is closed first.
  It is asked to quit, and after about 15 seconds it is ended, so save before
  you switch. You can turn this off.
- **Quiet sounds.** Buttons, switches and a game that starts each have a short
  sound of their own. Moving over things, scrolling and typing stay silent, and
  you can turn them down or off.
- **No frozen pictures.** While a game loads, you see a virtual landscape.
- **See your room.** A double click of the system button shows the headset's
  camera, with the floor and the walls at about their real distance.

### On the desktop

The same games and settings are in a normal window, with a page for each game.
When a game starts, OpenVRX opens its program files ahead, so your antivirus can
be done with them sooner. Every file is still checked.

<div align="center">
<picture><source media="(prefers-color-scheme: dark)" srcset="docs/images/app-dark.webp"><img src="docs/images/app-light.webp" width="900" alt="Two windows of the desktop app: the library, and the page of one game with its own settings"></picture>
</div>

### On the monitor

**VR View** shows what the headset shows, for people who watch and for
recordings. It makes one wide picture of both eyes. The switch for that is
**Combine eyes**, in VR View's options and on the page Video. How much more you
see to the sides depends on how far the headset's eyes look apart.

<div align="center">
<img src="docs/images/both-eyes.webp" width="900" alt="On the left both eyes next to each other, each showing the same panel; on the right one wide picture of both">
<br><sub>Both eyes next to each other, and combined</sub>
<br><br>
<picture><source media="(prefers-color-scheme: dark)" srcset="docs/images/app-view-dark.webp"><img src="docs/images/app-view-light.webp" width="560" alt="The VR View window with its options open: Combine eyes, size, symmetric view and image stabilization"></picture>
</div>

The picture can also be stabilized, shown in full screen and without the
boundary or the dashboard.

### A steady picture

**Motion smoothing** compares a game's last two pictures and moves hands,
objects and scenery on until the next one comes. It takes about half a
millisecond for each new picture on an RTX 4060. Use it for late pictures only,
or at half the refresh rate.

<table>
<tr>
<td width="50%"><img src="docs/images/smoothing.webp" alt="The Video settings in the headset, with motion smoothing for late frames and six looks for the colors"></td>
<td width="50%"><picture><source media="(prefers-color-scheme: dark)" srcset="docs/images/app-video-dark.webp"><img src="docs/images/app-video-light.webp" alt="The Video page of the desktop app, with a choice of the refresh rates of the headset"></picture></td>
</tr>
<tr>
<td align="center"><sub>Motion smoothing and colors</sub></td>
<td align="center"><sub>The refresh rates your headset really has</sub></td>
</tr>
</table>

**Colors.** Brightness, contrast, saturation and warmth, or one of six looks. The
headset and VR View both show them, and games don't have to support anything.

### Your room and your devices

**Set up step by step.** Pick room scale or stationary, lay a controller on the
floor, then draw the edge, mark its corners or pick a size. Nothing changes
until you save it. The controller is still found where the tracking trembles or
loses it for a moment. When the height isn't certain, OpenVRX asks you.

**Vive and Index controllers with other headsets.** Mount a Vive tracker firmly
on a headset that doesn't use base stations, such as a Windows Mixed Reality
one. OpenVRX then lines up your controllers and trackers with it while you look
around, and notices when the tracker has slipped. The Tracking page is there
once **Advanced settings** at the bottom of the sidebar is on.

**Power.** OpenVRX can turn off controllers and trackers. With a headset that
uses base stations, it also switches those on and off with VR, over Bluetooth.

<table>
<tr>
<td width="50%"><picture><source media="(prefers-color-scheme: dark)" srcset="docs/images/app-tracker-dark.webp"><img src="docs/images/app-tracker-light.webp" alt="The Tracking page of the desktop app, with a tracker on the headset that is lined up"></picture></td>
<td width="50%"><img src="docs/images/customize.webp" alt="The Dashboard settings in the headset, with the side of the buttons and the size of the tiles"></td>
</tr>
<tr>
<td align="center"><sub>A tracker on the headset, lined up</sub></td>
<td align="center"><sub>The dashboard, arranged your way</sub></td>
</tr>
</table>

### Make it yours

A theme changes the app and the dashboard in the headset. Eight come with
OpenVRX. You can change colors, corners, fonts and backgrounds, and share a theme
as a small text file. Any icon can be replaced with a picture of your own; the
pictures themselves aren't in that file.

<div align="center">
<img src="docs/images/themes.webp" width="820" alt="The dashboard in four looks, one after the other">
</div>

<table>
<tr>
<td width="50%"><picture><source media="(prefers-color-scheme: dark)" srcset="docs/images/app-themes-dark.webp"><img src="docs/images/app-themes-light.webp" alt="The Personalize page of the desktop app with the eight themes"></picture></td>
<td width="50%"><picture><source media="(prefers-color-scheme: dark)" srcset="docs/images/app-dashboard-dark.webp"><img src="docs/images/app-dashboard-light.webp" alt="The Dashboard page of the desktop app, with a preview of the layout"></picture></td>
</tr>
<tr>
<td align="center"><sub>The themes that come with it</sub></td>
<td align="center"><sub>The layout of the dashboard, with a preview</sub></td>
</tr>
</table>

<sub>OpenVRX drew all of these windows and panels. The games, their covers and
the landscape behind the dashboard are made up for the pictures.</sub>

## Download

For VR you need Windows 10 or 11 with **Steam and SteamVR installed**. OpenVRX takes
the headset drivers and device icons from there and contains none of them.

1. Get `openvrx-0.1.4-setup.exe` from the
   [latest release](https://github.com/7xnbt/OpenVRX/releases/latest) and open
   it. It installs for your account, without administrator rights.
2. Close SteamVR, plug in the headset and start OpenVRX. With base stations it
   asks for a play area the first time.
3. Start a game from OpenVRX's library.

**To start games from Steam as well**, open the Startup page and turn on
**Act as SteamVR**. SteamVR is back when you quit. OpenXR games started outside
the library also need **Use OpenVRX** beside "OpenXR runtime" on the same page.
That asks for administrator rights, and stays until you put the previous one
back there.

**Windows may warn about the file**, because no known publisher has signed it.
If you got it from the release page and want to go on, choose "More info" and
then "Run anyway". To check it first, compare what this prints with
`SHA256SUMS.txt` in the release:

```powershell
Get-FileHash openvrx-0.1.4-setup.exe
```

**To update**, click on **Outdated** in the small status window, then on
**Update**. OpenVRX downloads the new version, checks it, closes and opens
again; your settings and your room stay. OpenVRX 0.1.2 and older can't do that
yet: open the new installer once.

**To remove it**, use Windows' list of installed apps. **To run it without
installing**, rename the file to `openvrx.exe`; it is the whole program.

Settings and logs are in `%LOCALAPPDATA%\OpenVRX`.

### Linux

**Nobody has tried this one with a real headset yet.** It draws the headset's
picture and has the libraries that games load, but it has only run in Linux under
Windows, with simulated devices, test programs and a software renderer. If you
have a headset, a test picture that takes ten seconds helps a lot. The package has
a text that says how.

| | |
|---|---|
| **File** | `openvrx-0.1.4-linux-x86_64.tar.gz` |
| **Needs** | a 64-bit PC with glibc 2.35 or newer, a graphics card with a current Vulkan driver, SteamVR for its drivers, and a desktop that lends out a headset's display, such as KDE Plasma or GNOME 47 |
| **Works in tests** | the picture, OpenVR and OpenXR programs with Vulkan, the dashboard, VR View, the app, the command line |
| **Untried** | every headset, every graphics card, every game, Proton |
| **Doesn't** | Quest and PICO, games with OpenGL or 32 bits, the PC's desktop in the headset, updates with one click |

More about games, Proton and displays is in [docs/linux.md](docs/linux.md).

## What works today

Checked on one Windows 11 PC with an NVIDIA RTX 4060. What a row doesn't mention
hasn't been checked.

| | |
|---|---|
| **HTC Vive** with wands | picture, tracking, controllers and the camera; steady at its 89.5 pictures a second in a game |
| **Dell Visor** through the Oasis driver | picture and tracking |
| **PICO 4** through ALVR | a game was played on it |
| **SteamVR games** | tested with games from Steam, and it works in them |
| **OpenXR** | Blender's VR view on a simulated headset: 80 frames per second, none missed |
| **Dashboard and desktop app** | used on that PC with real headsets; the newest parts, drawing the boundary and themes in the headset, are tested with simulated devices |

### Not there yet

- **Valve Index.** A report of 0.1.3 from one shows that it was tracked and got
  its picture at 80 Hz. Two faults a tester saw with 0.1.0, the same picture for
  both eyes and a stretched camera, are repaired but not yet confirmed.
- **Other headsets.** Any that Windows shows as a monitor, or that Windows or
  NVIDIA's driver keeps for VR, should work, and none has been tried. For
  PlayStation VR2 the picture path is written and waits for a test.
- **AMD and Intel graphics cards.** They are supported in code and untested:
  see [below](#graphics-cards-and-headsets).
- **Quest.** It should work through Steam Link or ALVR, and nobody has confirmed
  either yet. The PICO 4 was used through ALVR.
- **Never tried on real devices:** the cameras of headsets other than the Vive
  and the Index, pairing, firmware updates and switching base stations 2.0.
- **The camera's depth** is new in 0.1.2 and has been measured with simulated
  devices only.
- **Fixed foveated rendering** needs Direct3D 11 and an NVIDIA GTX 16 or RTX
  card, and has been measured with test programs, not games.
- **Motion smoothing** is off by default and has run on a Vive only. Edges of
  things that move fast can wobble.
- **A tracker on the headset** has been tried with one real setup, a Windows
  Mixed Reality headset. The calibration of 0.1.2 is new and has been measured
  with simulated devices only.
- **Anti-cheat.** Online games may refuse any runtime they don't know. OpenVRX
  points out games that ship an anti-cheat and never tries to get around one.
- **Linux** has a [preview](#linux) that nobody has tried with a real headset or a
  real game.

> [!WARNING]
> On NVIDIA cards the picture goes through a "direct mode" that NVIDIA doesn't
> document, unless Windows keeps the headset or it is an ordinary monitor. A new
> driver may break it. If the headset stays black after an update of the driver,
> go back to the older one and [tell us](https://github.com/7xnbt/OpenVRX/issues).

## New in 0.1.4

It has been played on a Dell Visor for a short time. The rest has been tested
with simulated devices only.

- **No black lens shapes.** *Combine eyes* in VR View cuts away the black edges
  that some headsets leave in their pictures. Where the headset doesn't say where
  they are, OpenVRX finds them after you have looked around for a moment.
- **Simpler settings.** Shorter names, fewer boxes, and rare settings under
  **More**, on the desktop and in the headset. The search still finds the old
  names.
- **Colors.** New in Video: six looks, and sliders for brightness, contrast,
  saturation and warmth. They show in the headset and in VR View alike.
- **Dashboard sounds.** Soft, short sounds for buttons, switches and games that
  start. They can be turned off in Audio.
- **The floor is found with worse tracking.** The controller on the floor may
  tremble a little or be lost for a moment. Before, both made the room setup
  begin again.
- **Device icons keep moving while you play.** Animated icons in the status window
  stood still beside a game.
- **A headset driver gets another chance.** One bad start used to turn a driver
  off for good, also when something else had gone wrong. Now it takes several in
  a row, and the message has a **Try again** button. Drivers that 0.1.3 turned
  off this way come back by themselves.
- **After SteamVR.** A driver that couldn't start because SteamVR was running
  starts by itself once you close SteamVR.
- **Headsets with an eye distance knob.** Small jitter of the knob's sensor no
  longer sets up the picture again and again.
- **Better reports.** More kinds of crashes leave a report, and "Create system
  report" includes the earlier ones.
- **A preview for [Linux](#linux) that draws the headset's picture**, for people
  who want to help test it.

## New in 0.1.3

- **A desktop you can place**, as large as you like, and use while you play.
- **Both eyes in one picture** in VR View, which can also be stabilized and shown
  in full screen.
- **Updates with one click**, a better pointer and filters for single devices.
- **Bring your room along.** Import the boundary and the controller bindings you
  made in SteamVR.
- **Six places of its own** to stand in while no game runs.

<div align="center">
<img src="docs/images/surroundings.webp" width="820" alt="Six simple landscapes: an aurora over a still lake, a clear mountain night, a coast at blue hour, dunes at dusk, a misty lake with firs, and a dark, quiet horizon">
</div>

[All releases](https://github.com/7xnbt/OpenVRX/releases)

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
OpenVRX is open. After you quit, everything is as it was, except the OpenXR
runtime if you changed it.

**Will I be banned for using it?** Nobody can promise anything for a game with
an anti-cheat. OpenVRX marks those games and hides nothing from them. If in
doubt, play them with SteamVR.

**Something is wrong. What now?** Open the menu ≡ of OpenVRX's small status
window and choose "Create system report". Look through the file for anything
private, then attach it to
[a new issue](https://github.com/7xnbt/OpenVRX/issues).

## Build it yourself

On Windows you need the 64-bit version, [Rust](https://rustup.rs) 1.88 or newer (MSVC) and the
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

`cargo dist` also makes the package for Linux, where it needs the header files of
ALSA (`libasound2-dev`). The files of a release are built
[on GitHub](.github/workflows/release.yml) from the source you see here.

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

27 crates, each with one job, about 320,000 lines of Rust and more than 3,000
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
