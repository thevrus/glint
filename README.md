<p align="center">
  <img src="docs/icon.png" width="128" height="128" alt="">
</p>

<h1 align="center">Glint</h1>

<p align="center">
  A small Mac app for Logitech Litra Beam LX, Litra Beam and Litra Glow.<br>
  USB or Bluetooth, straight from the menu bar. No G HUB.
</p>

<p align="center">
  <a href="https://github.com/thevrus/glint/releases/latest/download/Glint.dmg"><b>Download for Mac</b></a> ·
  <a href="https://thevrus.github.io/glint/">Website</a> ·
  <a href="#install">Homebrew</a> ·
  <a href="#command-line">CLI</a> ·
  <a href="#links">Links</a>
</p>

<p align="center">
  <img src="docs/simple-light.png" width="270" alt="Simple view: a switch between the front and back light, one big brightness slider and a row of colour temperatures">
  <img src="docs/back-light.png" width="270" alt="Back light tab: a colour for each of the seven zones, or Match Screen and animated effects from the menu">
  <img src="docs/auto-dark.png" width="270" alt="Auto tab: the light follows the time of day">
</p>

## Why

To control a Litra Beam LX from a computer, Logitech gives you G HUB: a large app with background services and an account prompt, for a desk light.

I wanted to turn the light on before a call, pick a colour for the back, and have it warm up in the evening. The light speaks the same HID++ protocol as Logitech mice, so this app sends those few commands itself.

## Features

