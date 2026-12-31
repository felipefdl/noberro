# Voice-first UI for iPhone, iPad, and Apple Watch

## Purpose

The iPhone and Apple Watch apps draw their own chrome and stack every function on one screen. The app runs portrait-only on iPhone alone. This rebuilds the views on system navigation so voice is the home screen everywhere, chat is secondary, and the same layout serves every iPhone, iPhone Duo in every pose, and iPad.

## Scope

- In: the views of the iOS app (`apple/App/Views/`) and the watch app (`apple/Watch/App/Views/`), the plain values they draw, `apple/project.yml`, their unit and UI tests, the docs that name the supported devices, and the audio outputs `NoberroKit` offers on a device with no receiver.
- Out: the rest of `NoberroKit`, the wire protocol, audio, pairing logic, intents, the Live Activity, the Control Center control, CarPlay, widgets, the caller contact extension's behavior, and the Mac app.

## Stack

- `NavigationStack`, system toolbars, and `ToolbarTitleMenu`: the system moves them to the side of the display on iPhone Duo and draws their Liquid Glass.
- `ArrangementView` (iOS 27.1): the overlay style separates the stage from its controls around the fold, and the split style puts Chat and the stage on either side of it.
- Vertical-page `TabView` on watchOS: the Digital Crown moves between pages.

## Decisions

- Voice is home on every device; chat never replaces the stage: confirmed product direction.
- Chat is a sheet where the window is compact or narrower than 700 points, a floating panel beside the stage in a wider flat window, and always open on the leading half of a half-open display. It is closed until asked for everywhere else: a narrow window keeps the talk control full size, and a half-open display has a half to spare.
- The assistant picker and the computer picker live in the title menu: it replaces the custom header and two switcher rows.
- The live controls (audio route, end, mute) and the assistant buttons sit in the arrangement's primary view, never in a toolbar: end and mute keep their size and a fixed place in every pose, and the fold needs a region to move them to.
- The app supports iPad and every interface orientation on iPhone and iPad. Supporting iPad cannot be withdrawn after an App Store release.
- iOS deploys to 27.1, the first release with `ArrangementView`; watchOS stays at 27.0.
- Every window of the app on iPad shows the same conversation: one `Conversation` owns the microphone.
- Layout follows size classes and the space the view has; nothing reads idiom, orientation, or screen size, and no view carries a fixed point width.
- On the watch, pages are Talk, Buttons, Conversation in that order and always present; live voice replaces the pages with its own screen, where the crown is volume only.
- The watch's Buttons page always reserves three slots. The iPhone stage reserves one row for the assistant buttons, centered as a group under the talk control, and the title: content arriving never moves the talk control, the phase, or the row.
- Controls use the system's glass button styles and toolbar items; no hand-written `ButtonStyle` or `glassEffect` wraps a button the system styles. The watch's live Mute and End are the exception: the system glass button style adds diameter beyond the 44 points they hold.
- The talk control is the largest element of the iPhone stage, with the phase close above it; on a flat display the stage is one centered composition in every orientation, and live voice puts the meter and the live controls where the talk control and the buttons row are.
- On the watch, the notice that says why a conversation ended is a system alert, on every watch size: the longest messages do not fit under the orb on a 40 mm watch, and an explanation below the fold goes unread.
- On the watch, the title block's two lines sit close, the gap to the orb is at least twice the gap inside the block and never under 8 points, and the orb gives up diameter before that gap shrinks.

## Executor may decide

