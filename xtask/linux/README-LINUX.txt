OpenVRX {version} for Linux: a preview for testers
==============================================

This version draws the picture for a headset and has the libraries that VR games
load. But nobody has tried it with a real headset, a real game or a real
graphics card yet. It was made and tested in Linux under Windows (WSL), with
simulated devices, test programs and a software renderer. If you want to play
today, stay with SteamVR or Monado. If you have a headset and half an hour, you
can help a lot: see "Try your headset".

What is there:

- the picture in the headset, for headsets that Linux sees as a display
- games that use OpenVR or OpenXR with Vulkan, and through Proton those with
  Direct3D 11 and 12
- the dashboard, the VR View on the monitor, the app with its settings, and the
  command line, "openvrx ctl"
- SteamVR's own drivers for headsets, controllers, trackers and base stations.
  OpenVRX uses a copy of those in your SteamVR; without SteamVR there are none.
- turning base stations on and off, through BlueZ, the Bluetooth service

What isn't:

- headsets whose driver wants to show the pictures itself, such as Quest and
  PICO through Steam Link or ALVR. They stay dark; only the VR View on the
  monitor shows something.
- games with OpenGL, and old games with 32 bits
- the PC's desktop in the headset, and the headset's sound on the PC as well
- installing or updating itself. A new version is a new package.


Try your headset
----------------

Close SteamVR. Unpack the package and open a terminal in its folder, on the
desktop and not over the network.

1. See whether Linux knows your headset's display:

       ./openvrx headset-picture --list

2. Show a test picture for ten seconds:

       ./openvrx headset-picture

   Each eye should see a grid with a row of red, green, blue and white. The left
   eye sees one white square above it, the right eye two. A white bar moves, and
   should do so without jumps.

3. Start the app:

       ./openvrx

   It starts the runtime for your headset. The status window says what is
   connected and, if there is no picture, why.

Please tell us how it went, also if it worked:
https://github.com/7xnbt/OpenVRX/issues
Add openvrx-headset-picture.txt, which steps 1 and 2 write into the folder, and
after step 3 the file that "Report a problem" makes in the app. Both say which
desktop, graphics cards, drivers and displays there are. Serial numbers and names
of users are left out as far as OpenVRX knows them; read the files before you
share them.


Play
----

Turn on "Act as SteamVR" on the Startup page, and start games from the app or
from Steam. SteamVR is back when you close OpenVRX. For games with OpenXR also
choose "Use OpenVRX" beside "OpenXR runtime" on the same page. That stays until
you put the previous one back there.

Games for Windows run through Proton, which needs "Act as SteamVR" also for games
with OpenXR. Some may need this in their launch options in Steam:

    PRESSURE_VESSEL_IMPORT_OPENXR_1_RUNTIMES=1 %command%

Steam as a Flatpak or Snap can't reach OpenVRX. What to look at when a game
doesn't find it is in https://github.com/7xnbt/OpenVRX/blob/main/docs/linux.md


Without a headset
-----------------

Start the runtime with a simulated HTC Vive, whose picture is in a window:

    ./openvrx daemon --simulate vive

Then in a second terminal:

    ./openvrx               the app
    ./openvrx ctl info      what runs, and what doesn't work
    ./openvrx ctl --help    all commands
    ./openvrx ctl stop      end the runtime

Other devices are generic, index, wmr, psvr2, quest, pico, pimax and varjo.
Closing the app ends the runtime too.


What it needs
-------------

A PC with a 64-bit Intel or AMD processor (x86_64), glibc {glibc} or newer
("ldd --version" says which one you have), and:

- A graphics card with a driver for Vulkan 1.1 or newer that has
  VK_KHR_dynamic_rendering and VK_KHR_external_memory_fd, such as Mesa's (AMD,
  Intel) or NVIDIA's of the last years, and libvulkan.so.1. Without one the
  processor draws, which is too slow for games. The headset has to be plugged
  into that card.
- A desktop that lends the headset's display to OpenVRX: KDE Plasma, GNOME 47 or
  newer, Sway, Hyprland or another one with wp_drm_lease_device_v1, or a session
  with X11. NVIDIA's driver may need the kernel option nvidia-drm.modeset=1.
- The right to use the headset's USB devices. The udev rules for that come with
  Steam or in a package that is mostly called steam-devices. OpenVRX says which
  device is closed to you, and what to do then.
- These libraries, which nearly every desktop has:
  always, also for the runtime and the command line: libasound.so.2 (ALSA) and
  libgcc_s.so.1
  for the picture: libwayland-client.so.0 with Wayland, libxcb.so.1 with X11
  for the dashboard's keyboard: libxkbcommon.so.0
  for the app: OpenGL 3.1, and for windows through X11 or XWayland libGL.so.1,
  libX11.so.6, libX11-xcb.so.1, libXcursor.so.1, libXi.so.6,
  libxkbcommon.so.0 and libxkbcommon-x11.so.0
  for the app on a desktop with Wayland only: libEGL.so.1,
  libwayland-client.so.0, libwayland-egl.so.1 and libxkbcommon.so.0. Menus and
  messages may turn up in odd places there.

Some things are left to programs of the desktop, and are missing without them:
fc-list and fc-match (fonts), xdg-open (opening folders), the desktop's portal,
kdialog or zenity (choosing files), pactl (sound devices and loudness), pw-play,
paplay or aplay (sounds).

While OpenVRX is open it closes a SteamVR that starts. You can turn that off on
the Startup page.


In the menu of your desktop
---------------------------

It isn't needed. In the folder of this file:

    mkdir -p ~/.local/share/applications ~/.local/share/icons/hicolor/256x256/apps
    cp openvrx.png ~/.local/share/icons/hicolor/256x256/apps/
    sed "s|^Exec=.*|Exec=\"$PWD/openvrx\"|" openvrx.desktop > ~/.local/share/applications/openvrx.desktop

Do it again when you move the folder.


Remove it
---------

If OpenVRX is the OpenXR runtime, put the previous one back on the Startup
page. Then close OpenVRX and delete this folder, and if they are there:

    ~/.local/state/openvrx                                  settings, logs, libraries
    ~/.local/share/applications/openvrx.desktop             the entry in the menu
    ~/.local/share/icons/hicolor/256x256/apps/openvrx.png   its icon
    ~/.config/autostart/openvrx.desktop                     launch at login


OpenVRX is free under the MIT or the Apache-2.0 licence, whichever you prefer.
What others made is listed in THIRD-PARTY-NOTICES.txt. It isn't made, supported
or approved by Valve or by any headset's maker.

Source and news: https://github.com/7xnbt/OpenVRX