- **One slider when that's all you need.** The simple view is a big brightness slider and a row of colours, with a switch between the front and back light and one button that turns everything off. The detailed view adds everything else.
- **Front light.** Power, brightness from 30 to 400 lm, temperature from 2700 to 6500 K.
- **Back light.** Power, brightness, and a colour for each of the 7 zones.
- **Match Screen.** The back light follows the colours on your display, fading slowly enough that it never pulls your eye.
- **Effects.** Rainbow, Aurora, Ocean, Ember and Breathe animate the back light.
- **Adaptive.** Cool and bright by day, warm and dim at night, switching at the two times you pick.
- **Presets.** Six built in, plus your own.
- **Turn on with the camera.** Switch it on in Settings and the light comes on when Zoom, Google Meet, Teams, FaceTime or any other app opens a camera, then goes back to how it was when the call ends. No camera permission needed: Glint never sees a frame.
- **Video Call look.** On a call, the light eases into your Video Call preset over a second, so the camera's exposure follows instead of jumping.
- **On-air wall.** Optionally, the back light turns red while a camera is on, so anyone walking in can see you're on a call.
- **Off when the display sleeps.** An option in Settings: the lights switch off when the display sleeps and come back on when it wakes, unless you changed them meanwhile.
- **Menu bar.** Click the icon for a panel: tap a light to toggle it, drag across it to dim, pick a colour temperature or preset, and turn Adaptive on or off. Right-click for the full menu.
- **Keyboard shortcuts.** Record keys in Settings for on or off, brighter and dimmer; they work from any app. None is set until you pick one, and no Accessibility permission is needed.
- **Links.** `glint://` links for Raycast, Alfred, Stream Deck and Shortcuts. See [Links](#links).
- **CLI.** A `glint` command for scripts and shortcuts, inside the app and kept up to date with it. It works while the app is open.

It reconnects on its own after sleep or a dropped Bluetooth link. The only network request it makes is a daily check for a new version on GitHub, which you can turn off in the menu bar.

## Install

1. Download **[Glint.dmg](https://github.com/thevrus/glint/releases/latest/download/Glint.dmg)**.
2. Open it and drag Glint onto the Applications folder.
3. Open Glint from Applications. The first time, macOS says it could not verify the app, because Glint is not registered with Apple yet. Click **Done**, open **System Settings > Privacy & Security**, scroll down to the line about Glint and click **Open Anyway**. You only do this once.

If you use [Homebrew](https://brew.sh), this does all three steps, with no warning to click through:

```sh
brew tap thevrus/glint https://github.com/thevrus/glint
brew trust thevrus/glint
brew install --cask glint
```

Needs macOS 14 or later, on Apple silicon or Intel. Glint updates itself: when a new version is out, a window shows what changed, with **Install and Restart**, **Later** and **Skip This Version**. The menu bar menu offers the same install. Until the app is registered with Apple, macOS asks for Screen Recording permission again after each update if you use Match Screen.

Then connect the light by USB, or pair it in System Settings > Bluetooth, quit G HUB if it is running, and open the app.

## Command line

The `glint` command ships inside the app. Homebrew puts it on your path; with the DMG, link it once:

```sh
sudo ln -sf /Applications/Glint.app/Contents/MacOS/glint /usr/local/bin/glint
```

From a checkout, `cargo install --path core` builds it instead.

```sh
glint                      # current state
glint on
glint off
glint toggle               # flip the front light
glint brightness 250       # lumens, 30 to 400
glint brightness 60%       # percent of that range
glint brightness +50       # relative, lumens (-50 to dim)
glint brightness -10%      # relative, percentage points of the range
glint temp 4400            # kelvin, 2700 to 6500, rounded to steps of 100
glint temp +300            # relative, kelvin (-300 to warm)
glint back-on
glint back-off
glint back-toggle          # flip the back light
glint back-brightness 70   # percent, 1 to 100
glint back-brightness +10  # relative, percentage points (-10 to dim)
glint --all toggle         # every light, all set to the opposite of the first
glint back-color ff5a3c    # all zones
glint back-color ff5a3c 3  # zone 3 only, 1 to 7 from the left
glint back-zones ff0000 ff8000 ffff00 00ff00 00ffff 0000ff ff00ff   # all seven at once
glint devices              # list connected lights
```

## Links

While Glint is running, `glint://` links do the same as the command, which suits Raycast, Alfred, Stream Deck and Shortcuts' **Open URLs**. The window and menu bar follow at once.

```text
glint://on    glint://off    glint://toggle
glint://back-on    glint://back-off    glint://back-toggle
glint://brightness/250    glint://brightness/60%25    glint://brightness/+50    glint://brightness/-10%25
glint://temp/4400    glint://temp/+300
glint://back-brightness/70    glint://back-brightness/+10
glint://preset/call    glint://preset/Video%20Call      # a preset's name or id
glint://show                                             # open the window
```

`%25` is how a link writes a percent sign, and `%20` a space. Links only change the lights, never settings, since any web page can ask your browser to open one.

## Supported lights

| Light | Connection | Status |
| --- | --- | --- |
| Litra Beam LX | Bluetooth, USB | Developed and tested on this |
| Litra Beam | USB, Bluetooth | Recognised, untested |
| Litra Glow | USB | Recognised, untested |

macOS only for now. The code is Tauri and hidapi, so Windows and Linux may build, but nobody has tried.

## Troubleshooting

**"Light not connected".** Check the light is on and paired, and that G HUB is closed. Over Bluetooth, switching the light off and on usually brings it back.

**Brightness or colour jumps back.** Adaptive is on. Turn it off in the Auto tab or from the menu bar.

**The light changes when a call starts.** That is Turn on with camera with the Video Call look. Change the look by updating the Video Call preset, or switch it off in Settings > Camera.

<details>
<summary><b>Development</b></summary>

Needs [Rust](https://rustup.rs), [Node.js](https://nodejs.org) 20+ and the Xcode Command Line Tools (`xcode-select --install`).

```sh
cd app
npm install
npm run tauri dev
```

To release, set `version` in `app/src-tauri/Cargo.toml` and `app/package.json`, commit, then push a matching annotated tag (`git tag -a v0.2.0 -m "..." && git push origin main v0.2.0`). The tag message becomes the release notes shown in the update window. The release workflow builds the universal DMG, publishes the signed update, and bumps `Casks/glint.rb`.

| Path | What |
| --- | --- |
| `core/` | `glint-core`: the protocol library and the `glint` CLI. Its only dependency is `hidapi`. |
| `app/src-tauri/` | Tauri backend: device thread, presets, adaptive mode, Match Screen, camera and display-sleep handling, menu bar. |
| `app/src/` | Frontend in plain TypeScript, no framework. |
| `litra.swift` | The original single-file IOKit prototype, kept for reference. |

Settings and presets live in `~/Library/Application Support/dev.glint.desktop/config.json`.

</details>

<details>
<summary><b>Protocol notes</b></summary>

- Commands are HID++ 2.0 long reports (report ID `0x11`, 20 bytes) on the vendor usage page `0xff43`.
- Feature indexes differ between USB and Bluetooth firmware, so they are looked up at connect time through `IRoot.GetFeature`. Illumination is feature `0x1990`; back light power and brightness is `0x8040`.
- A back colour report carries up to four zones (zone, r, g, b, with `0xff` marking an unused slot), and nothing shows until the commit, so all seven zones change together in three reports.
- The front light only accepts temperatures in whole hundreds of kelvin; anything between is answered with error `0x02`.
- The feature ID for back zone colours hasn't been identified. The code uses the fixed index `0x0c` documented by [litra-rs](https://github.com/timrogers/litra-rs), which works on the Beam LX.

</details>

## Disclaimer

An independent project, not affiliated with or endorsed by Logitech. Litra and G HUB are trademarks of Logitech.
