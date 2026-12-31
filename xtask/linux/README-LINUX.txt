OpenVRX {version} for Linux: a preview
==================================

You can't play VR with this yet. It is for people who want to look at the app,
try the runtime with made-up devices, or help with the Linux version. To play,
stay with SteamVR or Monado.

What it can't do yet:

- show a picture in a headset
- see which headsets are connected
- run VR games: the libraries that games load for OpenVR and OpenXR don't
  exist for Linux yet
- show the dashboard
- turn base stations on and off
- install or update itself. A new version is a new package.

What works:

- the app with its windows and settings
- the runtime with simulated devices, which move by themselves
- the list of the games in your Steam library. It has been tried with a made-up
  library only.
- the command line, "openvrx ctl"

All of this has been tried on one PC only, in Linux under Windows (WSL), and
never with a real headset.


Try it
------

Unpack the package, open a terminal in its folder and start the runtime with a
simulated HTC Vive:

    ./openvrx daemon --simulate vive

Then in a second terminal:

    ./openvrx               the app
    ./openvrx ctl devices   the simulated headset, its controllers and the rest
    ./openvrx ctl info      what runs, and what doesn't work
    ./openvrx ctl --help    all commands
    ./openvrx ctl stop      end the runtime

Other devices are generic, index, wmr, psvr2, quest, pico, pimax and varjo.
Closing the app ends the runtime too. If no runtime runs, the app starts one
for real hardware, and that one has no devices.


If you have SteamVR
-------------------

- While OpenVRX is open it closes a SteamVR that starts. Close OpenVRX before
  you play, or turn that off in its settings under Startup / Shutdown.
- Leave "Act as SteamVR" off. Games would look for OpenVRX and not find what
  they need.
- OpenVRX makes its own copy of SteamVR's drivers and tries to start them. That
  has never been tried with the real SteamVR for Linux.


What it needs
-------------

A PC with a 64-bit Intel or AMD processor (x86_64), glibc {glibc} or newer
("ldd --version" says which one you have), and these libraries, which nearly
every desktop has:

- always, also for the runtime and the command line: libasound.so.2 (ALSA) and
  libgcc_s.so.1
- for the app: OpenGL 3.1, and for windows through X11 or XWayland libGL.so.1,
  libX11.so.6, libX11-xcb.so.1, libXcursor.so.1, libXi.so.6,
  libxkbcommon.so.0 and libxkbcommon-x11.so.0
- for the app on a desktop with Wayland only: libEGL.so.1,
  libwayland-client.so.0, libwayland-egl.so.1 and libxkbcommon.so.0. Menus and
  messages may turn up in odd places there.

Some things are left to programs of the desktop, and are missing without them:
fc-list and fc-match (fonts), xdg-open (opening folders), the desktop's portal,
kdialog or zenity (choosing files), pactl (sound devices), pw-play, paplay or
aplay (sounds).


In the menu of your desktop
---------------------------

It isn't needed. In the folder of this file:

    mkdir -p ~/.local/share/applications ~/.local/share/icons/hicolor/256x256/apps
    cp openvrx.png ~/.local/share/icons/hicolor/256x256/apps/
    sed "s|^Exec=.*|Exec=\"$PWD/openvrx\"|" openvrx.desktop > ~/.local/share/applications/openvrx.desktop

Do it again when you move the folder.


Remove it
---------

Close OpenVRX and delete this folder, and if they are there:

    ~/.local/state/openvrx                                  settings and logs
    ~/.local/share/applications/openvrx.desktop             the entry in the menu
    ~/.local/share/icons/hicolor/256x256/apps/openvrx.png   its icon
    ~/.config/autostart/openvrx.desktop                     launch at login


OpenVRX is free under the MIT or the Apache-2.0 licence, whichever you prefer.
What others made is listed in THIRD-PARTY-NOTICES.txt. It isn't made, supported
or approved by Valve or by any headset's maker.

Source, news and a place for what you find: https://github.com/7xnbt/OpenVRX
