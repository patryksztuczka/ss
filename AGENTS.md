# ss Agent Guide

## Purpose

ss is a menu-bar-only macOS screenshot and screen-recording tool in Rust +
Rune (`anomalyco/rune`, pre-release: pinned to one rev in `Cargo.toml`). It
replaced an Electron app, removed after `d2a487e`; read it with
`git show d2a487e:apps/desktop/<path>`. Comments that say "port of `X.ts`"
refer to that code. Its UI was first written on GPUI and then ported to
Rune: see "GPUI reference". The GPUI version is `1894f9c`.

Targets are macOS 15+ on Apple silicon only. Do not add Linux code, platform
traits or cross-platform seams. Updates are ss's own (`updater`, after HEX's),
not Sparkle. Developer ID signing and notarization are deferred; do not add
them until asked.

## Architecture

One binary crate at the repo root. Modules marked *planned* do not exist yet.

- `main`: clap CLI. `app` (default, so Finder launches work), `status`,
  `preview`, `debug`. Rune parses no process arguments; `preview` hands it
  the ones after `--`.
- `paths`: the data folder (`~/Library/Application Support/ss`, or
  `SS_APPLICATION_SUPPORT_DIR`), `captures/`, `settings.json`, `logs/ss.log`,
  `ss.lock`, and the default `~/Pictures/ss` / `~/Movies/ss` folders.
- `logging`: tracing to stderr plus `logs/ss.log`; `RUST_LOG` or `ss=info`.
- `instance`: the exclusive `ss.lock`; a second app instance logs and exits 0.
- `settings`: the pure settings model ported from `shared/settings.ts` (serde,
  defaults, presets, `is_usable_accelerator`, `repair_shortcuts`, lenient
  per-field decoding, atomic save). `settings::model` is the loaded settings
  and their file; `Root` owns the one instance and changes it only through
  `Root::update_settings`, which also re-registers changed shortcuts and
  rebuilds the tray menu.
- `accelerator`: Electron accelerator strings: display formatting, parsing to
  Carbon key codes and NSMenu key equivalents, and `Keystroke` → accelerator
  (`windows::keys` makes the `Keystroke` from a Rune key event).
- `hotkeys`: Carbon `RegisterEventHotKey` global shortcuts with pause; presses
  (and releases, which only the HUD shortcut uses) are handed to the UI
  thread through an `ActionSender`.
- `capture_store`: capture ids, history rebuilt from `captures/*.png`,
  pruning to 60, timestamp names.
- `screencapture`: the `/usr/sbin/screencapture` wrapper and
  permission-error detection (blocking; off the UI thread only).
- `displays`: NSScreen → top-left global points (Electron's `bounds` /
  `workArea`), display under the cursor.
