# How OpenVRX works

OpenVRX is one program with several parts. `openvrx.exe` is the desktop app;
the same file is also the runtime (`openvrx daemon`), the dashboard
(`openvrx dashboard`), the command line (`openvrx ctl`) and the installer
(`openvrx setup`). Each part runs as a process of its own, so a problem in one
doesn't take the others with it.

- [From the headset to the panel](#from-the-headset-to-the-panel)
- [Drivers](#drivers)
- [Tracking](#tracking)
- [Games](#games)
- [The dashboard](#the-dashboard)
- [Updates](#updates)
- [The crates](#the-crates)
- [Tests](#tests)
- [Files and settings](#files-and-settings)

## From the headset to the panel

```
SteamVR's drivers ──► driver host ──► device registry ──► tracking ──► poses
                                            │                            │
                                            ├──► boundary                ▼
                                            └──► app, dashboard    games (OpenVR, OpenXR)
                                                                         │ images
        panel ◄── distortion ◄── reprojection ◄── overlays ◄── compositor
```

The compositor runs on the display's clock. Shortly before each refresh it
takes the game's image for this refresh, moves it to where the head will
be when the panel lights up, draws overlays and the boundary over it, and
corrects the lenses' distortion. A game that misses a refresh is shown again
from the new head position.

Each image is drawn for one refresh. The compositor watches how long the
game's processor and graphics card work take and plans the image one to four
refreshes ahead, as few as the game needs. An image that is ready too early
waits for its refresh, so that the next one doesn't find a gap. A frame-rate
limit is always a whole number of refreshes for each image. The plan doesn't
follow every frame: it goes further ahead as soon as images come too late, and
back only after the game has had time to spare for a while. That while gets
longer when going back was a mistake.

While a game loads and its image isn't shown, it doesn't have to wait for the
display. Many games load a little with every frame, so they may start the next
one at once, up to four times in each refresh, and never wait longer than one
refresh. Once a game draws steadily, it gets one frame for each refresh again.
Windows slows down programs whose window isn't in front; for a game that has
drawn in VR once, OpenVRX switches that off until the game's process ends,
unless the game or the user has decided about it
(`openvrx-client/src/power.rs`).

The picture reaches the panel in one of three ways, whichever the driver and
the graphics card allow: the headset as a monitor, Windows' own interface for
headsets, or NVIDIA's direct mode. Some drivers take the finished picture
themselves.

The environment variable `OPENVRX_NVIDIA_DIRECT=0` turns NVIDIA's direct mode
off, to find out whether a problem comes from there.

For the first three, the compositor's process takes the highest rank Windows
gives it on the graphics card, so that its pictures don't wait behind a game's.
Where a driver takes the picture, or it goes to a window, it keeps the second
highest: a driver may encode video in the same process, which can freeze at the
highest rank. How long the pictures take is measured all the time. When that is
more than fits into a refresh, each one is begun a refresh earlier and two are
under way at once, so that every refresh still has a new picture; the head
position is predicted that much further. As soon as it fits again, the
compositor goes back to starting as late as it can, with one picture under way:
if that is late, the next one is left out, so that the ones after it are on time
again. Refreshes that showed an old picture, and pictures that were shown at
another refresh than the one they were drawn for, are counted separately in the
log, by `openvrxctl` and on the performance page.

The colors chosen in the Video settings come last, in the program that shows
a finished image on the panel, in a driver's texture or in VR View. The images
themselves keep the colors they were drawn with.

VR View on the monitor gets its picture from the compositor too, drawn from the
same images. With **Combine eyes** both make one wide picture: an eye sees
farther to its own side than towards the nose, so the left eye's image is shown
whole and the right one's goes on beyond its edge. The eyes are apart, so what
is close is in another place for each of them. How close things are along that
edge is measured from the two images, in 32 rows and smoothed over time, and
the right one is shifted to match. Where something close and something far meet
in the same row, only one of them can fit exactly
(`openvrx-compositor/src/renderer/paint/joined.rs`).

## Drivers

`openvrx-drivers` loads SteamVR drivers unmodified and gives them the
interfaces they ask for: `IVRServerDriverHost_006`, `IVRDriverInput_005`,
`IVRProperties_001`, `IVRSettings_003` and older versions of them, among
others. An interface that OpenVRX doesn't have is refused with OpenVR's own
error and listed. Nothing answers with made-up values.

Which drivers run is decided by the hardware that is plugged in. While a driver
starts there is a note about it. A driver that crashed the process in two starts
in a row is left out, and so is one during three of whose starts OpenVRX ended
for no known reason. The crash report tells whose fault it was: that of the
driver whose code was running, or that brought the library it crashed in. "Try
again" in the app, or another version of the driver or of OpenVRX, gives it a
new chance.

## Tracking

Most drivers bring finished poses. `openvrx-tracking` turns them into what
games see, in four steps:

1. **Gate.** A sample is refused when it is stale, jumps too far or is an
   outlier. Refused samples never enter the filter.
2. **Fusion.** Kalman filters with a constant-velocity model, updated with the
   time that really passed.
3. **Prediction.** The pose is brought to the moment the panel lights up, with
   a limit on acceleration and a brake for changes of direction.
4. **Publication**, with the history that reprojection needs.

Those steps are for tracking that OpenVRX works out itself. The poses of a
driver are used exactly as it reports them, without a lock, unless the user
chooses a filter: for all devices, for a kind of them or for one. It smooths
only what a pose is away from where the driver's own velocity puts it, so
a fast hand isn't late. It can also hold a resting device still, take the
tremor out of slow moves, bridge short losses and leave out jumps
(`openvrx-tracking::reported`). The runtime compares every pose before and
after, and the Tracking page shows the jitter and the delay it measured. From
the settings for all devices the headset gets the lightest filter at most: a
delay on it moves everything one sees.

A headset that tracks itself and base stations each have a room of their own.
With a lighthouse device fixed to the headset, the runtime lines the two up
(the headset tracker). `openvrx-drivers` compares the poses of the two and moves
every pose of the `lighthouse` driver into the headset's room, before the steps
above. When one of the two isn't tracked, everything stays as it was lined up.

How the device is fixed is learnt from the same poses while the user moves, and
again and again after that. A headset that tracks itself drifts by centimetres
within half a minute, and its poses are for a slightly different moment than
those of the base stations. So the poses are cut into stretches of two seconds,
each with an alignment of its own, and the delay between the two systems is
worked out along with the mount. When the latest poses agree with one another
but not with the older ones, the device has slipped, and the older ones are
forgotten.

It is off by default, and does nothing while another driver does the same.

Each step is measured by six scenarios: standing still, steady motion, a sudden
step, changes of direction, a covered sensor, and swinging back and forth.
`openvrx ctl bench` runs them on your PC, and `cargo test -p openvrx-tracking`
fails if one gets worse than its limit.

`openvrx-lighthouse` can also work out poses from the sweeps of base stations
by itself. So far that is used with simulated hardware; a real Vive goes
through SteamVR's Lighthouse driver.

## Games

- **OpenVR.** `openvrx-openvr` is the library that Valve's `openvr_api.dll`
  loads. It answers old and new versions of the interfaces, from
  `IVRSystem_009` to `_026` and `IVRCompositor_009` to `_029`, with overlays,
  input with bindings, chaperone, settings, applications, render models and
  notifications.
- **OpenXR.** `openvrx-openxr` is an OpenXR 1.1 runtime with 36 extensions,
  for Direct3D 11 and 12, Vulkan and OpenGL. It hasn't been through the
  official conformance tests.

Images go from the game to the compositor in shared memory of the graphics
card and are never copied through the processor.

**One game at a time.** Starting a game closes the one that runs, unless the
user has switched that off. The old one is asked to quit; after 5 s its windows
are asked to close, as by Alt+F4; after 10 s more its process is ended. A
program that answers OpenVR's request to quit gets more time, 90 s at most,
and one that shows another window instead of closing gets 45 s for the user's
answer. A program that left VR when asked is only ended if Steam says that it is
a game and it asks nothing, or if it doesn't react any more, and not at all if
the user made it quit; 30 s after leaving VR it doesn't count as a running game
any more. When the user takes the new start back, the old
game is shown again if it still runs.
Started from the app, the dashboard or `openvrxctl`, a known game waits for the
old one to go, for up to 8 s; other programs start at once, and what they are
is remembered when they open their session. A game that still waits then doesn't
start any more, unless the other program is known to be a tool. A game that starts any other way
closes the old one at that moment. Overlays, tools, the new game's launcher
and a program that starts itself again are left alone
(`openvrx-sessions/src/manager/closing.rs`,
`bins/openvrxd/src/apps/switching.rs`).

**Act as SteamVR** puts OpenVRX in front of the list of OpenVR runtimes while
it runs, and puts back exactly what was there when it ends, also after a
crash. Making OpenVRX the OpenXR runtime needs administrator rights, so it has
a button of its own.

**Keep SteamVR from starting** holds SteamVR's four start programs open
without sharing them while the app is open or a VR program uses the runtime,
so Windows refuses to start them. Games count, and overlays that the user
opened; tools that draw nothing and overlays that start with the runtime
don't, as they stay for as long as it runs. No file changes, and Windows lets
go of them however OpenVRX ends. One that ran before OpenVRX stays, and the
user is asked. When SteamVR starts while nobody uses a runtime without the
app, that runtime ends, as both would want the headset.

Quitting the app hides its windows at once. The runtime then ends in the
background, by force after 22 s, and a watchdog ends the app's own process if
that hangs, so nothing without a window stays behind.

## The dashboard

The dashboard is an ordinary overlay program that talks to the runtime like
any other. Its panels are functions from a state to a picture and a list of
wishes, so tests can click on them without a headset. Themes are shared with
the desktop app.

**The desktop without the dashboard.** A desktop away from the dashboard can be used
while the dashboard is closed, also in a game. A ray that rests on it for a fifth of a second
makes it ready, and the trigger selects it; the buttons under it show up then.
The game must not notice, so the dashboard tells the runtime which buttons of
which controller it takes (`AppRequest::TakeInputs`), and the libraries in the
game report those as released (`openvrx-client/src/inputs.rs`). The poses go on.
A button is taken and given back only while nobody holds it, so no press is cut
in two. When the dashboard ends, everything goes back to the game
(`openvrx-dashboard/src/direct.rs`, `taking.rs`,
`openvrx-sessions/src/manager/taken.rs`).

To see every page without VR:

```console
cargo run -p openvrx-dashboard --example pictures -- <folder>
```

## Updates

Shortly after its start, and then twice a day, the app asks GitHub for the
newest release (`openvrx-update`). The question says no more than that OpenVRX
asks, and it can be switched off. Only a newer version that is finished and has
an installer counts.

Nothing is downloaded before the user clicks on Update. The installer goes into
the folder `updates` and has to match the size and the SHA-256 that the release
states; without them it isn't installed. A firmware update, a room setup and a
pairing come to their end first; a room setup that the user has left counts for
the ten minutes in which they can go on with it. Then the installer starts in
its update mode. OpenVRX closes as soon as the installer has written the first
line into its log; if that doesn't come, or the installer ends, OpenVRX stays
open and says so.

The installer is the same program. It gives the old file a second name and puts
a copy of itself in its place in one step, so there is a whole program at that
place all the time. The old file stays beside it until the new version has drawn
its first pictures and said so. If it doesn't, the old one is put back and
started, and the user reads why. If the runtime was running, it runs again with
the new version, whatever the settings say about starting it.

An installer lies among downloads, so libraries with the names of Windows' own
may lie beside it. The program looks for the libraries it needs at its start
only in System32 (a linker flag, see `bins/openvrx/build.rs`), and as an
installer for all others, too. The runtime still loads drivers from their
folders.

`OPENVRX_UPDATE_ADDRESS` names another address to ask, for trying this out. Only
addresses on the same PC are used.

## The crates

Only `openvrx-core` is used by all others, and it depends on none of them.

| crate | what it is for |
|---|---|
| `openvrx-core` | shared types, device registry, event bus, clock |
| `openvrx-config` | settings, profiles per game, import from SteamVR |
| `openvrx-ipc` | the protocol between the parts |
| `openvrx-drivers` | runs SteamVR's drivers |
| `openvrx-hardware` | which headsets are plugged in, and what they are missing |
| `openvrx-base-stations` | base stations over Bluetooth: on, off, standby |
| `openvrx-tracking` | gate, fusion, prediction, lining up two rooms, benchmarks |
| `openvrx-lighthouse` | poses from the sweeps of base stations |
| `openvrx-room-setup` | play area, floor, drawing and checking the boundary |
| `openvrx-steamvr-import` | reads the play areas and controller bindings of SteamVR; never writes its files |
| `openvrx-input` | action manifests and bindings |
| `openvrx-audio` | the headset as Windows' sound device, mirrored sound, the dashboard's own sounds |
| `openvrx-compositor` | the picture in the headset |
| `openvrx-vulkan` | everything that calls Vulkan, for Linux |
| `openvrx-sessions` | programs in VR: images, overlays, events, limits |
| `openvrx-client` | the other end of that, inside the game |
| `openvrx-openvr` | the library that OpenVR games load |
| `openvrx-openxr` | the library that OpenXR games load |
| `openvrx-apps` | finds VR applications and starts them |
| `openvrx-compat` | standing in for SteamVR, and stepping back |
| `openvrx-update` | looks for a newer version, downloads it and hands over to it |
| `openvrx-dashboard` | the dashboard in the headset |
| `openvrx-ui` | the desktop app |
| `openvrx-brand` | logo, themes, colors and shared widgets |
| `openvrx-assets` | finds the icons and models of SteamVR and drivers |
| `openvrx-diagnostics` | frame timing and support reports |
| `openvrx-sim` | headsets, controllers and base stations that aren't there |

`bins/` has the programs, and `xtask/` the build of what people download
(`cargo dist`): the single file for Windows, and the package for Linux. On GitHub
`.github/workflows/release.yml` builds both into a draft of a release. The one for
Linux has the same parts, and none of them has been tried with a real headset or a real graphics card there.
How games find OpenVRX on Linux, also with Proton, and how the parts work together there, is in
[linux.md](linux.md).

## Tests

```console
cargo build -p openvrx-drivers --example test_driver
cargo build -p openvrx-apps --example launched
cargo test --workspace --lib --bins --tests --features openvrx-compositor/renderer,openvrx-compositor/testing
```

The first two lines build a driver and a program that tests start. The
compositor's tests need a graphics card with Direct3D 11, and one of them
opens a window for a second. Tests that draw on the graphics card can fail
when many run at once; run those alone before you look for a bug.

`openvrx daemon --simulate <product>` runs everything with hardware that isn't
there. Products are, for example, `index`, `vive`, `wmr` and `psvr2`; a wrong
name lists them all.

## Files and settings

Everything of yours is in `%LOCALAPPDATA%\OpenVRX`, on Linux in
`~/.local/state/openvrx`:

| file | what is in it |
|---|---|
| `openvrx.toml` | settings of the runtime, profiles per game |
| `ui.toml` | looks, windows |
| `room-setup.toml` | play areas, one per tracking space, with a backup |
| `themes\` | your themes |
| `updates\` | when GitHub was asked last, and the installer of a newer version |
| `logs\` | logs; they contain your PC's name and your devices' serial numbers |

### Device icons and models

They belong to Valve and the headsets' makers, and none is in this repository
or in released files. OpenVRX reads them from the SteamVR and drivers on the
PC. `openvrx ctl pack` can put yours into one file, and `cargo dist --art
<pack>` into a program of your own. Don't share either.
