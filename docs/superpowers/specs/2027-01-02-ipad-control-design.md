# iPad control for Canticle: design

## Why
Run the service from anywhere in the room: an iPad drives the Mac (or Windows/Linux) computer
that is running the screens. A standalone iPad app is a separate, later project.

## Goals
- Open in Safari, enter the existing remote PIN, Add to Home Screen.
- Service order on the left; the chosen item's slides as large cards; what is live is marked.
- Tap a card to put that slide on screen. Next, Previous, and one button that clears the screen.
- Browsing items on the iPad puts nothing on screen.

## Not in this version
- Editing, picture previews (cards show section name and text), choosing another plan,
  library search, media or scripture pick. A native iPad app. Changes to the phone remote at `/`.

## Approaches
1. **A new page on the existing remote server (chosen).** No Apple account, works on every
   desktop platform, reuses PIN, lockout and origin checks.
2. Native iPad app that talks to the computer: needs the paid account and a second codebase.
3. Screen mirroring/remote desktop: nothing to build, but small mouse targets on a touch screen.

## Behaviour
- Page at `/control`. The page itself is public; all data and actions need the PIN.
- The computer publishes one snapshot: plan name, every entry (title, header or slide item,
  whether it can be presented; an arrangement with no slides cannot), each item's slides (section, colour, text), and the live
  entry and slide. The plan is the live one, else the one selected on the computer.
- Each card carries a fingerprint of its words. A tap sends plan, entry, slide position and
  fingerprint. If that slide no longer matches, the computer ignores the tap and the iPad
  refreshes: a stale card must never put the wrong words on screen. A row with no stored id is
  named by its place, item and arrangement, so a reorder also makes a tap stale.
- While the computer has an unsaved slide edit, taps, Next and Previous are refused ("Finish
  the edit on the computer first"). Saving it for the iPad would change the screen even when the
  tap is then refused. Clear still works.
- If the row's arrangement cannot be switched (the save fails), nothing is presented and the
  iPad says so. Clicking on the computer is unchanged: it reports the error and carries on.
- Next and Previous send the live slide the page was showing. They are refused if it has
  changed, if no plan slide is live, if the computer is on another slide, song or plan than the
  live one, or while slide timings are being recorded. They use the same queue as taps, not the
  phone remote's `/action`.
- Next and Previous are also refused when a song between the live item and the one they would
  land on cannot be read, rather than skipping past it.
- A command the computer has not started to apply within five seconds, or whose iPad has gone
  away, is never applied, even if the computer was stalled and catches up later.
- A tap does what clicking that slide on the computer does (including the computer's view
  following to that item).
- Clear does what the computer's clear-all does.
- Headers show as headers. Entries the iPad cannot present (media and the like) are listed, greyed.
- When the connection drops, say so and disable the buttons. Taps are never queued for later.
- No plan: say "Open a plan on the computer."
- Taps are refused during a library restore or Practice, as for the phone remote.
- Who may use it: the PIN, or a "control" link that is not limited to one item. View, planner
  and single-item (speaker) links are refused.

## Constraints
- No new services or accounts. Plain HTTP on the local network, as today.
- A PIN holder can now read the plan's lyrics and drive any slide in it; Settings text says so.
- The snapshot must not reload every song from disk each frame.

## Left to the builder
Transport shape (push the snapshot, or push its revision and fetch), caching, layout details
(landscape first, usable in portrait), and how the PIN is remembered (match the phone remote).

## Done when
Tests cover the protected routes, stale-tap rejection and snapshot building; the phone
remote still works; and on a real iPad a service can be run end to end. The guide explains it.
