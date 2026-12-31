<p align="center">
  <img src="assets/nodoff.png" width="96" alt="">
</p>

<h1 align="center">Nodoff</h1>

<p align="center">Your PC nods off when you walk away.</p>

<h2 align="center">Uses under 1 MB of RAM while idle</h2>

<p align="center">The camera stays off until you stop typing, and no picture is ever saved. (<a href="#how-light-it-is">measurements</a>)</p>

Nodoff is a small Windows tray app. When you stop touching the keyboard and mouse, it takes a quick look through your camera. If you are there, nothing happens. If nobody is, it warns you for a few seconds and then puts the PC to sleep.

<p align="center">
  <img src="docs/warning.png" width="100%" alt="The warning: Sleeping soon, 9 seconds left, move the mouse to stay">
</p>
<p align="center">
  <img src="docs/panel.png" width="100%" alt="The panel that opens from the tray icon">
</p>

## Install

Download `Nodoff-Setup-x.y.z.exe` from [Releases](../../releases) and run it. It installs for your user only and needs no administrator rights.

The installer is not code-signed, so Windows SmartScreen may say it "protected your PC". Choose **More info**, then **Run anyway**. Some antivirus programs also ask before a new program may use the camera; Nodoff's camera program is `nodoff-camera.exe`.

On the first start a short setup opens: pick your camera (with a live view, so you can see it found you), set the timing, and see where the icon lives.

After that, look for the viewfinder icon by the clock (it may be under the **^** arrow). Click it for the panel, or right-click for the menu.

The panel shows what Nodoff is doing, the three everyday settings (**Check when idle for**, **Warning countdown** and **If you walk away**), and buttons to pause (30 minutes, 1 hour, 2 hours or until restart), check at once or quit. Quit asks for a second press.

## What you need

- Windows 11, 64-bit. Windows 10 (1809 or later) should work but has not been tested yet
- A camera: an ordinary webcam or an infrared (Windows Hello) camera

## How it works

1. While you are using the PC, the camera stays off.
2. After 30 seconds without input, it looks for a face.
3. If it finds none, a warning appears and it keeps looking. Pressing a key, moving the mouse or coming back into view cancels it.
4. If the countdown ends and there is still nobody, the PC sleeps.

It checks less often while a video keeps the screen on. While it can see you, it holds back Windows' own screen-off and sleep timers, so sitting still to read doesn't put the PC to sleep. With the lid closed it carries on only with an ordinary webcam plugged in from outside, and otherwise pauses and says so in the panel.

With several displays, dimming covers them all. With a camera built into the laptop, the popup shows on the laptop's screen and the others say to look there. With a plug-in camera it shows on the main one. **Show on external displays** behind the gear can keep the other displays out of ordinary checks, so that they show and dim only for the warning. By default the popup appears only for the warning, and when you press **Check now**.

## How light it is

Measured on one Windows 11 laptop.

**Idle in the tray**, which is nearly all of the time:

| Measure | While idle |
|---|---|
| Memory, as Task Manager shows it | **0.2 to 0.7 MB** |
| Processor | under 0.2 % of one core |
| Camera | **off** |

**During a check**, which only happens once you have stopped typing and moving the mouse, Nodoff briefly starts a separate program for the camera, and another for the popup or warning. Each exits as soon as it is done and gives its memory straight back.

<details>
<summary>Other measures, and the short peaks step by step</summary>

While idle, counting pages shared with other programs, it is under 3 MB, with about 4 MB committed.

| Step | Memory at its peak | Processor time | Runs for |
|---|---|---|---|
| Looking for you (camera) | about 18 MB | about 0.2 s | 1.1 s |
| The popup, if it is on | about 5 MB | about 0.2 s | 2.5 s |
| 10 s warning countdown | about 6 MB (10 MB with a second screen), plus 19 MB while the camera scans | about 12 % of one core (30 % with a second screen), plus 8 % for the camera | 10 s |

</details>

## Settings

The gear on the panel, or **Settings** in the tray menu, opens them all:

- **If you walk away:** sleep, hibernate, lock, or turn the screen off. Only what your PC can do is offered.
- **Camera** and **sitting distance**.
- **Show the popup** and **Dim the screen**, with their own choices while a video plays.
- **On battery:** optionally use different timing, popup, dimming and action while unplugged. They start as copies of your everyday ones.
- **Sound with 5 seconds left** (off by default): three soft falling notes before the PC sleeps.
- **Show on external displays:** **Every check** (the default), or **Warning only** to leave external displays alone until the warning. It covers both the message and the dimming, which still follows **Dim the screen**.
- **Pause while gaming** (on by default): no checks while the window in front is a game. That means one Windows has recognised as a game, one in a Steam, Epic or Xbox game folder, or anything in exclusive full screen. Full screen video normally does not count. If you walk away and leave a game in front, the PC stays awake.
- **Check for updates daily** (on by default): a notification when there is a newer release, and an **Update** button in the panel. Nothing is downloaded or installed until you press it. The installer is checked against the checksum GitHub publishes for it.
- **Check for updates now:** asks at once, and shows when it last checked. A newer release can be installed from the same button.
- **Start with Windows**, the camera test, and running setup again.

## Cameras

Nodoff uses the infrared camera if there is one and the webcam if not. You can pick a particular one in setup or behind the gear. **Test the camera** shows what the camera sees and whether it counts you.

| | Infrared | Webcam |
|---|---|---|
| Works in the dark | Yes | No |
| Camera light comes on at each check | Depends on the PC | Yes, on most |

A covered camera of either kind, a webcam in a dark room and a still "camera off" picture give Nodoff nothing to judge by. It does not guess: it leaves the PC awake, and Windows' own sleep timer still applies. It counts a picture only if it changes from frame to frame and has sharp edges in it, so a camera facing a completely plain wall is treated the same way.

## Accessibility

The panel and windows work from the keyboard: Tab or the arrows to move, Left and Right to change a value, Enter to press, Esc to close. They use your high contrast colours and grow with Windows' text size. A screen reader is told the control you are on and the warning; this has not been tried with a real screen reader, and there is no full tree of controls for it to explore.

## Privacy

- Camera frames are held in memory for the length of a check and are never saved or sent anywhere.
- Once a day Nodoff asks GitHub whether there is a newer release. The request carries nothing about you beyond what any web request shows, such as your IP address, and the program's name and version. Turn **Check for updates daily** off behind the gear and it makes no network connections unless you press **Check for updates now**.
- A log in `%LOCALAPPDATA%\Nodoff` records when checks ran and what they found, as text. It starts over once it reaches about 200 KB.

## Good to know

- **It errs towards staying awake.** If the camera is busy in another app, blocked or failing, it does not sleep the PC.
- **A face has to be visible.** If you look far away or sit too far back, you get the warning.
- **Game controllers do not count as input.** Pause while gaming covers that for the games it recognises; in any other, a check can run while you play with a controller.
- **Both kinds of sleep are handled.** On Modern Standby PCs Nodoff turns the screen off, which leads into sleep; on others it asks Windows to sleep. The second way has had no testing on real hardware yet. A PC with sleep switched off only has its screen turned off.

## Uninstall

Use **Settings > Apps > Installed apps**. This also removes the settings and logs.

## Build it yourself

You need [Rust](https://rustup.rs) with the MSVC toolchain, the Visual Studio C++ Build Tools with the Windows SDK, and [Inno Setup 6](https://jrsoftware.org/isinfo.php) for the installer.

```powershell
powershell -ExecutionPolicy Bypass -File build.ps1
```

The installer lands in `release\`. `cargo test` runs the tests, and `nodoff.exe --dry-run` runs the app without ever sleeping the PC.

| File | What it does |
|---|---|
| `src/main.rs` | The tray program and the loop that decides when to sleep |
| `src/bin/nodoff-camera.rs` | One camera check, then exit |
| `src/bin/nodoff-panel/` | The panel, the settings and setup windows, and the warning |
| `src/bin/nodoff-camera-test.rs` | The camera test window |
| `src/bin/nodoff-update.rs` | Looks for a newer release and installs it, then exits |

The camera and the windows run in their own short-lived processes, so while it waits only the small tray program is running. [DOCUMENTATION.md](DOCUMENTATION.md) goes through every file and how they fit together.

## License

Copyright (C) 2026 Dan1el0sky

Nodoff is free software under the [GNU General Public License, version 3](LICENSE). You may use, change and share it. If you share it or a changed version, keep the copyright notices, say what you changed, and release the source under the same license. It comes with no warranty.
