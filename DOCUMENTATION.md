# Nodoff: developer documentation

Start here when picking the project up, then read the sections your task needs. It says what the app does, how its parts fit together, what each file holds, how to build, test and release it, and the rules to work by.

`README.md` is for users. This file is for whoever changes the code.

## 1. What it is

Nodoff is a Windows tray app, written in Rust, that sleeps the PC when the camera sees nobody in front of it. When keyboard and mouse have been idle for a while, it looks for a face. If there is none, it shows a warning with a countdown while it keeps looking. Any input, or a face, cancels. Otherwise it sleeps, hibernates, locks or turns the screen off.

- Repository: `Dan1el0sky/Nodoff`, license GPL-3.0-only.
- Targets 64-bit Windows 11. Windows 10 1809 or later should work but is untested.

## 2. Rules to work by

These are the owner's standing wishes. `CLAUDE.md` repeats the essential ones, so change both together.

1. **Stay very light.** Idle memory under 1 MB is the headline feature. Anything heavy (camera, windows, network) goes in a separate short-lived program that exits when done, so its memory is freed at once. This goes for the UI too.
2. **Never save, open or look at a camera picture.** Frames stay in memory. Logs hold numbers only. Do not add code that writes an image, and do not open captured images while debugging.
3. **Commit often.** After each finished piece of work, commit to the local git with a descriptive message. Work on a clearly named branch (`feature/...`, `fix/...`, `release/x.y.z`).
4. **Authorship.** The repository owner is the commit author, with their GitHub noreply address (`<id>+<username>@users.noreply.github.com`), never a personal one. Check `git config user.email` before committing: if it differs, as it can in a cloud session, pass `--author` with the name and address from the owner's earlier commits. Add a `Co-Authored-By: Claude <model name> <noreply@anthropic.com>` trailer.
5. **Finished code gets a pull request; merging waits for the owner.** When the code is finished, push its branch and open a pull request into `main`: the tests run there. Both ways of publishing are automatic (section 9): every push to a branch with a pull request into `main` puts a public development build on GitHub, and a new version that reaches `main` is released to users. Merge or push to `main` only when the owner says so.
6. **Nothing private in anything published:** no real names, email addresses, machine names, local paths or lists of installed programs.
7. **Do not quit, reinstall or reconfigure the copy installed on the development PC** without asking. Test with a separate copy (section 8).
8. **Read only what is needed** for the change or the question: the files and information it takes, not the whole project.

## 3. The programs

| Program | Lifetime | Job |
|---|---|---|
| `nodoff.exe` | Always running | Tray icon and the loop that decides when to sleep |
| `nodoff-camera.exe` | About a second per look | One camera check: face, nobody or cannot tell |
| `nodoff-panel.exe` | While something is on screen | The tray panel, the island (popup and warning), settings and first-run setup |
| `nodoff-camera-test.exe` | While its window is open | Live view showing what the camera sees and whether it counts |
| `nodoff-update.exe` | Seconds, once a day | Asks GitHub for a newer release and installs it |

### How they talk

- **Shared memory** `Local\NodoffState` holds one `State` struct (`src/shared.rs`). `nodoff.exe` writes it, the panel reads it.
- **Window message** `WM_FROM_PANEL` (`WM_APP + 1`) carries commands from the panel back to the tray program: `CMD_CHECK`, `CMD_PAUSE`, `CMD_QUIT`, `CMD_AUTOSTART`, `CMD_TEST`, `CMD_OPEN`, `CMD_UPDATE`, `CMD_CHECK_UPDATE`, and `CMD_SET + setting index` to change a setting. `CMD_PAUSE` takes a length in minutes, `PAUSE_FOREVER` (until resumed or restarted), or 0: resume if paused, else an hour. The pauses on offer are `PAUSES` in `shared.rs`.
- **Exit codes and stdout** carry the camera helper's answers (section 5).
- **One copy at a time:** mutex `Local\Nodoff`. Starting a second copy opens the settings of the first.
- **Window classes:** `NodoffApp`, `NodoffPanel`, `NodoffSettings`, `NodoffSetup`, `NodoffCameraTest`, `NodoffDim`. The test build (section 8) has `NodoffTest...` names instead.