Decide alone: naming, file layout under the two `Views/` folders, spacing, symbols, wording of labels and empty states, accessibility identifiers for new controls (existing identifiers stay on the controls that survive), test placement, and which existing plain values grow or shrink to feed the new views. Where `apple/AGENTS.md` describes the layout this spec replaces (iPhone only, the header's reserved rows, the watch's single screen), the spec wins and item 7 rewrites that text. Stop and report: a change outside Scope, an API in Stack that the Xcode 27.3 SDK does not have or that cannot sit where an item puts it (check the `.swiftinterface` and Apple's documentation first), any other conflict with `AGENTS.md` or `apple/AGENTS.md`, and any function a current screen offers that the new layout has no place for.

## Items

### 1. Project supports iPad, every orientation, and iOS 27.1

- `apple/project.yml`: the app and every extension and test bundle embedded in it target iPhone and iPad; the app declares all four orientations for both; iOS deploys to 27.1. `NoberroKit/Package.swift` follows only if the app needs it to.
- CarPlay, the Watch companion link, and the caller contact stay iPhone functions; on iPad their settings rows are absent rather than broken.
- Done when:
  - `just apple-gen && xcodebuild -project apple/Noberro.xcodeproj -scheme Noberro -destination 'platform=iOS Simulator,name=iPad Pro 11-inch (M5)' -derivedDataPath apple/.derived-ios -onlyUsePackageVersionsFromResolvedFile -quiet build`: succeeds
  - The same build for `name=iPhone Duo` and `name=iPhone 17`: succeeds

### 2. iPhone and iPad stage on system navigation

- After: 1
- The paired root is a `NavigationStack` whose content is the voice stage. The title is the assistant name with a title menu: assistants, then computers, with everything `ComputerSwitcher` and `AssistantSwitcher` offer today. The assistant choice is offered only while no voice is live, as `apple/AGENTS.md` states.
- Toolbar items: Settings and Chat. `TalkHeader`, `ComputerSwitcher`'s row, and `AssistantSwitcher`'s row are deleted.
- The stage is an overlay `ArrangementView`: the wave and status are the secondary view, and the primary view holds the talk control, the three reserved assistant button slots, and the live controls. Folded and propped, the wave takes the top region and the controls the bottom; folded like a book, nothing spans the hinge.
- Switching views, folding, rotating, and resizing never open or close the microphone.
- The VoiceOver announcements of `TalkView.announce` stay.
- Done when:
  - `xcodebuild test` for `-only-testing:NoberroTests` on `iPhone 17` with `-derivedDataPath apple/.derived-ios`: green
  - `NoberroUITests/NoberroUITests` and `NoberroUITests/AssistantPickerUITests`, updated for the title menu, on `iPhone 17`: green
  - Screenshots of the idle stage on iPhone 17 portrait and landscape, iPhone Duo closed, open flat, and each partially folded pose the tooling can set, and iPad Pro 11-inch in both orientations: no clipped, overlapping, or hinge-spanning control, and the three button slots in the same place with and without buttons

### 3. Chat beside the stage

- After: 2
- The Chat toolbar item toggles `ChatTranscript` and `ChatComposer`, with New conversation and its confirmation in the toolbar. The `open-chat` and `show-voice` mode switch is deleted.
- Compact width, or a flat window narrower than 700 points: a sheet with medium and large detents, full height where half the window is under 350 points.
- A wider flat window: a rounded panel on the trailing side, at most half the window, over the stage's continuous background.
- A half-open display: Chat fills the leading half (the top half when the hinge is horizontal) and the stage the other; the Chat toolbar item is hidden.
- A short window shows the composer's status as one line above a full-width message field; call controls sit beside the field.
- Drafts, scroll reset on a computer change, and the reset confirmation rules of `apple/AGENTS.md` hold.
- Done when:
  - The chat tests in `NoberroUITests` and `NoberroUITests/MultiComputerUITests`, updated, on `iPhone 17`: green
  - On iPhone Duo: chat opened while closed, or open flat in portrait, is a sheet; open flat in landscape it is a panel beside the stage; half-open it is always on the leading half
  - On iPad Pro 11-inch landscape: the panel sits beside the stage and typing a message with the keyboard up hides neither the composer nor the live controls

### 4. Pairing and Settings resize

- After: 1
- `PairingView`, `PairingPage`, `CodeScanner`, and `SettingsSheet` lay out from their container: no fixed width, and the camera preview follows rotation.
- Done when:
  - `NoberroUITests/SpeedUITests` on `iPhone 17`: green
  - Screenshots of the first pairing page and of Settings on iPhone 17 landscape, iPhone Duo open, and iPad Pro 11-inch portrait: content fills a readable column, nothing clipped

### 5. Apple Watch pages

- The paired root is a vertical-page `TabView`: Talk (the orb alone under the computer name and the tappable assistant name), Buttons (three reserved slots), Conversation (the last answer, opening the history). Settings is a plain toolbar item.
- The end notice is a system alert over the page; the Talk page holds no slot for it.
- Always On, Reduce Motion, and the double-tap primary action keep today's behavior through `TalkLook` and `TalkStatus`.
- Done when:
  - `xcodebuild test -scheme NoberroWatch -only-testing:NoberroWatchTests` on `Noberro Watch` with `-derivedDataPath apple/.derived-watch`: green
  - `NoberroWatchUITests/SettingsUITests`, `AssistantPickerUITests`, and `MultiComputerUITests`, updated: green
  - Screenshots of the three pages: the orb page shows no button and no history preview, and the Buttons page looks the same size with one button as with three

### 6. Apple Watch live voice screen

- After: 5
- While voice is live, the pages give way to one screen: the orb with its level, the phase as title, mute, and end. The crown turns the volume and nothing scrolls. Ending returns to the Talk page.
- Done when:
  - `NoberroWatchUITests/TalkFlowUITests`, updated, with `-NoberroPlaybackOnly YES` where the simulator has no input: green
  - A screenshot of the live screen in normal and in reduced luminance: mute and end inside the rounded corners, the orb centered

### 7. Docs name the devices

- After: 1, 5
- `VISION.md`, `README.md`, `apple/AGENTS.md`, and `CHANGELOG.md`'s unreleased notes, if the file keeps any, state iPad, iPhone Duo, the watch pages, and iOS 27.1 where they describe devices, layout rules, or targets. Follow `skill://writing-style`.
- Done when:
  - `rg -n "27\.0" apple/AGENTS.md README.md`: every remaining hit is about watchOS
  - `just site-check` is not needed: no site file changes

---

## History

| Date | Item | Event | Description |
|---|---|---|---|
| 2026-12-30 | - | Created | |
| 2026-12-30 | 1 | Dispatched | `main`, working tree, uncommitted |
| 2026-12-30 | 2 | Dispatched | `main`, working tree, uncommitted |
| 2026-12-30 | 3 | Dispatched | `main`, working tree, uncommitted |
| 2026-12-30 | 4 | Dispatched | `main`, working tree, uncommitted |
| 2026-12-30 | 5 | Dispatched | `main`, working tree, uncommitted |
| 2026-12-30 | 6 | Dispatched | `main`, working tree, uncommitted |
| 2026-12-30 | 5 | Updated | End notice is a system alert; title-to-orb spacing rule added, from the user's screenshots. |
| 2026-12-30 | 2 | Updated | Scope widened: the receiver output is offered only on a device that has one, found on iPad. |
| 2026-12-30 | 2 | Updated | Stage composition and the centered buttons row, from the author's screenshot review. |
| 2026-12-30 | 6 | Executor decided | Mute and End apply interactive glass to a 44-point label; Settings stays reachable on the live screen. |
| 2026-12-30 | 3 | Executor decided | The chat sheet keeps a microphone button in compact width, where the sheet covers the stage. |
| 2026-12-30 | 4 | Executor decided | Pairing and unpair wording is device-neutral; Settings' navigation bar never minimizes. |
| 2026-12-30 | 2 | Failed | Review, round 1: phase line reservation lost, two hollow UI assertions. Sent back. |
| 2026-12-30 | 4 | Failed | Review, round 1: "iPhone" wording shown on iPad. Sent back. |
| 2026-12-30 | 5 | Failed | Review, round 1: watch pairing screen lost its reserved message slot. Sent back. |
| 2026-12-30 | 2 | Updated | Review misses fixed: phase lines reserved, UI assertions compare the talk control's frame. |
| 2026-12-30 | 4 | Updated | Review miss fixed: wording says "this device". |
| 2026-12-30 | 5 | Updated | Review miss fixed: the pairing screen's message slot is reserved again. |
| 2026-12-30 | 1 | Completed | `main` |
| 2026-12-30 | 2 | Completed | `main`. iPhone Duo open and folded poses not checked: `simctl` cannot set them. |
| 2026-12-30 | 3 | Completed | `main`. Sheet-to-column continuity across a fold not checked, for the same reason. |
| 2026-12-30 | 4 | Completed | `main` |
| 2026-12-30 | 5 | Completed | `main` |
| 2026-12-30 | 6 | Completed | `main` |
| 2026-12-30 | 7 | Completed | `main` |
| 2026-12-31 | 3 | Updated | Chat is a sheet in narrow windows, a floating panel in wide ones, and always open on the leading half of a half-open display, from the user's review on iPhone Duo. |
| 2026-12-31 | 4 | Updated | Settings closes with one Done button that saves valid address edits. |
| 2026-12-31 | 2 | Updated | Half-open stage centers status and controls in their halves on one line; checked in every Duo pose through Device Hub. |