- `window_list`: capturable windows (`CGWindowListCopyWindowInfo`, front to
  back, in `displays`' top-left global points), the focused window
  (`NSWorkspace.frontmostApplication`, never ss) and the window under a
  point. Filtering, focus and hit-testing are pure over `WindowInfo`; take one
  `Snapshot` per overlay and hit-test it, never CoreGraphics per mouse move.
- `app_icon`: app icons as PNG bytes, by pid (`NSRunningApplication.icon`)
  or by bundle path (fixtures). Blocking; off the UI thread only.
- `clipboard`: exact PNG bytes as `public.png`, text via arboard, file URLs.
- `shell`: what ss does outside itself (clipboard, Finder, links,
  notifications) behind the `Shell` in `Root`: `SystemShell`, or `FakeShell`
  (records only) for tests and previews.
- `actions`: what shortcuts, the tray and windows trigger:
  `perform(action, root, tx)`. `Captures` (in `Root`) holds the history, the
  one-capture-at-a-time guard, the recorder and recognised text
  (`recognize`: one recognition per capture, shared by everyone asking).
  `ActionSender` is how native callbacks reach it. `capture_window` takes a
  `WindowTarget`: the focused window at capture time, or one the HUD (or Pick
  window) already chose.
- `tray`: the NSStatusItem and its menu (menu attached except while
  recording; macOS 26 only shows attached status-item menus). Menu choices
  go out through an `ActionSender`.
- `app`: the Rune app. One `App<Root>`: no primary window, accessory, alive
  with no window open. `Root` is the one state every window shares (settings,
  updater, `Captures`, `Setup`, `Shell`, hotkeys, `Windows`). `Root::spawn`
  runs blocking work off the UI thread and brings the result back;
  `Root::after` is a timer. `on_key` is ⌘W, ⌘Q and ⌘H for every window.
  `Root::shut_down` is the single quit path (also Rune's `on_quit`); a live
  `App::run` never returns. `app::test::Fixture` is `Root` under
  `App::headless_runtime` for tests.
- `system`: Screen Recording probe (a fresh `ss internal screen-access`
  child), the macOS screenshot shortcuts in `com.apple.symbolichotkeys`,
  permission host, setup state. Blocking.
- `login_item`: `SMAppService.mainAppService`; bundled builds only.
- `notify`: silent `UNUserNotificationCenter` posts; unbundled runs only log.
- `setup`: what Settings and onboarding do to the system, behind the
  `SetupBackend` in `Root` (`SystemSetup`; `FakeSetup` for tests and
  previews). The backend blocks; the functions here run it off the UI thread.
  `setup::Shown` is the setup state as a window shows it: blank until the
  first probe, which the window's `poll` lands.
- `ocr`: Vision text recognition (objc2-vision; `boundingBoxForRange:error:`
  is sent with `msg_send!` as it has no binding), the reading-order sort, the
  `captures/<id>.ocr.json` cache. In-memory dedupe lives in `actions`.
- `js_sort`: V8's `Array.prototype.sort` (TimSort), so OCR line order matches
  Electron with its non-transitive comparator.
- `thumbnail`: preview thumbnails (`Rgba`: shared straight-alpha RGBA8, what
  `rune::Pixels::from_shared` takes) and the drag image (`image` crate);
  video posters via QuickLook and lengths from `mvhd`.
- `backgrounds`, `compose`: the editor compositor on tiny-skia (layout,
  gradients, rounded card, Gaussian-approximated shadow, edge colour, PNG
  export). Sources are converted from their ICC profile to sRGB (qcms), as
  Chromium does. Pure; checked against PNGs rendered by the Electron app's
  real `compose.ts` (`tests/fixtures/compose`, frozen). `compose::collage`
  lays out and renders 2–4 sources (one card each) from layout presets, with
  pure geometry (cells, gaps, crops) for the editor's hit-testing; its goldens
  in `tests/fixtures/collage` come from its own renderer. A source whose
  corners are transparent ≥ 3 px in (a `screencapture -o` window) keeps its
  own shape: it is not clipped to the Radius and casts its shadow from alpha.
- `text_selection`: word-granular selection over the OCR glyphs.
- `color_panel`: `NSColorPanel` for the Custom background.
- `desktop_ui`: the light-palette tokens, easings and shared controls.
- `windows::settings`: the Settings window, the reference for standard
  windows (see "Standard windows"). The System rows over `setup` (probed
  when it opens and whenever it becomes active), the shortcut recorder, After
  capture, the two folders (`Tx::open_folder`: Rune's `native-file-dialog`
  feature) and the updater's row. While a row records, global shortcuts are
  paused and the window's `on_key_capture` takes every key; `stop_recording`
  is the one way out and resumes them.
- `windows::onboarding`: the setup guide, a standard window of four steps
  (Welcome, Permissions, Shortcuts, Done) over `setup`. It opens at launch
  until `onboarded` is saved, which only the last step's button does, and
  from the tray, Settings and a capture refused for lack of permission.
  Grant Access starts a 1.5 s poll of the setup state that ends when access
  is granted or the window closes; "Use These Shortcuts" applies the chosen
  preset and moves on only when every shortcut registered. Return is the
  primary button (`on_key`). What a job brings back is shown by `land`.
- `windows::preview`: the floating capture preview, an overlay the size of
  the card plus an 18 pt gutter, 6 pt inside the bottom-right corner of the
  work area under the pointer (`window_frame`), at `NSFloatingWindowLevel`.
  It never takes the keys or activates ss, and only the card takes the
  pointer. `show` replaces the card on screen and slides the new one in.
  It hides itself 6 s later (`arm`: not while the pointer is on it or its
  file is dragged, and from the full time again afterwards), sliding out
  before the panel hides; `hide` takes it away at once. A click on the
  thumbnail (or Edit) is `actions::open_editor`, Copy text is
  `actions::copy_text` with the chip saying how it went, Show in Finder is
  `Shell::reveal`, and a drag past 3 pt takes the capture's file out
  (`El::drag_out`, with `thumbnail`'s drag image). `Card` is the panel's
  state, `State` its side in `Root`.
- `windows::editor`: the editor, a standard window that resizes, one per
  capture (`editor:<id>`; opening a capture again focuses the window showing
  it). `State` holds every open `Editor` by window key and what they share
  (the rail's history and thumbnails); views and handlers find theirs with
  `cx.window_key()` / `tx.window_key()`. What a job brings back is shown by
  the window's `poll`: the loaded capture, a toast (`notify`), and the style
  saved 400 ms after its last change. Its parts: `stage` (what the window
  shows, the composition's `Placement` on whole device pixels as GPUI drew
  it, and its raster, composited off the UI thread one render at a time with
  whatever changed meanwhile rendered next: call `stage::refresh` after
  changing anything a raster depends on), `panel` (the style controls, the
  colour panel for Custom), `export` (Copy, Save, Save As…, the footer) and
  `rail`, `collage_mode` and `text`.
- `windows::editor::rail`: the editor's recent captures rail (grouping by
  day, thumbnails decoded off the UI thread four at a time, the selection
  ring); ⌘B and
  `editorRail` in `settings.json` show or hide it in every editor. A plain
  click takes the window to that capture, or brings forward the window
  already showing it; a recording is revealed in Finder.
- `windows::editor::collage`: collage mode's pure rules: picks (⌘-click in
  the rail, pick-order badges, at most 4, Esc / plain click / ⌘-click back to
  one), the layout picker and R, and what a stage drag does (swap, split,
  crop) over `compose::collage`'s geometry.
- `windows::editor::collage_mode`: collage mode in the window. Its `State`
  (one per editor) holds the members' images by capture id, read off the UI
  thread with the shimmer on the stage until all are in, the arrangement
  (the default layout for the members' shapes, again whenever they change),
  the Gap slider's value, which is the window's and not saved, and the drag
  on the stage; `Editor::picks` stays in the parent. `Parts` is what
  `stage::Subject::Collage` renders and exports from; a copied or saved
  collage joins the history once per arrangement (`actions::add_image`, from
  `export::keep`). `layer` lies over the composition with one `on_drag`: a
  gap moves its split, a picture pans in its cell or swaps with the cell it
  is dropped on, and a cancelled drag puts the collage back. Every way out
  is the parent's `show_capture`, which takes the image the collage already
  had from `capture_shown`. A member that cannot be read leaves with a
  toast; one that has loaded outlives its capture's file.
- `windows::editor::text`: the editor's text layer, for a single capture.
  Its `State` (one per editor) holds the recognition (`actions::recognize`,
  asked for by `capture_shown`; an answer for a capture the window has left
  is dropped by `Editor::showing`), the selection, the press that may become
  a drag and the highlight, which carries over from capture to capture.
  `layer` lies over the composition: one box per glyph, on the device pixels
  GPUI's layout gave it (`on_device_pixels`), drawn when highlighted or
  selected, and one `on_drag` that selects (a drag from a word, double-click
  a word, triple-click a line). `on_key` takes H, Esc and ⌘C while there is
  a selection, and ⇧⌘C; `panel_section` is the panel's Text section. A
  collage has no text: every way back to one capture is `show_capture`.
- `windows`: what every window shares. `spec` (a `SharedWindowSpec<Root>`
  with `app::on_key` and `closed`), `standard` (`spec` with the fixed size
  and titlebar of `desktop_ui::standard_window`), `open_or_focus` /
  `is_open` / `handle` /
  `close` over one registry of open windows by key (every window is
  single-instance per key) and `Windows` (each window's own `State`, in
  `Root`). `windows::keys` turns a Rune key event into a `Keystroke`:
  `keystroke` by the physical key, for the shortcut recorder, and `shortcut`
  by what the layout types, for a window's own keys (the editor's).
  `windows::test` drives one window by key in tests (`click`, `press`,
  `run`, `presented`, `name`, `says`, `is`).
- `windows::overlay`: what the overlays share (see "Overlays"):
  `full_display` (the `OverlaySpec` of a panel over one whole display, at
  `NSScreenSaverWindowLevel`), `on_display`, `key` (⌘Q) and the test
  runtime.
- `preview`: `ss preview <window> [fixture flags] [-- <rune flags>]`: one
  window on fixture data over a fixture `Root` (temp data folder, `FakeSetup`,
  `FakeShell`, a fixed updater). Each window's `preview(root, &options)` sets
  its fixture state and returns a `preview::Surface`: its spec, or the name
  of the overlay it opened. Live without Rune flags; headless on that
  window with them (`-- --snap out.png`).
- `debug`: `ss debug …` tools, debug builds only.
- `recorder`: one recording at a time over `screencapture -v` (stdin held
  open; SIGINT, then SIGTERM), with a single finalisation path.
- `windows::region`: the record-area overlay, over the whole display under
  the pointer. `select(root, tx, then)` shows it and activates ss (macOS
  shows the crosshair only for the active app); a drag of 8 pt or more,
  Return (the whole display) or Esc / losing the keys (cancel) hides it,
  and `then` gets the `Rect` in global points 180 ms later, once it is off
  screen. `Region` is the panel's state, `State` its side in `Root`.
- `windows::hud`: the capture HUD, an overlay over the display under the
  pointer that takes the keys without activating ss (so the focused app
  keeps focus). `ring` is its pure geometry (segments by angle, the hub dead
  zone, keys 1–6 and Esc, placement, the hover wedge); the disc and the
  legend are `overlay::glass`; `outline` is the click-through accent outline
  around Window's target, an AppKit window of its own on that window's
  display, one level under the panel. `Hud` is the panel's state, `State`
  its side in `Root`. Choosing fades the panel out and only when it is off
  screen (plus 120 ms) runs the existing action. `Place` and `reopen` are
  how Pick window brings the ring back; `elide` is shared with its label.
- `windows::pick`: Pick window, the HUD's third mode. One overlay per
  display (`pick-0`, `pick-1`, …: HUD panels with HUD glass, made the first
  time that many displays are connected and kept) over one `Pick` in `Root`:
  a 28% dim with the highlighted window cut out and outlined, a glass label
  (app icon, name, "title · W × H") on the display showing most of it, and
  the legend on the pointer's display. A `Panel` only draws the `Scene`
  `Root` hands it and reports the pointer and the keys in global points;
  `sync` hands every panel its scene, so they never disagree. `picker` is
  its pure part over one window list (hit-testing, ⇥ / ⇧⇥ cycling, label
  display, the detail line). Click (or Return) captures through
  `actions::capture_window` once every panel has reported itself off screen,
  plus 120 ms; Esc reopens the HUD where it was; the HUD shortcut dismisses
  it, and until a chosen capture has started also drops that. A change of
  displays dismisses it. Its preview draws fixture windows and a flat
  stand-in for the glass, as GPUI's did.
- `updater`: the in-app updater, after `anomalyco/hex`'s. Polls
  `stable.json` on the Latest GitHub release (10 s after launch, hourly, and
  Check for Updates), takes any release that is not the running version
  (versions are never compared), downloads the ZIP through `/usr/bin/curl`
  with its size and SHA-256 checked, unpacks it beside `ss.app` as
  `.ss-update-<version>/`, verifies it against `resources/update-requirement.txt`
  and swaps the two bundles (`renamex_np` `RENAME_SWAP`) on Restart to Update
  or quit. `manifest` is the pure format and client rule, `install` the
  bundle work, `model` its state in `Root` (`Updater`) and the functions
  that start checks and take their results. Only
  builds signed with the release certificate check (`cargo run` and ad-hoc
  bundles never do); `SS_UPDATE_MANIFEST_URL` points one at another HTTPS
  manifest.
- *planned*: `migrate` (Chromium-cache cleanup, deferred).

Keep modules deep. Callers should not coordinate file formats, child processes
or AppKit details. Add a seam only when a second real adapter exists or a
current test needs substitution.

Only the UI layer imports `rune`: `app`, `actions`, `setup`, `preview`,
`updater::model`, `desktop_ui` and `windows`. Everything else is core and
never does; what it hands the UI is plain data (`Rgba`, `Keystroke`) or a
callback (`ActionSender`, `recorder`'s `on_finished`, `color_panel`'s
`on_color`).

## GPUI reference

Every window is on Rune and nothing of GPUI is left in the tree. The GPUI
version is the reference for how a window looked and behaved:
`git show 1894f9c:src/windows/<name>.rs` for Region, Settings, the setup
guide (`onboarding.rs`), the HUD (`hud.rs`, `hud/glass.rs`,
`hud/outline.rs`), Pick window (`pick.rs`), the capture preview
(`preview.rs`) and the editor (`editor.rs`, `editor/rail.rs`), and
`git show 1894f9c:src/drag.rs` for the AppKit drag source the preview used
before Rune's `El::drag_out`.

A new window follows "Standard windows" or "Overlays" below: its module in
`src/windows/`, its `State` in `Windows`, its fixture in `preview`, and its
tests on `app::test::Fixture`.

## Standard windows

Settings, the setup guide and the editor are `SharedWindowSpec<Root>`
windows. `windows::settings` is the reference.

- `State` (a field of `Windows`) is everything the window remembers.
  `open_or_focus(root, tx)` calls `windows::open_or_focus(root, tx, KEY, spec)`
  and, when that opened it, resets `State` and starts its first work.
- `spec()` is `windows::standard(KEY, TITLE, size, view)` plus the window's
  hooks. `standard` gives the fixed size, the 48 pt transparent titlebar, the
  traffic lights at (18, 18), ⌘W / ⌘Q / ⌘H and the registry's `closed`; the
  canvas and the fonts come from `window_frame()` and `app::build`. A window
  that differs (the editor resizes) sets `.options(..)` on the result.
- `view(root, cx)` is `window_frame().child(titlebar(..))` and the body, read
  from `root` alone and built from `desktop_ui`. Give every control a key.
- Handlers are `fn(&mut Root, .., &mut Tx)`. Settings change through
  `Root::update_settings`; a failed write is logged and the value stays.
  What blocks goes through `setup` or `Root::spawn` and comes back as
  another such function.
- The hooks are plain `fn`s on the spec. `on_close` and `on_key` replace the
  ones `windows::spec` set, so a window's own end with `windows::closed` /
  `app::on_key`. `on_key_capture` sees every key before the focused control
  and before `on_key`: it is how a window takes the keyboard for a while
  (return `true` to keep a key). `on_focus(true)` is the window becoming
  active. `on_close` also undoes whatever the window holds outside itself.
- A background job's `Tx` is the app's, not the window's: what it changes
  shows in the window at once, and `tx.animated()` there does nothing. For
  an entrance, keep the result aside in `State` and let the window's `poll`
  move it into place and call `tx.animated()` (`setup::Shown` and each
  window's `land`). An id per open (the guide's `session`) keeps a job that
  outlives its window out of the next one.
- A window with several instances (the editor) has one key each and a map by
  key in its `State`; `cx.window_key()` and `tx.window_key()` say which one
  a view or a handler is for, and a job carries the key it started under.
- `preview(root, &options)` writes the fixture `State` and returns `spec()`.
  It fills in synchronously what the window would wait for, so a headless
  picture never races a job.
- Tests open the window on a `Fixture`, `settle`, and then drive it with
  `windows::test`, or inside
  `runtime.with_window(KEY, |window| ..)`: `presented(key)` for frames,
  `pointer_*`, `key(..)` (handled in the next `frame`), `wheel_xy`,
  `window_focus`, `file_dialog` / `resolve_file_dialog`,
  `accessibility_json` for what a control says. `runtime.state` is `Root`;
  `request_close_window(KEY)` is the close button. After input that starts a
  job, `settle` and frame the window again.

## Overlays

Region, the HUD, Pick window and the capture preview are Rune overlays
(`OverlaySpec<T>`), not `SharedWindowSpec<Root>` windows, and are not in the
window registry. `windows::region` is the reference.

- An overlay has a state of its own, `T`: its view and handlers see `T`,
  never `Root`. `T` holds what is on screen and an `AppHandle<Root>`. The
  module's `State` in `Windows` holds the `OverlayHandle<T>`, the open
  request and anything not `Send` (the caller's `then`).
- `Root` drives the panel through the handle, made on first use with
  `root.app.overlay(|| (spec, T::new(app)))` and kept: `set_display`,
  `update(|t, _| ..)` with the new state, `show` / `fade_in`,
  `request_keys`, `hide` / `fade_out`. An overlay is hidden, never closed.
- A panel that is not a whole display (the capture preview) is placed
  with `set_placement(Some(OverlayPlacement::Rect { .. }))` before each
  show: on `DisplayTarget::Primary` the rect is in `displays`' global
  points, on whichever display, and it is also the panel's size.
- Input is the spec's `OverlayInput`. `All` takes every click on the
  panel. `Regions` takes the pointer only over elements marked `.hit()`
  and lets the rest through to what is under the panel; only then does
  Rune watch the pointer beyond the panel (its tracking area reports no
  exit), so a panel smaller than its display that shows hover
  (`on_hover_change`) uses `Regions`. `KeyPolicy::None` is a panel that
  never takes the keys, whatever is clicked.
- `request_keys` gives a `full_display` panel the keys without activating
  ss: the app in front stays frontmost and never sees them (the HUD).
  Region activates ss as well, for its cursor. Digits and letters reach
  `on_key` as `Key::Text`.
- A fade is the panel's: `fade_in(d)` in place of `show`, and to leave,
  `fade_out(d)` then `after_hidden(|t, _| ..)`, which runs once the panel
  is off screen. `fade_out` stops its input at once. What must not start
  under the panel (a capture) waits for that report, then a `Root::after`:
  see `hud::close` and `hud::hidden`.
- A show settles whatever is mounted, so an entrance starts from
  `after_presented`: the state changes there and the element's own motion
  (`scale_motion`, `offset_motion`) plays it (`Hud::reveal`, Region's hint).
- Glass is `overlay::glass(shape, radius)`: the native material under the
  element, following its place, size, scale and the panel's fade. At most
  four pieces show per panel. Anything else native (the HUD's outline) is
  an AppKit window owned by `State` and driven from `Root`.
- Several panels over one state (Pick window, one per display): the state
  is in `Root`, not in any `T`. Each panel has a name of its own and holds
  only the scene `Root` last handed it, in its own points, with the display's
  origin so it can report in global ones. Everything that changes the state
  ends in one function that hands each panel its new scene (`pick::sync`,
  which skips the ones that did not change). One panel has the keys. Leaving
  fades every panel and waits for each one's `after_hidden` report before
  what follows (`pick::finish`, `pick::hidden`).
- Under glass, the material and its frost are below everything the panel
  draws. Content written on glass that must stay above a dim is raised
  (`El::raise`), and the glass element itself comes before the dim.
- A `Shape` fill with a hole (`fill_svg_with`, even-odd) is not drawn at all
  if the hole touches or crosses the outer contour: make the outer contour
  reach past the hole (`pick::dim_edges`).
- `T` reports with `app.update(move |root, tx| ..)`, sending `Send` data
  only (the request id and the result). Every open gets an id and `Root`
  ignores reports that carry another: hiding a key overlay runs its
  `on_focus(false)`, and a hidden panel still delivers what was queued.
- Timers and whatever follows the panel leaving the screen run in `Root`
  (`Root::after`), holding a `Root::job()` so tests can `settle`. A timer
  nothing waits for (the preview's auto-hide) holds none: its tests give it
  a short time and frame the app until it fires.
- Replacing what a panel shows without an exit: the update that sets the
  new state calls `tx.settle()`, so the old element unmounts at once even
  mid-exit (`preview::Card::show`). A commit that should play an entrance
  or exit calls `tx.animated()`: the handle's updates are not input.
- A file dragged out of a panel is `El::drag_out` with a `DragItem`
  (`.file(path)`, `.image(DragImage::png(..).size(w, h))`): a real file
  URL, copy only, the image centred under the pointer. A press released
  before `drag_threshold` still runs `on_press`; a drag does not. Rune
  takes the pointer off the element when the drag starts, so keep "being
  dragged" in `T` between `on_drag_start` and `on_drag_end`. In a headless
  runtime `take_drag_out()` is the drag that would have started.
- An overlay that takes keys calls `overlay::key` first in its `on_key`
  (⌘Q). Quitting needs nothing else: the panels go with the process.
- `preview(root, &options)` opens the overlay on fixture state, without
  keys or activation, and returns `Surface::Overlay { name, display }`;
  `display` is the size a headless run draws it at.
- Tests build `T` and its view with `overlay::test::runtime` beside a
  `Fixture` runtime: drive the first with `pointer_*` and
  `overlay::test::press`, then `frame` / `settle` the second, which runs the
  reports. The handle in a fixture's `Root` never connects, so a test says
  what the handle would have (`hud.update(|hud, _| hud.hidden(request))`).
  `Runtime::system_materials()` is where the glass is. Setting the
  runtime's `on_key` to the overlay's and sending `key(..)` routes a key as
  the panel does (Tab reaches `on_key` before focus traversal). For several
  panels see `pick::tests::Rig`.
- Colours over a transparent panel follow what GPUI drew, which added
  alphas: see `region::hint`.

## Invariants

- The data folder layout is the Electron app's, so its users upgrade in
  place. Never delete anything in the real `~/Library/Application Support/ss`. Tests and
  development runs use temp dirs via `SS_APPLICATION_SUPPORT_DIR`. `status`
  and other read-only commands must not write to the data folder.
- `settings.json` keeps Electron's field names, defaults, key order and
  2-space pretty JSON (whole numbers without `.0`) so either app can read it.
  Decoding is lenient per field: an invalid or missing field falls back to its
  default. `repair_shortcuts` runs on every load and persists only when it
  changed something. Saves are atomic (temp file + rename).
- ss is an accessory app at all times: no Dock icon, even with a window open.
  Closing the last window keeps the process running; ⌘Q quits.
- Shortcut defaults and presets, accelerator rules, file names and
  locations, pruning and afterCapture modes match the Electron app; change
  them only deliberately.
- Blocking work (child processes, OCR, image encode/decode, compositing) runs
  off the UI thread through `Root::spawn`, never on it. Small settings writes
  may stay synchronous.
- Debug subcommands are gated by `cfg!(debug_assertions)`, except hidden
  internal commands the app spawns itself.
- Development must not change system state: never write the screenshot
  hotkeys, register login items, call `CGRequestScreenCaptureAccess` or open
  System Settings outside a deliberate manual test. Previews and tests use
  `FakeSetup`.
- The release signing key (`scripts/signing-cert.sh`) never enters the repo.
  `resources/update-requirement.txt` pins its certificate: changing it, or
  signing releases with another key, strands every installed copy unless
  done as `docs/releasing.md` describes.
- Native callbacks (Carbon hotkeys, status-item targets) only send an
  `Action` through an `ActionSender`; the UI thread performs it
  (`AppHandle::update` → `actions::perform`).
- Everything a quit owes is in `Root::shut_down`. A live `App::run` ends
  inside AppKit's terminate, so code after it never runs.
- Tests and previews never touch the clipboard, Finder or notifications:
  they run on `FakeShell`.

## UI conventions

- Every window builds from `desktop_ui`: `window_frame`, `titlebar`, `section`,
  `card` / `divided_card`, `settings_row` / `compact_row`, `row_description`
  / `row_path`, `button`, `link_button`, `shortcut_field`, `kbd`,
  `key_caps`, `segmented`, `switch_toggle`, `status_pill`, `hint`, `slider`,
  `toast`, `rise_in`, `Symbol`, and for a guide `step_title`, `step_button`,
  `quiet_button`, `option_card`, `badge`, `symbol_tile`, `shortcut_row`,
  `card_copy`, `centered_copy`, `pop_in`, and for the editor `side_pane`,
  `titlebar_toggle`, `swatch`, `color_dot`, `shimmer`, `thumbnail_ring`,
  `count_badge`, `layout_tile`, `drop_target`, `carried_veil`,
  `button_with` (a button that toggles, is disabled or fills its row),
  `pulsing_copy`, and over an
  image (the capture preview)
  `image_chip`, `play_badge`, `image_round_button`, `image_button` in an
  `image_button_row`. Do not add ad-hoc headers, rows,
  colours or widths in a window; extend `desktop_ui`, with a test.
- Use the ss light palette in `desktop_ui` (canvas, stage, panel, line, ink,
  ink-soft, muted, accent, accent-soft), not HEX's dark one.
- Standard windows are built with `windows::standard`
  (`desktop_ui::standard_window` over `windows::spec`): fixed size, 48 pt
  titlebar, traffic lights at (18, 18). The view's root is `window_frame()`
  (the canvas), with `titlebar(..)` as its first child. The font families
  are the app's, named once in `app::build`. See "Standard windows".
- Windows are opened with `windows::open_or_focus`, which focuses the one
  already open under that key.
- A scrolling body is a `col()` with `.grow(1.0).min_h(0.0).scroll(..)` and
  its padding on itself: the padding scrolls with the content.
- Text does not inherit. Every text element goes through `label(..)` or
  `font(size, weight)` and names its colour; a bare `text(..)` is Inter at
  Rune's defaults. `font` carries GPUI's line height (size x phi).
- Text is one line until `.wrap()`, and it only wraps where it has a width:
  in a `col()` (children stretch), or in a `row()` with
  `.grow(1.0).min_w(0.0)`.
- Nothing shrinks by default. Text beside a fixed control gets
  `.grow(1.0).min_w(0.0)` (wrapping) or `.grow(1.0).truncate()` (one line);
  the control then never moves. There are no auto margins: push items apart
  with `justify_between()` or `spacer()`.
- An element's direction is fixed when it is made (`row()` / `col()`; `el()`
  is a row). `card()` is a column; a card laid out as a row holds a `row()`.
- Borders take no layout space. A divider that GPUI drew as a 1 pt border is
  a 1 pt element (`divided_card` does this), and a control whose GPUI border
  took room adds it to its padding (`shortcut_field` while recording).
- GPUI rounded a text's width up to a whole point; Rune keeps the fraction.
  A control that hugs its label can be up to 1 pt narrower than GPUI's.
- Rune animates colour, layout and presence by default; `window_frame()` turns
  that off for the window. A subtree that moves sets `.animated_changes()` and
  its own curve: `tween(DURATION, ease_out_soft())` wherever Rune takes an
  `Anim`. Colour changes only take springs: `.motion(Spring::new(seconds, 0.0))`.
- Entrances and exits only play in commits caused by input in that window,
  or whose handler in that window called `tx.animated()`. `Root::spawn` and
  `Root::after` hand their callbacks the app's `Tx`, which no window
  follows: land such a change in the window's `poll` and call
  `tx.animated()` there. `rise_in` is the standard entrance. It turns
  changes back on for what it wraps: put `.instant_changes()` on the content
  inside, or everything in it fades and slides.
- GPUI's entrances moved a top margin, so content centred under one travelled
  half of it: `rise_in_by(.., 4.0)` for a centred step.
- Centred copy that wraps goes through `centered_copy`: GPUI centred a
  wrapped line with the space it broke at.
- `opacity` fades an element's own paint, not its children's. Dim a control
  by its colours (`alpha(..)`), as `switch_toggle` does.
- `Color` holds linear light. Name colours with `rgb` / `alpha` and blend with
  `mix_color`; never do arithmetic on the fields.
- Later box shadows paint over earlier ones. `drop_shadow` takes the GPUI
  numbers and doubles the blur (GPUI's was sigma, Rune's is CSS's).
- Controls are focusable and show a 2 pt accent ring for keyboard focus only.
  Give every control a `key`, and a `role` and `label` through the kit.
- Motion uses `desktop_ui::ease_out_soft` / `ease_spring` and the duration
  constants there.
- Headless snapshots draw no native layers: glass is Rune's flat near-white
  stand-in (the HUD's hover wedge, white on it, barely shows), and the HUD
  outline and the traffic lights are missing from `capture-preview.sh`
  output.
- Layout behaviour that matters gets a headless test (`app::test::Fixture`,
  or `App::headless_runtime` for `desktop_ui` alone): read frames with
  `presented(key)`, drive it with `pointer_*` and `key(..)`, step time with
  `frame(seconds)`. A window on a `Fixture` is driven inside
  `runtime.with_window(KEY, ..)`; the fixture's own runtime is the app's
  unopened primary window.
- One direct line of copy per control.

## Commands

All cargo commands need `export PATH="$HOME/.cargo/bin:$PATH"`.

```sh
cargo run -- status
SS_APPLICATION_SUPPORT_DIR=$(mktemp -d) cargo run -- app
cargo run -- debug displays
cargo run -- debug windows --all
cargo run -- debug capture-screen
SS_APPLICATION_SUPPORT_DIR=$(mktemp -d) cargo run -- debug capture-window --delay 3 --out /tmp/window.png
cargo run -- debug parse-accelerator "Shift+Command+4"
cargo run -- debug setup-state
cargo run -- preview settings --failed                       # live window, ends when closed
cargo run -- preview settings -- --snap /tmp/ss-settings.png # headless; also --size WxH, --at S, --tree out.json
cargo run -- preview settings -- --list-windows
scripts/capture-preview.sh /tmp/ss-settings.png settings --scroll bottom
scripts/capture-preview.sh /tmp/ss-onboarding.png onboarding --step shortcuts --failed
scripts/capture-preview.sh /tmp/ss-preview.png preview --hover
scripts/capture-preview.sh /tmp/ss-region.png region --drag 400,300,480,320
cargo run -- debug ocr capture.png --compare capture.ocr.json
cargo run -- debug compose capture.png --out /tmp/export.png
cargo run -- debug collage a.png b.png c.png --layout 1+2 --out /tmp/collage.png
cargo run -- debug record-screen --seconds 3 --out /tmp/test.mov   # delete afterwards
cargo run -- debug poster /tmp/test.mov --out /tmp/poster.png
scripts/capture-preview.sh /tmp/ss-editor.png editor --highlight
scripts/capture-preview.sh /tmp/ss-editor-rail.png editor --rail
scripts/capture-preview.sh /tmp/ss-editor.png editor --image window.png
scripts/capture-preview.sh /tmp/ss-editor-collage.png editor --collage 3
scripts/capture-preview.sh /tmp/ss-hud.png hud --hover window
scripts/capture-preview.sh /tmp/ss-hud.png hud --hover window --no-window
scripts/capture-preview.sh /tmp/ss-pick.png pick-window --hover 2   # 1 (front) to 3, or --no-window
scripts/bundle.sh   # target/release/ss.app, the DMG and the update ZIP (ad-hoc)
scripts/manifest.sh 0.2.0 target/release/ss-0.2.0-arm64.zip target/release/ss-0.2.0-arm64.dmg
scripts/capture-preview.sh /tmp/ss-settings.png settings --scroll bottom --update 0.2.0
cargo fmt --check
cargo clippy --all-targets --all-features -- -D warnings
cargo test
git diff --check
```

Dependencies are optimised in the dev profile (`[profile.dev.package."*"]`):
image work is unusably slow unoptimised. Rune builds on stable Rust and ships
its Metal shaders precompiled, so building needs no Metal compiler. A first
build of Rune takes several minutes. Its `native-file-dialog` feature is on
for the folder picker in Settings.

`scripts/capture-preview.sh` renders headless (no window, no focus), so
native layers under the content (the HUD's glass, the window outline) are
not in its pictures. A headless-runtime test:

```rust
let mut runtime = crate::app::test::Fixture::new().runtime();
runtime.update(|root, tx| actions::perform(Action::OpenLast, root, tx));
crate::app::test::settle(&mut runtime); // until every Root::spawn has landed
```

## Release identity

- Bundle identifier `dev.sztuczka.ss`, product name `ss`, executable `ss`.
- `LSUIElement` (no Dock icon) and `LSMinimumSystemVersion` 15.0, arm64 only.
- The data folder name stays `ss`.
- `scripts/bundle.sh` builds `target/release/ss.app`,
  `ss-<version>-arm64.dmg` and `ss-<version>-arm64.zip`: ad-hoc signed, or
  with `SS_SIGNING_P12` signed with ss's self-signed release certificate. The
  version comes from `Cargo.toml` only.
- `scripts/release.sh X.Y.Z` bumps the version, commits, tags `vX.Y.Z` and
  pushes; `.github/workflows/release.yml` signs with the
  `SS_SIGNING_CERTIFICATE` secrets, writes `stable.json` and publishes the
  GitHub release as Latest, which installed copies then update to. See
  `docs/releasing.md`.
- Developer ID signing and notarization are deferred.