### Command lines

```
nodoff.exe                      normal start
nodoff.exe --quit               ends the running copy and waits for it (the installer uses this)
nodoff.exe --dry-run            does everything except put the PC to sleep
nodoff.exe --dry-run --cycle    runs one whole round at once
          ... --ignore-input    a key press does not end that round

nodoff-panel.exe [--island | --settings | --setup]    no flag: the tray panel

nodoff-camera.exe <watch ms> <ms between frames> [smallest face] [detail needed]
                  [--ir|--webcam] [--name <camera>] [--external] [--show]
nodoff-camera.exe --list        one line per camera, opens none
nodoff-camera.exe --probe       exit 10 if a camera is plugged in from outside, 11 if not

nodoff-update.exe --check       prints a newer version number, or nothing; a development
                                build adds the build number for a pull request build
nodoff-update.exe --install     downloads that installer, verifies it and runs it
```

## 4. The decision loop (`src/main.rs`)

`watch_over()` wakes once a second on its own thread. In order, it:

1. Treats a gap of over 10 s as the PC having slept, and starts a fresh interval.
2. Publishes whether the PC is on battery, trims memory, and looks after updates.
3. After a device change with the lid closed, probes for a plugged-in camera.
4. Runs `single_look()` if "Check now" was asked for. It reports and never sleeps, and its popup shows even where checks are otherwise silent (`State.asked`).
5. Does nothing while the camera test or setup window is open, the lid blocks checks, the screen is off, the PC is locked after having acted, checks are paused, or a game is in front.
6. If the last look saw someone, calls `power::stay_awake()` every 30 s (`STAY_EVERY_MS`), so Windows' own timers do not turn the screen off on a person sitting still.
7. When both the idle time and the time since the last check are long enough, runs `cycle()`. While a video keeps the screen on, the longer `video` interval applies.

`cycle()`:

1. First look, 2.5 s (`FIRST_LOOK_MS`). A face ends it. "Cannot tell" ends it too.
2. Nobody: shows the warning and keeps scanning until the countdown ends. Each scan lasts between `SHORTEST_SCAN_MS` (1.5 s) and `LONGEST_SCAN_MS` (9.5 s).
3. Only a clear "nobody" reaches `act()`. A face, input, a camera error or a lid movement cancels.
4. `act()` sleeps, hibernates, locks or turns the screen off. With `--dry-run` it only logs `WOULD BE ... NOW`.

**The safety principle:** when in doubt, stay awake. Every failure, stuck helper or unreadable picture counts as "cannot tell", never as "nobody".

The camera is not used if Windows' privacy records show another program using it. A helper that runs for over 25 s is killed. When a look comes to nothing, `State.why` says whether it was too dark or the camera was in use, and the panel, popup and tooltip say the same (`unavailable_words`).

## 5. How a camera check decides (`src/bin/nodoff-camera.rs`)

**Which camera:** the one picked in settings, otherwise infrared, otherwise an ordinary webcam. Virtual cameras (OBS and the like) are used only if picked by name. With `--external` (lid closed), only an ordinary webcam from outside the PC is used.

**A face counts** if it is at least the smallest height for the chosen sitting distance (`SMALLEST`: 80, 55, 40) and at most half of it is cut off at the left or right (`ENOUGH`). Cut off at the top or bottom, its width is used to judge distance.

**A picture counts towards "nobody"** only if all of these hold:

- it differs from the previous one, so a still "camera off" image counts once;
- it has fine detail: `detail()` is at least `DETAIL_NEEDED` (5 per thousand, in `src/shared.rs`). Anything covering the lens is out of focus and has next to none;
- for a webcam, it is not too dark (`DIMMEST` 35) or too flat (`FLATTEST` 12).

"Nobody" needs at least `PICTURES` (3) such pictures, and no more than two unreadable ones for each. See `without_a_face()`. Faces are searched for in every new picture that is not entirely black, readable or not.

Infrared cameras light every other frame; unlit frames are skipped.

