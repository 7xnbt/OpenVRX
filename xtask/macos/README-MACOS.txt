OpenVRX {version} for macOS: a look at the app
===========================================

You can't play VR on a Mac with this, and that won't change soon: SteamVR left
macOS in 2020, and with it the drivers of the headsets and the games. This is
for people who want to look at the app or work on it.

What it can't do:

- find a headset, controllers, trackers or base stations
- show a picture in a headset, or the dashboard. VR View stays black
- run VR games
- install or update itself. A new version is a new package.

What works:

- the app with its windows, settings and themes
- the runtime with simulated devices, which move by themselves
- the command line, "openvrx ctl"

GitHub builds it and tries on a Mac there whether the runtime and the app start.
Nobody has used it for longer.


Open it the first time
----------------------

macOS {oldest} or newer, with an Apple or an Intel processor.

No known publisher has signed it, so macOS refuses to open it at first. If you
got it from the release page and want to go on: open it once, close the message,
then choose System Settings > Privacy & Security > Open Anyway.


Try it
------

Open OpenVRX. The runtime that it starts has a simulated headset with
controllers, a tracker and base stations.

For another headset close OpenVRX, open a terminal in this folder and start the
runtime yourself, here with an HTC Vive:

    ./OpenVRX.app/Contents/MacOS/openvrx daemon --simulate vive

Then open OpenVRX again, or ask in a second terminal:

    ./OpenVRX.app/Contents/MacOS/openvrx ctl devices
    ./OpenVRX.app/Contents/MacOS/openvrx ctl info
    ./OpenVRX.app/Contents/MacOS/openvrx ctl --help
    ./OpenVRX.app/Contents/MacOS/openvrx ctl stop

Other devices are generic, index, wmr, psvr2, quest, pico, pimax and varjo.


Remove it
---------

Close OpenVRX, then delete this folder and

    ~/Library/Application Support/OpenVRX       settings and logs


OpenVRX is free under the MIT or the Apache-2.0 licence, whichever you prefer.
What others made is listed in THIRD-PARTY-NOTICES.txt. It isn't made, supported
or approved by Valve or by any headset's maker.

Source, news and a place for what you find: https://github.com/7xnbt/OpenVRX
