# CLAUDE.md

This file provides guidance to Claude Code (claude.ai/code) when working with code in this repository.

## What this is

A [Galileo](https://github.com/Maximkaaa/galileo) map widget for [iced](https://iced.rs) 0.14. Native targets only — galileo spawns background work on `tokio`, which this crate sets up itself; wasm would need `wasm-bindgen-futures`.

**This crate is the bridge and nothing else**: the widget, the event translation and the `iced_wgpu` primitive. Anything an application would own — the viewer binary, coordinate-system readouts, parsing — lives in the sibling `../map_view` crate, which depends on this one. Keep it that way: new code here needs a reason to be in a library about rendering galileo inside iced.

`docs/galileo-iced-plan.md` is the design document. §4 (pitfalls) and §7 (what the implementation turned up) explain why most of the non-obvious code is shaped the way it is — read them before changing the render path or the dependency setup.

## Commands

```sh
cargo run --example many_pins                    # the widget under a thousand pinned children
cargo run --example features                     # feature layers: 2000 clickable, draggable points and a polygon, Shift+drag box selection
cargo run --example controls                     # rebinding map actions, keys, double click, a static mode
cargo test                                       # gesture recognition, bindings, view arithmetic (src/controls/), feature dragging (src/interaction.rs)
cargo test --lib a_drag_starts_changes_and_ends  # a single test
cargo run --example screenshot -- /tmp/map.png   # renders, reads the frame back through iced::window::screenshot, writes a PNG
cargo clippy --all-targets
```

The screenshot example is the real verification path for anything touching rendering: it captures what the map primitive actually drew into iced's frame (through wgpu), not an OS screen grab. It waits 10s for tiles, then exits.

## Build constraints

- `galileo` is a **git dependency** pinned to a rev in `Cargo.toml`. It was a path dependency on a sibling `../galileo/galileo` checkout; that checkout is still handy to read galileo's internals against, but it is no longer required to build. Bumping the rev is a deliberate act: §7 of the design doc and the `Projector` tests exist because galileo's internals move.
- `rust-toolchain.toml` pins **stable**: `font-kit` → `pathfinder_simd` only takes its broken `core::intrinsics::simd` path on nightly.
- **Never add `[patch.crates-io]` for wgpu.** galileo and `iced_wgpu` 0.14 both want `wgpu ^27.0` and unify on the registry version by themselves. Forcing another version resolves two incompatible wgpu crates, making `Device`/`Queue`/`TextureView` distinct types across the two halves of the integration. There is a comment in `Cargo.toml` saying so; an earlier revision made this mistake.

## Architecture

One job each:

- `src/state.rs` — `MapState`, the shared `Arc<Handle>` handle users keep in their app state.
- `src/widget.rs` — `MapWidget`, layout and iced-event → galileo-event translation.
- `src/pipeline.rs` + `src/blit.wgsl` — the `iced_wgpu` custom primitive and the blit shader.
- `src/feature.rs` — `LayerState`, `MapFeature`, `HitArea` and hit testing against galileo's `FeatureLayer`.
- `src/symbol.rs` — the crate's own `Symbol` trait (draws *and* reports a hit area), its impls for galileo's built-in symbols, `WithHitArea` and `ImageSymbol`.
- `src/interaction.rs` — `Features`, the per-layer handlers, the type-erased dispatch the widget holds, and `Grab` (the feature-drag state machine).
- `src/controls/mod.rs` — `Pan` / `Rotate` / `Tilt` / `Zoom` / `Select` (+ `Selection`), `Binding`, `MapAction`, `ViewLimits`, and the view arithmetic each action applies.
- `src/controls/input.rs` — the public `input` module: the `Motion` / `Scalar` / `Trigger` kinds, the input types and their adapters.
- `src/controls/recognizer.rs` — the gesture `Recognizer` and its `Recognized` events.

### Rendering: offscreen then blit

Galileo renders into its own texture in `Primitive::prepare`, and `Primitive::draw` blits that texture into iced's render pass with a 3-vertex fullscreen triangle. `Primitive::render` is deliberately **not** implemented.

This indirection is mandatory: `WgpuRenderer::render_to_texture_view` opens its own render pass that `LoadOp::Clear`s the whole target and resolves MSAA from an internal view sized to the renderer. Pointed at iced's surface it would erase the rest of the UI. In `draw`, iced has already set the viewport and scissor to the widget bounds, so clip-space coordinates land exactly on the widget.

Other invariants in this path:

- The renderer is created with `new_with_device_and_texture`, reusing iced's device and queue — one GPU context, no readback.
- **Do not call `set_target_format`.** In offscreen mode galileo's resolve texture is hardcoded `Rgba8Unorm` while the multisample view follows `target_format`; setting one without the other desynchronizes them.
- `WgpuRenderer::resize` recreates the target texture, so the `TextureView` **and** the bind group pointing at it must both be rebuilt after every resize.
- Galileo writes display-encoded colours into a linear texture, so the blit shader picks `fs_srgb` vs `fs_passthrough` based on `format.is_srgb()` at pipeline creation. Getting this wrong gives a washed-out map.
- `BlitPipeline` is shared across every `MapPrimitive` instance (iced keys pipelines by primitive `TypeId`), so it holds only the pipeline, layout and sampler. Per-map GPU state lives in `MapState`.
- Sizes: `map.set_size` is **logical**, `renderer.resize` is **physical**, `with_dpi_scale_factor` ties them together, and galileo's pointer coordinates are logical and widget-relative. A mistake here shows up as a map offset or zoomed by the HiDPI factor (2× on macOS).

### Pinned overlays

`MapWidget` is a container: `push` / `push_anchored` attach iced elements to geographic positions, kept in two parallel vectors (`pins` holds position + anchor, `children` holds the elements). They are parallel because `Tree::diff_children` and `overlay::from_children` both want a plain `&[Element]`.

The bridge is `state::Projector`, galileo's own geo → screen transform with the loop-invariant parts lifted out of it, and `project(view, position)` for one-off use. Because this crate sets the map's size in *logical* pixels, the projection already comes out in iced's layout coordinate space — no conversion. Things to know about it:

- **`MapView::map_geo_to_screen` is not usable in a loop.** Per call it boxes a fresh CRS projection (`Crs::get_projection`) and rebuilds the whole 4×4 perspective chain (`map_to_screen_center_transform`). `Projector` does both once per view: 151 ns → 20 ns per position, measured over 25 000. `layout` builds one per frame; `MapState::projector` is the same thing for applications deciding which of their markers are on screen.
- `Projector` therefore **restates galileo's arithmetic**, and `state::tests::the_projector_agrees_with_galileo` is what notices if galileo's chain changes. It also rejects `w <= 0` outright, which galileo does not: `map_to_screen` divides by `w` unsigned, so a position behind the camera on a tilted map comes back mirrored in front of it, and `map_geo_to_screen_clipped` only drops the mirrored points that happen to land outside the viewport. Relatedly, galileo's `screen_point_visible` is inverted — it returns `true` when the point is *outside* the bounds; the test in `Projector::project` is spelled the right way round rather than copied.
- `layout` projects against `view.with_size(laid_out_size)`, not the map's own size. `prepare` only learns about a resize after layout has already run, so using the map's size would place every pin where it belonged on the previous frame. `with_size` returns a new `MapView`, so this reads shared state without mutating it.

Pins that don't project are parked past the bottom-right corner rather than dropped, and they keep the node they laid out. Both halves matter: `operate` and `overlay` still visit them, and a widget indexes into its own node unconditionally (`button` does, in four places), so a blank node would panic. Parking is also what makes them *recognisable* — `draw`, `update` and `mouse_interaction` skip any child whose bounds don't intersect the map, which is a cheap rectangle test rather than a side table of visible indices. `update` only skips **positional** events that way: keyboard and window events, and button/finger releases, still go to every pin, or a focused off-screen `text_input` would go deaf and a button panned away mid-press would come back stuck.

`update` walks children in reverse (topmost first), returns on `shell.is_event_captured()`, and calls `cursor.levitate()` when a child reports a non-`None` mouse interaction — the same arrangement as `iced_widget::stack`. That levitation is what stops a click on a pinned button from also starting a pan; it costs nothing because the map reads `cursor.is_over` afterwards. `draw` wraps children in `renderer.with_layer(bounds, ..)` so a pin near the edge can't paint over the rest of the UI, and `overlay` forwards to `overlay::from_children` so menus and tooltips escape that clip.

`MapWidget` therefore carries `<'a, Message, Theme, Renderer>` with `iced::Theme` / `iced::Renderer` defaults. Inference covers `MapWidget::new(state).into()`, so callers rarely name them.

### Feature layers

`MapState::add_feature_layer(features, symbol)` takes an iterator of `MapFeature`s, puts geometry on the map through galileo's `FeatureLayer` and returns a `FeatureLayerKey<T>`; `MapState::feature_layer(key, |layer| ..)` reaches its features, and `MapWidget::features(Features::new(key).on_event(..))` attaches the layer's one handler in `view`. `docs/feature-layers-plan.md` is the design doc and records the decisions behind the API.

The shape is driven by wanting thousands of interactive icons to stay affordable:

- **One handler per layer, not per feature or per event kind**: `Features::on_event` takes a closure over `FeatureEvent` (`Pressed`, `Released`, `Clicked`, `Entered`, `Exited`) — plus `on_double_click`, a separate handler — returning `Option<Message>`, and is told the `FeatureId`. One boxed closure per layer instead of thousands rebuilt every `view()`. Features needing different behaviour go in their own layer. Per-feature *appearance* needs no per-feature symbol: `Symbol::render` is handed the payload, so one symbol branches on it.
- **The map owns the layer.** `LayerState<T>` implements galileo's `Layer` itself and sits in the map's `LayerCollection`, inside the map's mutex — there is no handle and no lock of its own. The mutex cannot go: `MapPrimitive` holds a second `Arc` to the map and renders from it, so `&mut App` in `update` is not exclusive access to the map. That lock is uncontended (iced runs on one thread), so the cost is re-entrancy, not time — see the handler paragraph below.
- **Layers are found by key, through a downcast scan** (`feature::find_layer` / `find_visible_layer`). `LayerCollection` addresses layers by index and indices shift, so each lookup downcasts every layer to `LayerState<T>` and compares its `LayerKey`. One pass over a handful of layers; it stays correct when the app rearranges galileo's layers through `with_map_mut`, and a layer removed that way simply answers `None`.
- `FeatureLayerKey<T>` is the untyped `LayerKey` plus a `PhantomData<fn() -> T>`, so a key of the wrong payload type is a compile error. Its traits are implemented by hand, because derives would bound `T`. `LayerKey` is a `usize` from one process-wide `AtomicUsize` counter: lock-free, never reused, so a key outlives its layer harmlessly and never matches a layer of another `MapState`. `remove_feature_layer` therefore has no bookkeeping to undo. It cannot return the layer: galileo hands it back as `Box<dyn Layer>`, which has no `into_any`.
- A **hidden** layer (`MapState::set_layer_visible`) is skipped by hit testing, not only by rendering.
- `MapFeature::data` is a plain `T`. A payload that handlers put into messages is meant to be stored as `Arc<X>`, so `hit.data.clone()` is a refcount bump; the crate used to wrap this in its own `Shared<T>` enum and no longer does.
- `FeatureDispatch` (in `interaction.rs`) erases `T`: the widget holds every attached layer in one `Vec<Box<dyn FeatureDispatch<Message>>>`. `Features<T, _>` is its only implementor, once per `T`.
- The widget remembers the layer a hover or press landed on by `LayerKey` — handed out when the layer is created — never by its index in that vector, which is rebuilt every `view()`. A stale index would point at the wrong layer or past the end.
- `LayerState::modify(id, ..)` calls galileo's `update_feature`, which resets one render bundle. **`update_feature` does not request a redraw**, so every mutating method sets `LayerState::dirty`, and `MapState::feature_layer` requests a redraw after the closure only if it was set. Requesting one unconditionally would make every read-only visit cost a frame.
- `add_feature_layer` returns **no ids**. Ids reach the application only inside messages and come back through `feature_layer`. Features are tagged with their own id after insert (`MapFeature::id`). Symbols do **not** see it: the crate's `Symbol<T>` receives only the payload, so a symbol that needs per-id state must find it through the payload.

Things galileo's docs get wrong, which the code works around:

- `FeatureLayer`'s doc claims the store can hide features. It cannot; `LayerSymbol` adapts the application's symbol to galileo's trait and draws nothing for a hidden one. A hidden feature keeps its id and its place.
- The store is not pluggable (`FeatureLayer::new` always builds a `VecFeatureStore`, field private). So ids are galileo's to assign, and `remove` reindexes — removing many features one at a time is quadratic. Measured impact unknown; prefer `set_hidden`.
- `ImagePointSymbol` keeps its image, offset and scale private with no accessors, so nothing can ask an icon how big it is. `ImageSymbol` in this crate keeps the decoded size and reports it as its hit area. Its rectangle mirrors `render_bundle::screen_set::new_from_marker`: `anchor` is a *fraction* of the image size, and galileo's marker space is y-up while iced's is y-down.

#### Hit testing

galileo's `Symbol` only has `render`, so nothing could ask it what it drew. This crate therefore has **its own `Symbol<T>` trait** — `render` plus `hit_area(&T) -> HitArea` — and `add_feature_layer` requires it. The hit area comes from the same settings that draw the feature, so it cannot drift; and since both methods see the payload, a symbol that draws selected features bigger reports a bigger hit area too.

The trait is handed **only the payload**. The rest of the feature stays with the layer: `LayerSymbol<T>` is the one galileo-facing `Symbol<MapFeature<T>>`, which reads the feature's `hidden` flag, skips hidden features, and passes `&feature.data` to the application's symbol. Hit testing does the same, and asks for the hit area only after the feature's own `with_hit_area` override and its `hidden` flag.

- `HitArea` is a radius for points, a rectangle for icons, or the geometry within a tolerance (half the width for a line; zero means a polygon's fill).
- The symbol reports what is **drawn**; the layer pads it with `hit_tolerance` (`LayerState::set_hit_tolerance`, default `HIT_TOLERANCE` = 3 logical px) so small dots and thin lines stay clickable. A `HitArea` set on one feature with `MapFeature::with_hit_area` wins over the symbol and is used **exactly**, unpadded.
- galileo's `CirclePointSymbol` (`size` is the diameter), `SimpleContourSymbol` (`width`) and `SimplePolygonSymbol` (`stroke_width`, `stroke_offset`) expose their sizes, so they implement the trait here. Symbols that keep theirs private (`ImagePointSymbol`, `ArbitraryGeometrySymbol`) go through `WithHitArea(symbol, area)`.
- galileo's `FeatureLayer` has no getter for its symbol, so the symbol is an `Arc<dyn Symbol<T>>` shared between `LayerSymbol` (what galileo draws with) and `LayerState::symbol` (what hit testing asks). `set_symbol` must replace both.
- **Hit testing replicates a galileo HiDPI bug** (`HitArea::as_drawn_by_galileo`, applied only to symbol-reported areas). Pixel-sized geometry in galileo's *world* render set — circle points, line widths, polygon strokes — gets `dpi_scale_factor` applied twice: once when the geometry is built (`world_set.rs`: `radius * self.dpi_scale_factor`, `paint.width * self.dpi_scale_factor`), and again in the `map_ref` shader, whose `resolution` uniform is `MapView::resolution()` (`render/wgpu/mod.rs`), itself multiplied by `dpi_scale_factor` (`view.rs`). The projection uses the stored resolution with the logical size, so such shapes are drawn `scale²` times their stated size in logical pixels — 4× on a 2× display. Hit testing scales `Point` radii and `Geometry` tolerances by `scale²` to match. `Rect` is not scaled: images and text use the *screen* render set, whose shaders divide by the physical target size and draw correctly. Per-feature `with_hit_area` overrides and the tolerance are logical pixels and not scaled either. galileo-egui uses the same logical-size setup, so it would draw the same oversized circles. **When galileo fixes this (bumping the rev), delete the scaling**, or HiDPI hit areas become `scale²` too large; `symbol_hit_areas_follow_galileos_double_dpi_scaling` is the test to flip.

- Points and rectangles are tested in **screen space** through `Projector` — the 20 ns per position is what makes scanning a few thousand features per mouse move affordable. Geometry is tested in **map space**: the cursor goes through `screen_to_map` once per event (lazily, in `HitContext`, so a layer of points never pays), and each geometry is projected into the map CRS once and cached on the feature, keyed by `Crs` so a CRS change rebuilds rather than going stale. A bounding-box test rejects most candidates first.
- Hit testing needs `&mut` access, because filling that cache mutates the feature. `dispatch_features` takes the map lock **once per pointer event** for the hit test and every handler together, through `with_map_mut_silent` — silent because filling a cache must not request a redraw, or an idle map would repaint on mouse moves.
- Features are scanned forward keeping the **last** match: they are drawn in insertion order, so the last one to cover a point is the one the user sees. Scanning forward avoids collecting the store into a reversible iterator.
- `FeatureDispatch::hit` returns `None` outright when no handler and no `interaction` is set, which keeps a purely decorative layer off the pointer path.
- Hit testing projects against `view.with_size(bounds)`, not the map's own size, for the same reason `layout` does.

#### Box selection

`MapState::features_in(key, rect)` returns the ids of the visible features whose hit area **touches** `rect` (widget-local logical px), in drawing order — `LayerState::in_rect`. It uses the same `hit_area` as clicking (symbol area, padding, `with_hit_area` override, HiDPI scaling), so what a box selects is what a click would hit. Points and rects go through `Projector::project_unclipped`, not `project`: a dot just past the viewport edge whose radius reaches into the box still counts, but positions behind the camera are still rejected. Geometry is tested **in screen space** here (unlike click hit testing): the cached map-CRS projection goes through `Projector::map_to_screen`. It counts when a vertex is inside the box (grown by the tolerance), when an edge crosses it (Liang–Barsky), or, for a polygon, when the box centre is inside the fill (even-odd, so holes are holes). Vertices behind the camera break a line, and a polygon with any vertex behind the camera skips the fill test. It locks the map, so it must not be called from a feature handler; the `state::tests` cover it end to end.

#### Feature events

`update` dispatches features after the pinned children and **before** the map: pins draw over the map primitive so they stay on top, and a pin that levitates the cursor hides the feature underneath exactly as it hides the map.

A press on a feature is **not** captured and does not levitate the cursor — unless its layer is draggable with that trigger (see "Dragging" below). A feature only claims the gesture at release, once it turns out to have been a click rather than a drag — so dragging from a feature pans and a wheel over one zooms. The cost is that a click may move the map by up to `CLICK_DISTANCE`, the same trade `on_click` already documents. A layer claims the click by returning `Some` for `FeatureEvent::Clicked`; then `publish_click` suppresses the widget's own `on_click` so one gesture yields one message. This is why press tracking was split out of `track_click` into `track_press` + `publish_click`: both halves need the same notion of what a click is, and the feature dispatch has to read the press before the release consumes it.

Double clicks have their **own handler**, `Features::on_double_click`, and setting it is what makes the widget **wait**: a click on such a layer is held in `WidgetState::pending_click` for `DOUBLE_CLICK_WINDOW` (200 ms — shorter than iced's 300 ms because every single click on that layer pays it as latency). A second click on the same feature with the same button within the window and `DOUBLE_CLICK_DISTANCE` (6 px, iced's) runs only `on_double_click`; the first click is never reported. Otherwise `Clicked` goes out when the window closes: holding a click calls `shell.request_redraw_at(deadline)`, and `update` flushes it on that `RedrawRequested` (`flush_due_click`) — one wake-up, idle CPU stays 0%. Any release that is not a feature click, or a click this one does not complete, flushes a held click immediately. Layers without `on_double_click` report clicks at once.

- iced's `mouse::Click` is **not** used: it only labels clicks as they happen, with a hardcoded 300 ms, and cannot hold one back.
- The pending click lives in `Controls`, **not** on `Features`, which is rebuilt by every `view()`.
- A held click is **claimed up front** (the widget's `on_click` stays quiet), because whether `on_event` would answer `Clicked` is not known until the window closes. The second half of a double click is claimed too.
- The held click is reported with the cursor and button of its release, against the view at flush time.

Hover is `Entered` / `Exited`, edge-triggered — only when the feature under the pointer *changes* — so a tooltip application is not woken by movement across one feature, matching how `publish_cursor` reports departure once. Moving straight from A to B is `Exited(A)` then `Entered(B)`. `Exited` carries only the id, so it needs no lock and still fires for a feature that was removed. On touch it follows a held finger, since there is no hover without contact.

Hover is not hit-tested on pointer moves while the map is being dragged (the cursor shows `Grabbing` throughout, even over a feature); it catches up on the first move afterwards. `mouse_interaction` reads `WidgetState::hover` instead of hit-testing again, which would double the cost of every mouse move.

#### Dragging

`Features::draggable(input)` (`impl Into<MouseInput>`, modifiers exact, plus one finger) makes a press on a feature **grab** it. The app is told and moves the geometry itself — the crate has no move helper, by design: snapping, constraints and refusal are the app's. Things to know:

- The grab is taken **at press**, in `dispatch_features`, as `WidgetState::grab: Option<interaction::Grab>`. The recognizer is then handed `Context::grabbed` and records nothing for the press (no `MouseDrag`, no finger), so the map cannot pan, pinch, or count it toward a map click / double click. Focus still moves. While a feature is held, other buttons and fingers are ignored by the map as well; only a *first* finger grabs (`Recognizer::touching`).
- `Grab` is shell-free and unit-tested: same `DRAG_DISTANCE` and running-maximum travel as `MouseDrag`, so a press is a feature drag exactly when it would have been a pan. Within the threshold it stays a click and the ordinary release path (`Clicked`, double click, `on_click`) is untouched; past it, `DragStarted` and the first `Dragged` go out together, then `Dragged` per move, `DragEnded` on release at the last position.
- `track_grab` runs **before** `dispatch_features`, so a release reports `DragEnded` before `Released`, and the hover skip there (an active grab, like a pan, does not hit-test moves) already sees the grab gone.
- Moves are read from the **raw event position** minus the bounds origin, not `cursor.position_in`: a pin under the pointer levitates the cursor and the pointer may leave the widget, and neither should drop the feature. A second press of the held button ends the grab — its release was lost outside the window, the same assumption the recognizer makes.
- Events carry **absolute** positions (`FeatureDrag { hit, start, start_position }`, `hit.cursor`/`hit.position` = now). `start_position` is unprojected once at press, so it stays right if the view changes mid-drag (a wheel zoom). `examples/features.rs` applies the pointer's degree offset since the start to the place's original position, so nothing accumulates across steps.
- `mouse_interaction` shows `Grabbing` during an active grab. `FeatureDispatch::hit` keeps a draggable layer on the pointer path even with no handler.

**Handlers run with the map locked**, which is what lets `FeatureHit` borrow the payload. std's `Mutex` is not re-entrant, so a handler — or a `feature_layer` closure — that called back into `MapState` (`view`, `set_view`, `unproject`, ...) would deadlock. That is documented on `Features` and `feature_layer`, and the whole point of carrying a `FeatureId` into a message is that the work happens in `update`. The crate itself must not trip on this either: `EventContext` unprojects the cursor from the `MapView` already in hand with the free `state::unproject`, never through `MapState::unproject`; `interaction::tests::a_handler_reading_the_position_does_not_deadlock` guards it.

### Clicks

`MapWidget::on_click` reports a press and release that stayed within `click_duration` (500 ms) and `click_distance` (3 logical px); anything else was a drag and the map moved instead. `WidgetState::press` holds the button currently down, one at a time.

The click distance **is** the drag threshold (`CLICK_DISTANCE = controls::DRAG_DISTANCE`, 3 px euclidean): a press that travels further starts a drag in the `Recognizer`, so every gesture is exactly one of the two. galileo's `EventProcessor`, which used to recognise drags with its own hardcoded 3 px taxicab, is no longer used.

Raising the click distance would mean clicks that also nudge the map — that is the caller's trade to make.

Details worth keeping:

- Travel is a **running maximum**, not the press-to-release distance, so going out and coming back is a drag.
- A press is only recorded when `cursor.position_in(bounds)` yields a point, which rules out presses that start off the map and presses taken by a pinned widget — `Cursor::levitate` makes `position_in` return `None`, so that case needs no special handling.
- `track_click` runs *after* the map's own event handling and outside the `translate` block, because it must see releases the map ignores — a drag that starts on the map can end anywhere.
- The reported `cursor` is where the button went **down**, not up. Within the threshold of each other by definition, and the press point is what the user aimed at.

### Cursor position

`MapState::unproject` is the inverse of `project`, and `MapWidget::on_cursor_move` applies it to the pointer, reporting `None` when it leaves. Departure is reported once rather than on every subsequent move, so an application tracking the pointer is not woken by mouse movement unrelated to the map.

The two directions are **not exact inverses**, by about a quarter of a pixel. Galileo's forward transform snaps the view centre to a whole number of pixels (`map_to_screen_center_transform`, `view.rs:182`) to stop tiles shimmering; `screen_to_map` does not. So the map centre projects to (400.33, 300.14) rather than (400, 300) in an 800×600 widget. `unproject` is the unsnapped, physically correct direction, which is the right way round for a readout. Tests assert agreement to within a pixel; asserting equality will fail.

Reporting on pointer movement alone is enough for a readout because dragging and wheel zooming both keep the same position under the pointer. It does go stale if the application moves the map itself through `set_view`.

### Controls

The widget recognises gestures itself and applies them through **bindings**: `Pan::with(input)`, `Rotate::with(..)`, `Tilt::with(..)`, `Zoom::with(..)` (and `Select::with(input, on_select)`, see below) each make a `Binding<Message>`, which carries optional `on_start` / `on_change` / `on_end` messages. **A new `MapWidget` is static** (no bindings). `.default_controls()` appends every action's defaults (Left drag / one finger / pinch centre pan, Right drag rotates and tilts, wheel and pinch zoom) — appended, so bindings added before it win; `.controls(..)` replaces the set, `.bind(..)` adds one, `.unbind(action)` drops an action. Every example and `../map_view` call `.default_controls()`. `docs/controls-plan.md` records the design.

Why not galileo's `EventProcessor` + `MapController`: the controller hardcodes Left/Other = pan, Right = rotate, neither sees keyboard modifiers, and iced's Back/Forward/`Other(n)` collapse into galileo's `MouseButton::Other` — which panned the map. Things to know:

- **Inputs are typed by what they measure**, and each action accepts one kind: `Pan` takes a `Motion` (a 2D movement in px), `Rotate` / `Tilt` / `Zoom` take a `Scalar` (one number). Each action reads in one fixed unit — px, radians, radians, zoom levels (`resolution × 2^-levels`) — and every conversion is an adapter written into the binding: `Motion::x()` / `.y()` → `Scalar`, `Trigger::pixels(x, y)` → `Motion`, `Trigger::amount(v)` → `Scalar`, `Input::scale(k)` multiplies. Nothing is implied, so the defaults spell out galileo's rates (`Rotate::PER_PIXEL`, `Tilt::PER_PIXEL` = 0.005 rad/px, `Zoom::PER_WHEEL_LINE` = log2 1.2). The flip side: an unscaled `Scalar` is taken literally (`Rotate::with(drag(..).x())` turns a radian per pixel).
- `.scale` lives on the shared base trait `Input`, not on `Motion` and `Scalar` separately: `Wheel` and `Pinch` are both kinds, so two `scale` methods would be ambiguous on them. `Scaled<I>` implements whichever kinds `I` does.
- The kinds are **sealed**: they extend `controls::sealed::{Detect, ReadMotion, ReadScalar}`, public traits in a private module, because they read `Recognized` — the recognizer's private event vocabulary. Opening them to custom inputs means making that public. `#[diagnostic::on_unimplemented]` on `Motion` / `Scalar` tells a user with a wrong binding which adapter to add; the `compile_fail` doctests in `input.rs` pin the three classic mistakes.
- Internals are trait objects, not enums: `Binding` holds a `Box<dyn Act>` (`PanBy(Box<dyn ReadMotion>)`, `RotateBy(Box<dyn ReadScalar>)`, ...). The recognizer emits `Recognized { kind, phase, at }`; a pinch is one event carrying both the centre movement (read by `Motion`) and the spread in zoom levels (read by `Scalar`), and a wheel tick carries both pixels and lines. The recognizer decides whether to start a drag, or capture an event, by asking the bindings `reacts(&event)` and `info()` (button pressed, drags, keys, touch).
- **Per event, the first matching binding of each action wins**, and the matched actions are applied in `MapAction` order — `Pan` before `Zoom`, so a pinch's zoom anchor is where the fingers' centre is *after* panning.
- Modifiers match **exactly**, and a drag's modifiers are the ones held when the button went **down**. A typed character (`"+"`) arrives as the unmodified key plus Shift, so `KeyInput::reacts` also tries `modified_key` and then ignores Shift.
- Continuous inputs (`Drag`, `TouchDrag`, `Pinch`) `set_view` directly. Discrete ones (`Wheel`, `Key`, `Click`, `DoubleClick`) `animate_to` from `map.target_view()`, so repeated ticks accumulate; ticks with the same source (`Kind::same_source`) during its animation are one gesture (one `on_start`, one `on_end` when it settles).
- **Capture is narrower than before**: a press is captured only if some binding could use that button, the wheel only if a binding matches the held modifiers, cursor moves only during a drag. Unbound input reaches the widgets around the map — that is how Ctrl+wheel-only zoom lets a plain wheel scroll the page.
- Key bindings need focus: a press on the map focuses it, a press elsewhere unfocuses it. The widget registers as `Focusable` (via `operate`) **only when a key is bound**, so Tab cycling does not stop on an ordinary map.
- `ViewLimits` (on the widget) clamps interaction only, never `MapState::set_view`. It restates galileo's private `adjust_target_view`. `Zoom` clamps the *factor* before zooming around the anchor; clamping the resulting resolution would leave the position moved toward the anchor, and a zoom held at the limit would pan.
- `Select::with(motion, |sel| msg)` is the fifth action (`MapAction::Select`, last in order). `SelectBy::apply` returns `None`, so a Select-only drag never moves the view, and `run_gesture` calls `set_view` only when the view actually changed. Otherwise every select drag would notify the messenger for nothing. The widget tracks the band in `WidgetState::selecting` (start corner, current corner), draws it with `fill_quad` inside the children's `with_layer` and below the pins, shows `Crosshair` meanwhile, and publishes `Binding::select(&Selection)` once, at `Phase::End`. `Selection::rect` is normalised. Selection is not in `default_controls()`; binding it to the same trigger as `Pan` runs both.
- galileo's `MapView::zoom` is `pub(crate)`; `controls::zoom` restates it through the public `with_resolution` + `translate`, and zooms around the centre where galileo would lose the position (anchor above the horizon).
- A click is a release within `CLICK_DURATION` (500 ms) whose press never travelled more than `DRAG_DISTANCE` — a running maximum in `MouseDrag::travelled`, tracked even for a button no drag is bound to, so a press that wandered off and came back is not a click. Only clicks count toward a double click, and both halves of a double click are also `Click`s.
- A click or double click that a feature claims (a feature's `Clicked` or `on_double_click` answered) is not half of a map double click. The first click of a map double click still reports `on_click`, as in iced.

### Where state lives, and why

`MapState` is `Arc<Handle>` because `iced_wgpu::Primitive` requires `Debug + Send + Sync + 'static` while the widget built in `view` and the primitive used on the render path must see the same map.

Input state — which buttons and fingers are down, whether a drag is in flight, focus — lives in the iced widget tree state (`Widget::tag` / `Widget::state`, the private `WidgetState` struct holding the `Recognizer`), because it belongs to the widget receiving the events. The *bindings* live on `MapWidget` and are rebuilt every `view()`. galileo's `UserEventHandler`s are gone from the crate (`MapState::with_handlers` was removed with the switch to bindings, see "Controls" above).

### Redraws

Tiles arrive on background threads, so iced has to be woken from outside its event loop. `IcedMessenger` implements `galileo::Messenger`: it sets an `AtomicBool` and, only on the `0 → 1` edge, pokes an `mpsc` channel drained by `MapState::redraw_subscription`. The messenger is set on the map **and on every layer** — tile layers report finished downloads through the layer messenger, not the map one.

The subscription is part of the public contract: without it the map stays blank. Both `examples/screenshot.rs` and `../map_view/src/main.rs` return it.

`prepare` consumes the flag with `swap(false)` and only re-renders when it was set; `Widget::update` calls `shell.request_redraw()` when the flag is set after handling an event or on `RedrawRequested`.

**The flag alone is not enough for animations.** `Map::set_view` (pan, rotate) notifies the messenger, but `Map::animate_to` — what discrete inputs (wheel, key, double click) animate with — does not. It only stores an animation that `Map::animate()` interpolates later, from inside `prepare`, which then consumes the flag to render that same frame. So `Widget::update` also asks `is_animating()` (current view vs `Map::target_view()`, since galileo exposes no flag) and keeps requesting frames while an animation is in flight. Removing that check makes wheel zoom appear dead until some unrelated event wakes iced.

The same gap affects `on_view_change`: an animation moves the map in the render path, so the before/after comparison in `update` never sees it. `WidgetState::animation` holds the last reported view (and the `Source` of the input that started it) while an interaction-driven animation runs, and `publish_animation_step` reports the steps — to `on_view_change` and to the bindings' `on_change` / `on_end` — on each `RedrawRequested`. It is gated on an interaction having started the animation so that `MapState::set_view` still does not publish — that is a documented part of `on_view_change`, and apps that call `set_view` from their view-change handler would otherwise loop.

Idle CPU should be 0% — if a change makes the app repaint continuously, that's a regression.

Layers are not loaded until the widget has been laid out at least once at a real size (`Inner::sized`); otherwise tiles would be requested for a 1×1 map. `load_layers` is wrapped in `Handle::in_runtime` because `galileo::async_runtime::spawn` is `tokio::spawn`, which panics outside a runtime context, and iced's render path provides none.

## Conventions

- `#![forbid(unsafe_code)]` and `#![warn(missing_docs)]` are set in `src/lib.rs`; public items need doc comments.
- Comments in this codebase explain *why*, usually pointing at a specific galileo or iced behaviour. Match that when adding non-obvious code.
- The widget never draws attributions. `MapState::attributions` returns them and the app composes them into its own UI (`../map_view/src/main.rs` shows a `stack!`), because licences usually must be displayed where the app controls the layout.
- Mutex scopes stay short, and user callbacks are never invoked while holding the lock — with two documented exceptions, feature handlers and `MapState::feature_layer` closures, which have to borrow from a layer that lives inside the map. `Handle::lock` recovers from poisoning rather than taking down the UI on the next frame.