| Exit code | Meaning |
|---|---|
| 10 | Face |
| 11 | Nobody |
| 12 | Too dark or covered to tell |
| anything else | Could not check |

While running it prints `USING inside` or `USING outside`, then `SAW far`, `SAW partial` or `SAW nothing` as that changes, and last one result line with the numbers, which lands in the log. With `--show` it also pipes each frame to whoever started it (`IMG ...` header plus grey pixels), for the live view. A live view may run for 10 minutes before it has to be started again, so the picture does not freeze every few seconds, and it exits at once if nobody reads it any more.

**Antivirus programs may ask again whenever `nodoff-camera.exe` changes.** Keep it small and stable. Thresholds that might need tuning are passed in by the callers for that reason.

## 6. What each file holds

### Top level

| File | Contents |
|---|---|
| `README.md` | For users: what it does, install, memory figures, settings, privacy, file table |
| `DOCUMENTATION.md` | This file |
| `CLAUDE.md` | The essential rules, loaded by Claude Code at the start of a session |
| `LICENSE` | GPL-3.0 |
| `Cargo.toml` | Package, **the version number**, Windows API features, small-size release profile, the `preview` and `harness` features |
| `Cargo.lock` | Locked dependency versions |
| `build.rs` | Puts the icon and version details into the programs |
| `build.ps1` | Release build with local paths removed from the binaries, then the installer |
| `.cargo/config.toml` | Builds the C runtime in, so no redistributable is needed |
| `.gitignore` | Keeps build output, logs and settings out of git |
| `.github/workflows/build.yml` | On GitHub: all tests, the installer and the installer test, on 10 machines at once. Used by the two below |
| `.github/workflows/pull-request.yml` | On GitHub: a development build for each pull request, published to `dev-builds` |
| `.github/workflows/release.yml` | On GitHub: releases a new version that reaches `main` |
| `.github/workflows/save-times.yml` | On GitHub: saves how long the tests took. Used after the tests by the two above |
| `.github/workflows/claude.yml` | On GitHub: answers `@claude` in issues and pull requests with the latest Sonnet. `[low]`, `[medium]`, `[high]`, `[xhigh]` or `[max]` in the message sets the effort; without one it is medium |
| `tests/e2e.rs` | End-to-end tests of the real programs in a made-up world (section 8) |
| `tests/e2e-times.txt` | How long each of them takes on GitHub, for sharing them between machines. Only the fallback for the branch `test-times` |
| `tests/time-tests.sh`, `tests/save-times.sh` | On GitHub: times the tests as they run, and saves the times |
| `tests/fakes/camera.rs` | The tests' stand-in for the camera helper, and for a downloaded installer |
| `tests/installer.ps1` | Installs, uses, updates and uninstalls the built installer. CI machines only |
| `release-notes/` | The notes of each release, one file per version (`x.y.z.md`) |

### `src/`

