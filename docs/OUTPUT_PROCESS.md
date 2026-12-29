# Audience and stage output in a separate process

Status: **all 3 stages are implemented, behind a flag that is off by default.**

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
  supervisor ◀── Shown / Closed ───── stdout ──   audience + stage windows
```

- **Focus.** The host does not keep the keyboard, so it stays with control. winit activates
  any app it launches, so for its first 3 s the macOS host hands the keyboard back if it
  finds itself active (a click on an output in that time is handed back too). It orders its
  new windows to the front.
- **One binary.** The hidden `output-host` subcommand runs the host. It paints with the same
  `output_view` / `stage_layouts` / `canticle-compositor` code the in-process windows use.
- **Helper app (macOS).** In a packaged build the host runs from
  `Canticle.app/Contents/Helpers/Canticle Output.app`, a copy of the binary with its own
  bundle id (`app.proworship.ProWorship.OutputHost`; `xtask` builds it). A host run from the
  app's own bundle counts as Canticle running, and after a crash macOS would not open
  Canticle again. A packaged app without the helper does not start a host.
- **Keyboard.** The host runs no shortcuts of its own. A key pressed in an output window
  hands the keyboard back to control and is sent to it, which acts on it as if it had been
  typed there (menu shortcuts run their menu command). The host has no default macOS menu,
  so ⌘Q and ⌘H reach control instead of quitting or hiding the host. ⌘H, ⌥⌘H and ⌘M
  hide or minimise control as they would typed there, without bringing it forward first;
  the output windows stay up (they refuse to be hidden, also from the Dock), and the next
  other key from one brings control back. While a text field in
  control has the keyboard only Esc and command shortcuts are taken. A modifier
  on its own is not forwarded, so the keyboard changes hands only on the key that follows
  it. Held-key repeats and Copy, Cut and Paste are not forwarded. ⌘Q, the menu's Quit,
  or closing the control window (its close button, Alt+F4, Ctrl+Q) while anything is live
  asks first, in the control window, wherever it was typed and with or without this flag.
  Logging out, shutting down and quitting from the Dock are not held.
- **Channel.** The host's stdin and stdout: anonymous pipes created when control starts
  it. There is no socket, port or file to connect to, so it is not reachable from the
  network and no other user can send it slides. (Anyone who can already run code as the
  operator can do anything the operator can; that is out of scope.)
- **Messages.** One JSON value per line. Control → host: `Scene` (everything the output
  windows show: slide, layers, Look, placement, transition and lyric clocks, Draw marks,
  visuals layers, test pattern, Identify; for stage screens their layouts, one snapshot
  of what is live and the audience preview; and the NDI and Syphon feeds to send), `Ping` or `Quit`.
  Each scene is preceded by its number. Host → control: `Shown` (the newest scene
  number an output window has painted), `Taken` (the newest scene number, when there is no
  window to paint), `Unreadable`, `Closed`, `Focus`, `Key`, `Alive` (the answer to
  `Ping`, from the thread that draws) and `Feeds` (how NDI and Syphon are doing, for
  Settings and the status line, and which videos the host cannot play).
- **Latest wins.** The UI thread puts a scene in a one-slot mailbox and never writes to the
  pipe itself. A slow host skips scenes; it never queues them.
- **Clocks** are sent as wall-clock start times, so a transition keeps running in the host
  while control is stuck, and a resent scene does not replay it. Both processes take their
  clock anchor again when it drifts (sleep, a clock change), and a start that looks like it
  is in the future starts now. Identify is sent with its wall-clock end. Countdowns, the
  stage timer, a stage message's flash and visuals crossfades carry their clocks too, and
  the host advances them each frame.
- **Placement.** Control decides where each window goes, exactly as for its own windows,
  and the host moves them. The host's windows send control no events, so while it has the
  screens control looks for a plugged or unplugged display every 2 s. While control is
  blocked nothing is re-placed; the operating system moves windows off a removed display.

### Stage screens

The host paints the same layouts as the in-process stage windows. What keeps going while
control is blocked or dead:

| Stage element | While control is blocked |
|---|---|
| Clock | Runs (the host reads the time itself). |
| Slide text, next, notes, keys, chord chart, counter, group, plan items, name, text | Stay as last sent. |
| Audience preview | Video, effects and a running transition keep moving. |
| Timer and countdowns | Keep counting. A countdown that reaches zero holds or disappears as set; "Go to first plan item" happens when control is back. |
| Stage message | Keeps flashing and goes away when its time is up. |

### NDI and Syphon

With the flag on, the host is the NDI sender and the Syphon server, so both keep running
while control is blocked. After control dies they last as long as the orphaned host does:
until its windows are closed (NDI only while the audience window it captures is open).
Syphon alone, with no output windows, is enough to run a host, but such a host has nothing
to close, so it exits, and Syphon stops, as soon as control dies. NDI captures an audience
window, so NDI alone does not start a host.

- **Settings and on/off** go in the scene, so changes apply live. A relaunched host gets the
  latest scene and starts them again.
- **One sender per name.** Control asks the host for a feed only once its own sender has
  been released, and creates its own only when no host has the screens and a retired host
  has exited.
- **Fallback.** When control gives up on the host, it sends NDI and publishes Syphon itself,
  as with the flag off.
- **Libraries.** In a packaged macOS app the helper loads `Syphon.framework`, and a bundled
  NDI runtime, from the outer `Canticle.app/Contents/Frameworks`. An installed NDI runtime
  is found the same way as in-process; without one, control reports it as before.

## Failure behaviour

| What happens | Result |
|---|---|
| Control's UI thread is blocked | The host keeps presenting the last scene: video, effects and a running transition keep moving. |
| Control is killed or crashes | The host sees end of input and keeps the last scene on screen. It is now **orphaned**. A host with no windows (Syphon only) exits instead. |
| Control quits normally, or Audience and Stage are turned off | Control sends `Quit`; the windows close. |
| The host dies | Control's supervisor thread starts a new one and resends the latest scene (placement and content), even if the UI thread is busy. |
| A host that was drawing says nothing for 8 s after a `Ping` (sent after 2 s of quiet) | Control treats it as hung, the same way, even with nothing new to show. |
| A video fails to decode in the host | The control window shows it in the same banner as its own failures. |
| A host that was drawing does not paint a newer scene within 4 s | Control treats it as hung: kills it, starts another and says so. Covered or minimised windows get no frames, so a host whose windows are all out of sight is not counted as hung. |
| A host has painted nothing within 5 s (for a Syphon-only host, within 5 s of the first scene with a window), stops before painting, or cannot read a scene | Control gives up at once, opens the output windows in-process (the current path) and says so. |
| A drawing host dies or hangs 3 times in 60 s | The same fallback. |
| The operator closes an output window | The host closes it and tells control, which removes that output. |

### Closing an orphaned output

Any of these closes it:

- **mouse:** move or click on the window, then click **Close this output** in its top right
  corner (the button hides again after 5 s without the mouse, so it is not part of the
  picture otherwise), or the window's close button when it has a title bar;
- **keyboard:** click the output window (or switch to "Canticle Output" with ⌘Tab / Alt+Tab),
  then press **Esc**, **⌘W** / **Ctrl+W** or **⌘Q** / **Alt+F4**;
- quit it from the Dock or taskbar (it appears as "Canticle Output" on macOS, a second Canticle entry elsewhere);
- start Canticle again, with any settings: the orphan exits as the new app starts, so the
  screens are empty until they are turned on.

It also exits by itself when another running copy of Canticle has screens up, so it never
covers them.

Two files in the config folder do this:

- `proworship-output-host-owner`: each host writes a token here when it first draws, and a
  starting app writes one too. A host acts only on a change made after it was orphaned (what
  the file said is noted the moment its input ends), so a second copy started while the
  first was still running does not take the screens down.
- `proworship-output-screens.lock`: every copy with audience or stage screens up holds a
  shared lock on it, and the system drops the lock if the copy dies. An orphan that finds it
  held, a second after being orphaned, exits. A copy without `--output-process` creates it
  only where a host has drawn before.

## Limits (stated to the operator where they matter)

- The **Arena text feeds** are written by control and stop when it stops.
- **NDI and Syphon** content control computes (below) stops changing while it is blocked.
- The host's Syphon server is listed under the application **Canticle Output**, not
  **Canticle**, so a receiver that remembers its source may need it picked once.
- macOS may ask for local network access for "Canticle Output" separately from Canticle.
- An orphaned host keeps sending until it is closed, so for a moment as a new copy starts
  both may offer the same NDI or Syphon name.
- Things control decides wait while it is blocked: auto-advance (it reads the library and
  the plan), the visuals deck's advance and its beat modulation, a countdown's "Go to first
  plan item", and anything the operator or a remote would change. Countdowns, timers, stage
  messages, running crossfades and transitions, and the Draw laser's fade keep going. The
  Syphon lyrics layer is control's and stops.
- Quitting "Canticle Output" while Canticle is running counts as the host dying: it is started
  again, and after 3 times in 60 s the screens move in-process.
- A host started while the display is asleep or locked may paint nothing within 5 s; output
  windows then stay in-process for the rest of the run.
- The orphan rules are per config folder. A second copy run with a different `--config-dir`
  is not seen; close the orphan as above.
- An orphan exits for another copy's screens even if they are on a different display.
- A copy without `--output-process` that already had screens up before any host ever drew
  for this library takes the lock only when it next redraws.
- With more than one output window, a scene counts as shown once any of them paints it.
- **Windows:** an orphaned host keeps `Canticle.exe` open, so unzipping an update over it
  fails until the orphan is closed (start Canticle once, or end it in Task Manager).
- Turning Audience or Stage on starts a process, so the windows appear a moment later than
  in-process ones (a relaunch drew again in about 0.6 s on an M1).

## Later work (not built)

- Per-window painting health. Then the in-process path can
  be kept as a fallback for one release and removed.
- Verify NDI with the real runtime, and Syphon with a real receiver.
- Verify placement, fullscreen and hot-plug on real multi-display macOS and Windows hardware.
- A settings switch instead of a flag.

## Testing

- `cargo test -p canticle-app output_host`: scene round trip (audience and stage),
  latest-wins mailbox, relaunch and give-up behaviour, orphan rules, the screens lock and
  the orphan's close button. No window or GPU needed.
- `scripts/verify-output-host.sh`: runs the real app with audience and stage screens on a
  throwaway sample library, blocks its UI thread for 3 s and reports the longest gap between
  frames the host drew for each; then kills the host (relaunch) and control (last frame
  stays), restarts it (orphan retired), and kills it beside a second copy with screens up
  (orphan exits). On macOS it runs the packaged app with NDI and Syphon on and a stand-in NDI
  runtime that only logs, and requires that the host sends both (Syphon loaded from the outer
  app) through the block, the relaunch and control's death, that two NDI senders never share a
  name, and that without the helper app control sends NDI itself. Debug builds only: the hooks it uses are compiled out of release builds.
  Needs a logged-in, awake display.
