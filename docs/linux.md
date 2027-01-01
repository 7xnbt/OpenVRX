# Games on Linux

How programs find OpenVRX on Linux, what they can draw with, and what Proton
needs for Windows games.

**None of this has been tried with a real game, with Proton, in Steam's
container or on a real graphics card.** The libraries are tested with programs
of our own, on Mesa's software renderer, in Linux under Windows (WSL). What is
said about Proton and Steam comes from their public sources and documentation.
Please report what you find.

- [The files](#the-files)
- [What programs can draw with](#what-programs-can-draw-with)
- [Windows games: Proton](#windows-games-proton)
- [Steam's container](#steams-container)
- [When a game doesn't find OpenVRX](#when-a-game-doesnt-find-openvrx)
- [The headset's display](#the-headsets-display)
- [How the parts work together](#how-the-parts-work-together)

## The files

The runtime writes them into `client` in its own folder, which is
`~/.local/state/openvrx` (or `openvrx` in `$XDG_STATE_HOME`, or
`$OPENVRX_HOME`):

| file | who loads it |
|---|---|
| `client/bin/linux64/vrclient.so` | `libopenvr_api.so` of OpenVR programs, and Proton |
| `client/bin/version.txt` | Steam takes a runtime without it for a broken one |
| `client/libopenvrx_openxr.so` | the OpenXR loader |
| `client/openvrx_openxr.json` | the OpenXR loader, to find the library |
| `client/bin/vrpathreg.sh`, `client/bin/linux64/vrpathreg` | installers of drivers |

An OpenVR program reads `openvr/openvrpaths.vrpath` in `$XDG_CONFIG_HOME` or
`~/.config`, or the file that `VR_PATHREG_OVERRIDE` names. It takes the first
folder in the list `runtime` there, or the one that `VR_OVERRIDE` names, and
loads `bin/linux64/vrclient.so` below it. "Act as SteamVR" puts OpenVRX first
in that list while it runs.

An OpenXR program reads `openxr/1/active_runtime.json` in the same places, or
the file that `XR_RUNTIME_JSON` names.

Both libraries are for 64-bit programs only. OpenVR programs with 32 bits look
for `bin/vrclient.so`, which doesn't exist.

## What programs can draw with

| | OpenVR | OpenXR |
|---|---|---|
| Vulkan | textures and slices of arrays | `XR_KHR_vulkan_enable`, `XR_KHR_vulkan_enable2` |
| OpenGL | refused | not offered |
| DMA-BUF | refused | not offered |
| nothing | background programs, pixels and files on overlays | `XR_MND_headless` |

What is refused gets an error, and the program's log in `logs/apps` says why.
Programs can't get the texture of an overlay or of the mirror either.

Pictures are shared as opaque file descriptors, so a program and OpenVRX have to
use the **same graphics card with the same driver**. A program needs Vulkan's
extensions `VK_KHR_external_memory` and `VK_KHR_external_memory_fd`, which
OpenVR and OpenXR tell it to enable. No semaphores are shared: the library
waits for the program's work by itself and tells the runtime how far it is.

## Windows games: Proton

Proton has two bridges, and OpenVRX builds what both look for:

| the game uses | Proton's part | what it loads of OpenVRX |
|---|---|---|
| OpenVR | `vrclient` | `vrclient.so`, with the functions `HmdSystemFactory` and `VRClientCoreFactory` |
| OpenXR | `wineopenxr` | the active OpenXR runtime, through the OpenXR loader |

What they need, as far as the sources tell:

- **The file of OpenVR's runtimes has to exist**, also for games that use OpenXR
  only. Without it Proton believes that there is no VR at all, and games with
  OpenXR find no headset. So "Act as SteamVR" has to be on, or `VR_OVERRIDE`
  has to be set beside a file that is there.
- OpenVR's interfaces in the versions that games were built for. The bridge
  passes calls on to the tables of the Linux library.
- Vulkan for the pictures. Proton turns Direct3D 11 and 12 into Vulkan and
  passes on `VRVulkanTextureData_t` or uses `XR_KHR_vulkan_enable`.
- `XR_KHR_convert_timespec_time` for games that ask for Windows' performance
  counter.

Known limits:

- Games with OpenGL don't work.
- Old games with 32 bits don't work.
- `GetOverlayTexture`, mirror textures and views of overlays are refused.
- Settings for one game are kept under its number at Steam (`SteamAppId`).
  Without Steam it goes by the name of its `.exe`, which is read from the
  command line, as the process itself is Wine's.

## Steam's container

Proton runs games in a container (pressure-vessel). They have to get to the
same places as OpenVRX:

| what | where | in the container |
|---|---|---|
| the libraries | `client` in OpenVRX's folder | part of your home folder |
| the socket, and the second one for descriptors | OpenVRX's folder | the same |
| shared memory | `/dev/shm` | should be the same |

Your home folder is shared, so **nothing has to be set as long as OpenVRX's
folder is in it**. If `OPENVRX_HOME` or `XDG_STATE_HOME` is somewhere else, the
container has to be told in the game's launch options in Steam. Folders
are separated by colons:

    PRESSURE_VESSEL_FILESYSTEMS_RW=/data/openvrx %command%

With `_RO` instead of `_RW` the game couldn't write its log there.
`OPENVRX_HOME` has to have the same value for the game as for OpenVRX.

For games that use OpenXR, Proton 9 and newer need this too, unless Steam does
it already:

    PRESSURE_VESSEL_IMPORT_OPENXR_1_RUNTIMES=1 %command%

or the runtime's file by name:

    XR_RUNTIME_JSON="$HOME/.local/state/openvrx/client/openvrx_openxr.json" %command%

Steam as a **Flatpak or Snap** has a home folder and shared memory of its own,
and other process numbers. OpenVRX refuses programs whose process it can't see,
so games started from there don't work.

## When a game doesn't find OpenVRX

1. Look into `~/.local/state/openvrx/logs/apps`. Every program that has loaded
   one of the libraries leaves a log there. No log means that the library
   wasn't loaded.
2. Start the game past the file of runtimes, with these launch options:

       VR_OVERRIDE="$HOME/.local/state/openvrx/client" %command%

3. `PROTON_LOG=1 %command%` writes Proton's side to `~/steam-<number>.log`.
4. `VK_LOADER_DEBUG=error,warn` shows why Vulkan finds no card, and a message
   about another graphics card or driver in the log of step 1 means that the
   game and the headset use different ones.

A report helps most with both logs, the name of the graphics card, the version
of its driver, and the version of Proton. The logs contain your PC's name.

## The headset's display

**No headset has shown a picture through this yet.** It is tested with a made-up
desktop that lends displays, with windows in WSL, and on Mesa's software
renderer.

Linux keeps the display of a headset out of the desktop, and the desktop lends
it to OpenVRX. That takes one of these:

- KDE Plasma, GNOME from version 47 on, Sway, Hyprland or another desktop with
  `wp_drm_lease_device_v1`,
- a session with X11 whose server has RandR 1.6, or with NVIDIA's driver.

The headset has to be plugged into the card that draws; OpenVRX moves to that
card by itself when it knows it. If Linux doesn't know that a display belongs to
a headset, the desktop shows itself on it like on a monitor. OpenVRX then covers
it with a window, which can cost a refresh or two of delay.

If there is no picture, the status page of the app says why and what to do. With
NVIDIA's driver Linux may need the kernel option `nvidia_drm.modeset=1`.

### Trying a headset without the runtime

This shows a test picture on the headset's display for ten seconds, through the
same code as the runtime. Close SteamVR and OpenVRX first, and run it in a
terminal of the desktop:

    ./openvrx headset-picture

Each eye should see a grid with a red, a green, a blue and a white square, and a
white bar that moves without jumps. The left eye sees one white square above it,
the right eye two. `--list` only says what is connected, and `--help` names the
other options.

It writes `openvrx-headset-picture.txt`: the desktop, the graphics cards, the
connected displays, what happened, and the times between the refreshes. Serial
numbers and names of users aren't in it. That file, and whether the picture was
right, is what we need to know. The runtime writes the same facts into its log and
into the support report.

## How the parts work together

This is for whoever works on OpenVRX. What is the same as on Windows is in
[architecture.md](architecture.md).

**No headset has shown a picture yet.** The compositor draws all that it draws on
Windows, but only Mesa's software renderer has done that so far. Its pictures
were compared with those of Windows.

| crate or folder | what it does on Linux |
|---|---|
| `openvrx-vulkan` | everything that calls Vulkan: cards, images, drawing, sharing |
| `openvrx-ipc` | the protocol, and beside it a second socket that passes descriptors |
| `openvrx-compositor`, `gpu/linux.rs` | the card of the runtime, and the images of programs |
| `openvrx-compositor`, `renderer/backend/linux.rs` | the names the painters use for what they draw with |
| `openvrx-compositor`, `renderer/paint/tools/linux.rs` | what the painters draw with |
| `openvrx-compositor`, `renderer/wait/linux.rs` | waking up on time, and going before other programs |
| `openvrx-compositor`, `renderer/output/linux` | the ways to a display |

### A program's picture

1. The program asks for images. The runtime makes them, each with memory of its
   own, and answers with a number for each.
2. The library in the program fetches the descriptors with these numbers. Beside
   each comes a text that says how the image was made, because both sides have to
   describe it to Vulkan in the same way. Another card or another driver is
   refused by name.
3. The program draws and submits. A thread of the library waits for the
   program's card and writes the number of the finished frame into memory that
   the runtime sees too.
4. The runtime takes the newest finished frame. While its card reads the image
   it owns it, in Vulkan's sense, and it gives it back with the same work.
5. When the program ends, the runtime notices and writes the highest number
   there is, which means "nothing more will come".

Between uses an image always lies in `SHADER_READ_ONLY_OPTIMAL` and belongs to
nobody (`VK_QUEUE_FAMILY_EXTERNAL`). Who may use it when follows from the numbers,
as on Windows. No semaphore is shared.

### The card

Windows gives every card a number, Vulkan doesn't. OpenVRX makes one from the
UUID that a driver gives its card, so every program finds the same card with the
same driver. Mesa's software renderer is taken when there is no card that can be
used, and the user is told why.

Needed are Vulkan 1.1, `VK_KHR_dynamic_rendering` and
`VK_KHR_external_memory_fd`. What is missing is named in the log.

### Shader programs

The source is HLSL, the same as for Windows. `cargo shaders` compiles it to
SPIR-V with `dxc` of the Vulkan SDK, and the results are in the repository, in
`renderer/shaders/spirv` for the compositor and in `gpu/shaders/spirv` for the
dashboard. So nobody else needs that compiler. After a change to a `.hlsl` file, or
to the tables in `renderer/paint/shaders.rs` and `gpu/linux/shaders.rs`:

    cargo shaders

A test compares the sources with what the files were made of. Where registers end
up is in the documentation of `openvrx_vulkan::program`.

### Drawing

The painters are the same code for both systems. They use `renderer/backend.rs`
and `renderer/paint/tools.rs`, which have a file for each system. Two things
differ:

- Drawing doesn't fail at once. The first thing that went wrong comes out when
  the work is handed over, and all of that work is dropped.
- A program is compiled for the kind of target it draws to. The list `PREPARED`
  in `tools/linux.rs` says for which, before the first picture. The tests fail
  when something is drawn that isn't in it.

The VR View gets its pictures as on Windows, through shared memory: the card
copies them into memory that the processor can read, and nothing waits for that.

To see the compositor at work without a headset, with a program, overlays and the
boundary, and to read afterwards how evenly the pictures came:

    cargo run --release -p openvrx-compositor --features renderer,testing --example watch -- 20

`--software` takes Mesa's software renderer, `--no-window` shows no window, and
`OPENVRX_TEST_PICTURES` names a folder for a picture of each part.

Two small programs draw with Vulkan through a runtime that is already running,
as a game would, for 20 seconds or as many as they are told:

    cargo run -p openvrx-openvr --example vulkan_game -- 20
    XR_RUNTIME_JSON=~/.local/state/openvrx/client/openvrx_openxr.json \
        cargo run -p openvrx-openxr --example vulkan_app -- 20

The first one draws on the processor, so the runtime must do that too: it works
only on a PC without a usable graphics card, or in a virtual machine.

### Threads and the card's order

The threads that draw and show want to go before all others. Linux allows that
only to users with a limit `rtprio`, and otherwise the log says how to get it.
On the graphics card the compositor asks for the highest rank that the driver
gives (`VK_EXT_global_priority`); the log names it. Without either, a busy game can
make the picture stutter.

### The way to a display

`output/open/linux.rs` chooses, and `output/linux` has the ways:

| file | what it is |
|---|---|
| `panel.rs` | the headset's display itself, without a desktop in between (`VK_KHR_display`) |
| `lease_wayland.rs`, `lease_x11.rs` | asking the desktop for it, and noticing when it takes it back |
| `cover.rs` | a window that covers a monitor of the desktop |
| `window.rs` | a window for a simulated headset |
| `chain.rs` | the images of any of them |
| `refreshes.rs` | when the display starts over |
| `traffic.rs` | the pictures on their way to it |
| `decide.rs`, `session.rs` | what is chosen, and what the user is told; nothing there calls anybody |

A display tells its refreshes in the first of these ways that its driver has:
waiting for pictures by their numbers (`VK_KHR_present_wait`), fences at the first
pixel (`VK_EXT_display_control`, panels only), or measuring when it lets go of an
image. The log names the way that is used. The third needs all images to be on
their way, so a panel gets two of them instead of three then.

Nothing may hold the frame loop up. That is why images are only taken when one is
free, and why a window that covers a monitor under Wayland uses `MAILBOX`: with
`FIFO` a driver may wait until the desktop shows the window, which it doesn't
while the screen is locked.

### The dashboard

The dashboard is the same program as on Windows, and hands its pictures over as
every program does. What the system has to do with it is in files named
`linux.rs`:

- **Letters.** Those that OpenVRX's own fonts don't have come from a font that
  `fc-list` (fontconfig) finds.
- **Keyboard.** `libxkbcommon.so.0` says what the keys write. The layout is the one
  of `XKB_DEFAULT_LAYOUT` and `XKB_DEFAULT_VARIANT`, or of
  `/etc/X11/xorg.conf.d/00-keyboard.conf` (written by `localectl`), or of
  `/etc/default/keyboard`, and American otherwise. No desktop tells other programs
  that the user has switched to another one.
- **Loudness.** Read and changed through `pactl`, for PipeWire and PulseAudio.
- **Dashboard sounds.** Each is played by `pacat`, which comes with `pactl`, or by
  `aplay`. Without either the log says so once.
- **Clock.** Twelve or 24 hours as the locale has it.

The PC's desktop isn't in the headset on Linux: it can neither be shown nor used
from there. It would need the desktop portal and PipeWire. The headset's sound can't
be played on the PC as well. Both pages say so.