| File | Contents |
|---|---|
| `main.rs` | Tray program. `App` (shared app state, lid, screen, lock, commands), `watch_over`, `cycle`, `single_look`, `act`, `Checker` (starts and reads the camera helper), game pause, keep-awake, autostart, loading and saving settings, `log` |
| `shared.rs` | What the programs share: class names (and `fake`, the test build's made-up world), development build numbers and what counts as newer, commands, pause lengths, modes, setting indexes with `DEFAULTS`, `KEYS` and `CHOICES`, the `State` struct, shared memory, camera pick, version helpers, theme, high contrast, Windows' text size, memory trim, idle time |
| `tray.rs` | The tray icon (drawn by hand into a small bitmap, no graphics library), its animation, tooltip, menu, update notification, and the window procedure for lid, screen, lock and device events |
| `power.rs` | What this PC can do (Modern Standby or classic sleep, hibernate), `stay_awake`, `suspend` |
| `game.rs` | Whether a game is in front: exclusive full screen, known to Windows as a game, or in a game store folder |
| `updates.rs` | When to ask for a newer release (2 min after start, then daily; again in an hour after a failure; at once from the settings button), what was found and when, and handing over to the installer |

### `src/bin/`

| File | Contents |
|---|---|
| `nodoff-camera.rs` | The camera check (section 5) |
| `nodoff-update.rs` | GitHub's "latest release" over WinHTTP. Accepts only `Nodoff-Setup-x.y.z.exe` from this repository's releases (a development build also `Nodoff-Dev-Setup-x.y.z-prN-bM.exe` from `dev-builds`), and checks its size and SHA-256 before running it silently |
| `nodoff-camera-test.rs` | Live view window with a box around the face, in plain GDI to stay small, in the same colours and words as setup. Writes numbers only to `camera-test.log` |

### `src/bin/nodoff-panel/`

| File | Contents |
|---|---|
| `main.rs` | Picks the window from the flag, runs the frame loop, one island and dim sheet per screen. The screen with the popup dims by its own island, the others by one that is never drawn |
| `panel.rs` | The tray panel: status, the three everyday settings (marked when they are the battery's), pause with its lengths, check now, quit (asked twice), update button, lid notice |
| `island.rs` | The popup and warning that melt out of the top of the screen, including the smaller "Look at the laptop". The warning counts down in one place, the ring. `warning_only` keeps one out of ordinary checks |
| `screens.rs` | Which displays there are, which is the laptop's, and what each shows (`roles`) |
| `settings.rs` | The window behind the gear, in four tabs. **General:** timing, action, distance, camera, gaming, sign-in. **Popup:** popup and dimming, also while a video plays, external displays, sound. **On battery.** **More:** updates, camera test, setup again. The version is in the corner |
| `setup.rs` | First-run setup in four steps: welcome, camera (with live view and the "Uncover your camera" notice), timing, where the icon is |
| `window.rs` | Host for the settings and setup windows (`Scene` trait) |
| `ui.rs` | Buttons, steppers (− + for numbers, arrows for words) and switches for those windows, with the mouse wheel and the keyboard |
| `canvas.rs` | Thin layer over Direct2D, software rendering so no graphics driver is loaded; colours and fonts |
| `motion.rs` | Springs, swapping text, rolling digits, the animated viewfinder |
| `cameras.rs` | Camera list and live frames, through the camera helper |
| `sound.rs` | The chime when five seconds of the warning are left, made in memory |
| `speak.rs` | Tells a screen reader what the drawn windows show |
| `preview.rs` | Development only (`--features preview`): draws windows into files |

### Other folders

| Path | Contents |
|---|---|
| `installer/nodoff.iss` | Inno Setup script: per-user install, quits the running copy, restarts after a silent update (also a failed one), removes settings on uninstall |
| `assets/` | `nodoff.ico`, `nodoff.png` |
| `docs/` | The two pictures in the README. They are rendered mock-ups, not screenshots |
| `tools/make_icon.py` | Draws `assets/nodoff.ico`, no dependencies |

`release/` and `target/` are build output and are not in git.

## 7. Settings and data

Everything is in `%LOCALAPPDATA%\Nodoff`:

| File | Contents |
|---|---|
| `settings.txt` | `key=value` lines. If it is missing, this is a first run |
| `camera.txt` | `ir` or `webcam`, a tab, the camera's name. Missing means automatic |
| `update.txt` | When GitHub was last asked (moved back after a failure), the newer version, the version already announced, when GitHub last answered, then the build numbers of those two versions |
| `nodoff.log` | What happened, numbers only. Starts over above 200 kB |
| `camera-test.log` | Numbers from the camera test |
| `update\` | The downloaded installer |

Start with Windows is the `Nodoff` value under `HKCU\...\CurrentVersion\Run`.

Settings, in index order (`src/shared.rs`). Only values listed in `CHOICES` are accepted.

| Key | Default | Meaning |
|---|---|---|
| `every` | 30 | Seconds idle before a check, up to 300 |
| `video` | 120 | The same while a video keeps the screen on |
| `warn` | 10 | Warning countdown, seconds: 5, 10, 20 or 30 |
| `dim` | 1 | Dim the screen: 0 never, 1 warning, 2 every check |
| `show` | 0 | Show the popup at each check, not only for the warning |
| `video_dim`, `video_show` | 1, 0 | The same two while a video plays |
| `action` | 0 | 0 sleep, 1 hibernate, 2 lock, 3 screen off. Only what the PC can do is offered |
| `battery` | 0 | Use the `battery_*` values while unplugged |
| `battery_every`, `battery_warn`, `battery_show`, `battery_dim`, `battery_action` | 60, 10, 0, 1, 0 | Battery versions. When `battery` is first turned on and these are untouched, they start as copies of the everyday ones |
| `distance` | 1 | 0 close, 1 normal, 2 far |
| `gaming` | 1 | Pause while a game is in front |
| `updates` | 1 | Check GitHub for new versions |
| `other_displays` | 1 | When displays without the popup show their message and dim: 0 warning only, 1 every check |
| `sound` | 0 | A chime when 5 seconds of the warning are left |

To add a setting: add its index, raise `COUNT`, and extend `DEFAULTS`, `KEYS` and `CHOICES` in `shared.rs`. Then give it a row in `settings.rs` (the panel holds only the everyday three), and its wording in the README.

### Accessibility

The windows are drawn, so Windows has no controls of its own in them. Three things make up for it, and a new control needs all of them:

- **Keyboard:** Tab, Shift+Tab, Up and Down move; Left and Right change a value; Enter or Space presses; Esc closes. Controls register with `Ui::stop` (the panel has its own list, `Panel::stops`), and the outline is drawn last.
- **Screen readers:** the control the keyboard is on, the panel's status when it opens, and the warning are sent as UI Automation notifications (`speak.rs`), only while something is listening. There is no tree of controls to explore, and it has not been tried with a real screen reader.
- **Looks:** with high contrast on, Windows' own colours are used (`canvas::palette`), and everything grows with Windows' text size (`text_scale`), as far as the screen allows.

## 8. Build, test, debug

Needs Rust (MSVC toolchain), the Windows SDK and, for the installer, Inno Setup 6.

```
powershell -NoProfile -ExecutionPolicy Bypass -File build.ps1    # programs and installer
cargo test --bins                                                # unit tests
cargo test --features harness --test e2e -- --test-threads=1     # end-to-end tests, about 10 minutes
cargo build --release --features preview --bin nodoff-panel      # preview build
<that build>\release\nodoff-panel.exe --preview <folder>         # draws windows into files
```

Build the preview into its own target folder (`CARGO_TARGET_DIR`), so the normal build is not replaced.

**Tests must stay up to date:** a change in behaviour comes with a test of it, in the unit tests or in `tests/e2e.rs`.

**The test build** (`--features harness`) is how the end-to-end tests run the real programs without a camera, without sleeping the PC and without touching an installed copy:

- it has its own window classes, mutex and shared memory, and the tests give it its own `LOCALAPPDATA`;
- `world.txt` in its data folder is the world it sees: `person=` (`face`, `nobody`, `dark`, `far`, `partial`, `error`, `crash`, `hang`), `input_at=`, `screens=`, `sleep=`, `battery=`, `video=`, `game=`, `camera_user=`, `external_camera=`, `github=` (a folder), `dev_build=`, `clock_ahead=`, `text_scale=`, `high_contrast=` and a few more (`fake::` in the sources);
- `signals.log` there is what it asked of the world: camera runs, sleep, hibernate, lock, screen off, notifications, installers run, chimes, and what a screen reader would be told (`say ...`);
- lid, screen, lock and device events are posted to it as `fake::WM_FAKE` messages.

Anything new that asks Windows about the person or the PC, or acts on it, needs its fake there too, behind `#[cfg(feature = "harness")]`. A released program must never be built with that feature; `tests/installer.ps1` checks.

The tests open real windows and a tray icon for some minutes. Do not click them.

**Not covered by any test:** the real camera and face detection, Windows actually sleeping, real monitors, and how things look. Try those with the development build.

**Reading the log:** a line looks like `check: nobody [face=none received=35 frames=18 dim=0 brightness=110 contrast=106 detail=9-12 repeated=0 camera=infrared from=built-in took=3531ms]`. `frames` are pictures that counted, `dim` ones that could not be read, `detail` the lowest and highest seen, `repeated` still pictures skipped.

**Memory figures in the README** are the private working set (Task Manager's "Memory"): `Win32_PerfRawData_PerfProc_Process.WorkingSetPrivate`. Re-measure them when a change could move them.

## 9. Releasing

**A pull request into `main`** (`pull-request.yml`), on every push to its branch:

1. all tests, then a **development build**: the installer, named `Nodoff-Dev-Setup-x.y.z-prN-bM.exe` (pull request N, build M);
2. installs, uses, updates and uninstalls it;
3. puts it in the pre-release `dev-builds`, replaces that pull request's older builds, and links it in a comment. Closing the pull request removes them. Forks are tested but nothing of theirs is published.

**A development build** is for the owner to use while trying a change. It says so in the settings window, and looks for updates both in releases and in `dev-builds`: a higher release version, or a higher version or later build of a pull request. The release with its own version number is not offered. Updating to a release makes it an ordinary copy again. Released copies never look at `dev-builds`.

**A merge** (`release.yml`): when `main` gets a version that has no release yet, GitHub runs all the tests again, builds the normal installer and publishes it.

1. Set the version in `Cargo.toml`, and let a build update `Cargo.lock`. Small improvements and bug fixes go up by 0.0.1, bigger features by 0.1.0, a very large update by 1.0.0.
2. Write `release-notes/x.y.z.md`. Notes say what changed in that release and never refer or link to other releases. The installer's SHA-256 is added for you. A pull request fails without the file.
3. Open a pull request: both kinds of test run there. Try its development build.
4. Merge, only when the owner says so. That creates the tag `vx.y.z` and the release, marked latest, with the asset `Nodoff-Setup-x.y.z.exe`.

**`main` is protected on GitHub:** no force pushes or deletion, and the check `build / build` (all tests, the installer and its test) must have passed before anything reaches it, for the owner too. So changes go through a pull request: a direct push of an unchecked commit is refused. The check is known by the jobs' names, `build` in `pull-request.yml` and `build` in `build.yml`; rename either and the protection must be changed to match, or no pull request can be merged. The `build` job in `build.yml` only collects the results of the others: it must keep `if: always()`, because a skipped check counts as passed.

**Machines:** `build.yml` runs on 10 at once: 8 share the end-to-end tests, evened out by how long each took before (a new test runs without any change, counted as 15 s until it is timed), one runs the unit tests and one builds and tests the installer. The owner set 10 as the most.

**The test times keep themselves up to date.** Each end-to-end machine times its tests as they pass (`tests/time-tests.sh`), and `save-times.yml` puts the times on the branch `test-times`, which holds only `e2e-times.txt` and a `README.md` saying what it is for, one commit per change. Both files are written by `tests/save-times.sh` (the README's text is in it), so hand edits there are replaced. The next run reads them once, in the `times` job, so that all machines share out by the same ones; `tests/e2e-times.txt` fills in what the branch does not have. A fork's run reads them but cannot save. If the branch is lost, the next run makes it again. Saving the times is the only thing a test run may write to the repository.

**Protecting `test-times`:** the owner wants it readable and writable but not deletable. That is a branch ruleset on GitHub (Settings, Rules) for `test-times` with only **Restrict deletions** and **Block force pushes**. Require nothing else there, such as pull requests or checks, or the saving is refused.

A merge without a new version releases nothing. If a workflow fails, nothing is published: fix the cause and merge the fix, or run it again from the Actions tab.

The updater depends on all of this: it reads the latest release, takes the version from the tag, needs the asset's exact name and GitHub's SHA-256 digest, and will not take anything else.

The installer is not code-signed, so SmartScreen warns.

## 10. Known limits and untested

- A partly covered camera can still read as "nobody".
- A camera facing a completely plain wall reads as covered, so the PC stays awake.
- `DETAIL_NEEDED = 5` was set with one laptop's infrared camera. A covered ordinary webcam has not been tried.
- Untested: plug-in webcam, virtual cameras, PCs without Modern Standby, lock, hibernate and screen off, and Windows 10.
