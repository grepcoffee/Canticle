# Audience output in a separate process

Status: **stage 1 of 3 is implemented, behind a flag that is off by default.**

## Why

Audience windows are egui viewports on the control window's event loop. When that loop is
blocked (a stall on the UI thread, a wedged AppKit run loop) or the process dies, the
projector freezes or goes dark. Measured with a prototype: immediate viewports, deferred
viewports and a second window on the same thread all stop presenting for the whole block;
only another process (or a render thread, which still shares a crash) keeps going.

## Turning it on

```sh
canticle --output-process          # or: PROWORSHIP_OUTPUT_PROCESS=1
```

With the flag off nothing below runs.

## Shape

```
canticle (control)                              canticle output-host <config dir>
  app state ── Scene (latest wins) ── stdin ──▶   own winit loop (eframe)
  supervisor ◀── Shown / Closed ───── stdout ──   audience windows + compositor
```

- **Focus.** The host never becomes the active app, so the keyboard stays with control; on
  macOS it orders its new windows to the front.
- **One binary.** The hidden `output-host` subcommand runs the host. It paints with the same
  `output_view` / `canticle-compositor` code the in-process windows use.
- **Helper app (macOS).** In a packaged build the host runs from
  `Canticle.app/Contents/Helpers/Canticle Output.app`, a copy of the binary with its own
  bundle id (`app.proworship.ProWorship.OutputHost`; `xtask` builds it). A host run from the
  app's own bundle counts as Canticle running, and after a crash macOS would not open
  Canticle again. A packaged app without the helper does not start a host.
- **Keyboard.** The host ignores shortcuts, so a key typed in an output window hands the
  keyboard back to control. Press it again there.
- **Channel.** The host's stdin and stdout: anonymous pipes created when control starts
  it. There is no socket, port or file to connect to, so it is not reachable from the
  network and no other user can send it slides. (Anyone who can already run code as the
  operator can do anything the operator can; that is out of scope.)
- **Messages.** One JSON value per line. Control → host: `Scene` (everything the audience
  windows show: slide, layers, Look, placement, transition and lyric clocks, Draw marks,
  visuals layers, test pattern) or `Quit`. Each scene is preceded by its number. Host → control: `Shown` (the newest scene
  number an output window has painted), `Unreadable`, `Closed`, `Focus`.
- **Latest wins.** The UI thread puts a scene in a one-slot mailbox and never writes to the
  pipe itself. A slow host skips scenes; it never queues them.
- **Clocks** are sent as wall-clock start times, so a transition keeps running in the host
  while control is stuck, and a resent scene does not replay it. Both processes take their
  clock anchor again when it drifts (sleep, a clock change), and a start that looks like it
  is in the future starts now.

## Failure behaviour

| What happens | Result |
|---|---|
| Control's UI thread is blocked | The host keeps presenting the last scene: video, effects and a running transition keep moving. |
| Control is killed or crashes | The host sees end of input and keeps the last scene on screen. It is now **orphaned**. |
| Control quits normally, or Audience is turned off | Control sends `Quit`; the windows close. |
| The host dies | Control's supervisor thread starts a new one and resends the latest scene (placement and content), even if the UI thread is busy. |
| A host that was drawing does not paint a newer scene within 4 s | Control treats it as hung: kills it, starts another and says so. Covered or minimised windows get no frames, so a host whose windows are all out of sight is not counted as hung. |
| A host has painted nothing within 5 s, stops before painting, or cannot read a scene | Control gives up at once, opens the audience windows in-process (the current path) and says so. |
| A drawing host dies or hangs 3 times in 60 s | The same fallback. |
| The operator closes an output window | The host closes it and tells control, which removes that output. |

### Closing an orphaned output

Any of these closes it:

- click the output window, then press **Esc**, **⌘W** / **Ctrl+W** or **⌘Q** / **Alt+F4**;
- the window's close button, when it has a title bar;
- quit it from the Dock or taskbar (it appears as "Canticle Output" on macOS, a second Canticle entry elsewhere);
- start Canticle again, with any settings: the orphan exits as the new app starts, so the
  screens are empty until Audience is turned on. (Each host writes a token to `proworship-output-host-owner` in the
  config folder. A host acts on it only if it changes after the host was orphaned, so a second
  copy started while the first was still running does not take the screens down later.)

## Stage 1 limits (stated to the operator where they matter)

- **Stage display** windows stay in the control process, so they still freeze with it.
- **Identify** does not draw on audience windows run by the host; control says so.
- **NDI** enabled: audience windows use the current in-process path (NDI reads eframe
  screenshots there); control says so.
- **Syphon** and the Arena text feeds are rendered by control and stop when it stops.
- Things control computes stop updating while it is blocked: countdown values, the Draw
  laser and marks, visuals crossfades and deck advance, auto-advance, messages.
- Keyboard shortcuts typed while an output window has focus are not forwarded; the first
  key press only returns the keyboard to control.
- A video that fails to decode only in the host is not reported in the control window.
- A host that hangs while there is nothing new to show is noticed at the next change.
- Quitting "Canticle Output" while Canticle is running counts as the host dying: it is started
  again, and after 3 times in 60 s the screens move in-process.
- A host started while the display is asleep or locked may paint nothing within 5 s; audience
  windows then stay in-process for the rest of the run.
- If a second copy with its own audience screens is still running when the first one dies, the
  first one's orphaned windows stay up and may cover them. Close them as above.
- With more than one audience window, a scene counts as shown once any of them paints it.
- **Windows:** an orphaned host keeps `Canticle.exe` open, so unzipping an update over it
  fails until the orphan is closed (start Canticle once, or end it in Task Manager).
- Turning Audience on starts a process, so the windows appear a moment later than
  in-process ones (a relaunch drew again in about 0.6 s on an M1).

## Later stages (not built)

- **Stage 2:** stage display windows and Identify in the host; verify placement and
  fullscreen parity on real multi-display macOS and Windows hardware; forward output-window
  shortcuts to control; a settings switch instead of a flag.
- **Stage 3:** NDI and Syphon capture read the host's rendered frames, so they survive a
  blocked control loop too; host health reporting (video failures, per-window painting). Then
  the in-process path can be kept as a fallback for one release and removed.

## Testing

- `cargo test -p canticle-app output_host`: scene round trip, latest-wins mailbox,
  relaunch and give-up behaviour, orphan rules. No window or GPU needed.
- `scripts/verify-output-host.sh`: runs the real app on a throwaway sample library,
  blocks its UI thread for 3 s and reports the longest gap between frames the host drew;
  then kills the host (relaunch) and control (last frame stays), and restarts it (orphan
  retired). Debug builds only: the hooks it uses are compiled out of release builds. Needs a logged-in,
  awake display.
