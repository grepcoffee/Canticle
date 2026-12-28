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
  supervisor ◀── Ready / Closed ───── stdout ──   audience windows + compositor
```

- **Focus.** The host never becomes the active app, so the keyboard stays with control; on
  macOS it orders its new windows to the front.
- **One binary.** The hidden `output-host` subcommand runs the host. It paints with the same
  `output_view` / `canticle-compositor` code the in-process windows use.
- **Channel.** The host's stdin and stdout: anonymous pipes created when control starts
  it. There is no socket, port or file to connect to, so it is not reachable from the
  network and no other user can send it slides. (Anyone who can already run code as the
  operator can do anything the operator can; that is out of scope.)
- **Messages.** One JSON value per line. Control → host: `Scene` (everything the audience
  windows show: slide, layers, Look, placement, transition and lyric clocks, Draw marks,
  visuals layers, test pattern) or `Quit`. Host → control: `Ready`, `Closed`.
- **Latest wins.** The UI thread puts a scene in a one-slot mailbox and never writes to the
  pipe itself. A slow host skips scenes; it never queues them.
- **Clocks** are sent as wall-clock start times, so a transition keeps running in the host
  while control is stuck, and a resent scene does not replay it.

## Failure behaviour

| What happens | Result |
|---|---|
| Control's UI thread is blocked | The host keeps presenting the last scene: video, effects and a running transition keep moving. |
| Control is killed or crashes | The host sees end of input and keeps the last scene on screen. It is now **orphaned**. |
| Control quits normally, or Audience is turned off | Control sends `Quit`; the windows close. |
| The host dies | Control's supervisor thread starts a new one and resends the latest scene (placement and content), even if the UI thread is busy. |
| The host fails 3 times in 60 s, or does not report ready within 15 s | Control gives up, opens the audience windows in-process (the current path) and says so. |
| The operator closes an output window | The host closes it and tells control, which removes that output. |

### Closing an orphaned output

Any of these closes it:

- click the output window, then press **Esc**, **⌘W** / **Ctrl+W** or **⌘Q** / **Alt+F4**;
- the window's close button, when it has a title bar;
- quit it from the Dock or taskbar (it appears as a second Canticle entry);
- start Canticle again with the flag on and turn Audience on: the new host takes over and
  the orphan exits. (Each host writes a token to `proworship-output-host-owner` in the
  config folder; only an orphaned host acts on a changed token.)

## Stage 1 limits (stated to the operator where they matter)

- **Stage display** windows stay in the control process, so they still freeze with it.
- **Identify** does not draw on audience windows run by the host; control says so.
- **NDI** enabled: audience windows use the current in-process path (NDI reads eframe
  screenshots there); control says so.
- **Syphon** and the Arena text feeds are rendered by control and stop when it stops.
- Things control computes stop updating while it is blocked: countdown values, the Draw
  laser and marks, visuals crossfades and deck advance, auto-advance, messages.
- Keyboard and menu shortcuts typed while an output window has focus go to the host and
  are ignored.
- A video that fails to decode only in the host is not reported in the control window.
- A host that hangs after reporting ready (without exiting) is not detected.
- Turning Audience on starts a process, so the windows appear a moment later than
  in-process ones (a relaunch drew again in about 0.6 s on an M1).

## Later stages (not built)

- **Stage 2:** stage display windows and Identify in the host; verify placement and
  fullscreen parity on real multi-display macOS and Windows hardware; forward output-window
  shortcuts to control; a settings switch instead of a flag.
- **Stage 3:** NDI and Syphon capture read the host's rendered frames, so they survive a
  blocked control loop too; host health reporting (video failures, hang detection). Then
  the in-process path can be kept as a fallback for one release and removed.

## Testing

- `cargo test -p canticle-app output_host`: scene round trip, latest-wins mailbox,
  relaunch and give-up behaviour, orphan rules. No window or GPU needed.
- `scripts/verify-output-host.sh`: runs the real app on a throwaway sample library,
  blocks its UI thread for 3 s and reports the longest gap between frames the host drew;
  then kills the host (relaunch) and control (last frame stays). Needs a logged-in,
  awake display.
