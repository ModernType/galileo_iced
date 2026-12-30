//! The [`MapWidget`] itself

use std::time::Instant;

use galileo::galileo_types::cartesian::Size as MapSize;
use galileo::galileo_types::geo::impls::GeoPoint2d;
use galileo::galileo_types::geo::{GeoPoint, NewGeoPoint};
use galileo::{LayerCollection, MapView};
use iced_core::widget::tree::{self, Tree};
use iced_core::widget::{Id, Meta, Operation};
use iced_core::{
    Border, Color, Event, Layout, Length, Point, Rectangle, Shell, Size, Vector, Widget, alignment,
    layout, mouse, overlay, renderer, touch,
};

use crate::controls::input::MouseInput;
use crate::controls::{
    self, Binding, CLICK_DURATION, Context, DRAG_DISTANCE, MapAction, Phase, Recognized,
    Recognizer, Selection, ViewLimits, matching,
};
use crate::feature::HitContext;
use crate::interaction::{
    DOUBLE_CLICK_DISTANCE, DOUBLE_CLICK_WINDOW, EventContext, FeatureDispatch, Features, Grab,
    Kind, Pointer, Target,
};
use crate::pipeline::MapPrimitive;
use crate::state::{LayerKey, MapState, Projector, unproject, view_changed};

/// How far the pointer may travel between press and release and still count
/// as a click, in logical pixels. The drag threshold, so that every gesture is
/// exactly one of a click or a drag.
const CLICK_DISTANCE: f32 = DRAG_DISTANCE;

/// Creates a map widget for the given state.
pub fn map<Message, W>(state: &MapState) -> MapWidget<Message, W> {
    MapWidget::new(state)
}

/// A widget that renders a [`galileo::Map`] and lets the user pan, zoom and
/// rotate it
///
/// ```no_run
/// # use galileo_iced::{MapState, MapWidget};
/// # use iced::{Element, Widget};
/// # #[derive(Debug, Clone)]
/// # enum Message { ViewChanged(galileo::MapView) }
/// fn view(state: &MapState) -> impl Widget<Message> + '_ {
///     // `W` is the type of the pinned children. A map with none has to name
///     // it, since there is nothing for inference to go on.
///     MapWidget::<_, Element<'_, Message>>::new(state)
///         .on_view_change(Message::ViewChanged)
/// }
/// ```
///
/// # Pushing widgets to the map
///
/// [`push`](Self::push) places an ordinary iced widget at a geographic
///
/// ```no_run
/// # use galileo_iced::{MapState, MapWidget};
/// # use galileo::galileo_types::latlon;
/// # use iced::Widget;
/// # use iced::widget::{button, text};
/// # #[derive(Debug, Clone)]
/// # enum Message { Selected }
/// fn view(state: &MapState) -> impl Widget<Message> + '_ {
///     MapWidget::new(state)
///         .push(button(text("Seoul")).on_press(Message::Selected), latlon!(37.566, 126.978))
/// }
/// ```
pub struct MapWidget<Message, W> {
    state: MapState,
    width: Length,
    height: Length,
    on_view_change: Option<Box<dyn Fn(MapView) -> Message>>,
    on_cursor_move: Option<Box<dyn Fn(Option<GeoPoint2d>) -> Message>>,
    on_click: Option<Box<dyn Fn(Click) -> Message>>,
    grab_cursor: bool,
    controls: Vec<Binding<Message>>,
    limits: ViewLimits,
    id: Option<Id>,
    // Children
    pins: Vec<Pin>,
    children: Vec<W>,
    features: Vec<Box<dyn FeatureDispatch<Message>>>,
}

const SELECTION_FILL: Color = Color::from_rgba(0.2, 0.5, 1.0, 0.15);
const SELECTION_BORDER: Color = Color::from_rgba(0.2, 0.5, 1.0, 0.9);

/// A click on the map: a button pressed and released without the pointer
/// going anywhere much in between
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Click {
    /// Which button was pressed
    pub button: mouse::Button,
    /// Where on the map the click landed, or `None` for a click above the
    /// horizon of a tilted map
    pub position: Option<GeoPoint2d>,
    /// Where in the widget it landed, in logical pixels from the top left
    /// corner
    pub cursor: Point,
}

struct Press {
    button: mouse::Button,
    at: Instant,
    cursor: Point,
    travelled: f32,
    /// The feature the press landed on.
    feature: Option<Target>,
}

impl Press {
    fn is_click(&self) -> bool {
        self.at.elapsed() <= CLICK_DURATION && self.travelled <= CLICK_DISTANCE
    }
}

struct Pin {
    position: GeoPoint2d,
    horizontal: alignment::Horizontal,
    vertical: alignment::Vertical,
}

impl Pin {
    /// Top left corner of a widget of `size` anchored at `point`.
    fn anchor(&self, point: Point, size: Size) -> Point {
        let x = match self.horizontal {
            alignment::Horizontal::Left => point.x,
            alignment::Horizontal::Center => point.x - size.width / 2.0,
            alignment::Horizontal::Right => point.x - size.width,
        };

        let y = match self.vertical {
            alignment::Vertical::Top => point.y,
            alignment::Vertical::Center => point.y - size.height / 2.0,
            alignment::Vertical::Bottom => point.y - size.height,
        };

        Point::new(x, y)
    }
}

impl<Message, W> MapWidget<Message, W> {
    /// Creates a widget that fills the space available to it.
    pub fn new(state: &MapState) -> Self {
        Self {
            state: state.clone(),
            width: Length::Fill,
            height: Length::Fill,
            on_view_change: None,
            on_cursor_move: None,
            on_click: None,
            grab_cursor: true,
            // Static until the application binds something: a map that
            // moves is opted into with `default_controls` or `controls`.
            controls: Vec::new(),
            limits: ViewLimits::default(),
            id: None,
            pins: Vec::new(),
            children: Vec::new(),
            features: Vec::new(),
        }
    }

    /// Puts `element` on a geographic position, centred on it
    pub fn push(self, element: W, position: impl GeoPoint<Num = f64>) -> Self {
        self.push_anchored(
            element,
            position,
            alignment::Horizontal::Center,
            alignment::Vertical::Center,
        )
    }

    /// Pins `element` to a geographic position
    pub fn push_anchored(
        mut self,
        element: W,
        position: impl GeoPoint<Num = f64>,
        horizontal: alignment::Horizontal,
        vertical: alignment::Vertical,
    ) -> Self {
        self.pins.push(Pin {
            position: GeoPoint2d::latlon(position.lat(), position.lon()),
            horizontal,
            vertical,
        });
        self.children.push(element);

        self
    }

    /// Sets the width of the widget.
    pub fn width(mut self, width: impl Into<Length>) -> Self {
        self.width = width.into();
        self
    }

    /// Sets the height of the widget.
    pub fn height(mut self, height: impl Into<Length>) -> Self {
        self.height = height.into();
        self
    }

    /// Produces a message whenever user interaction moves the map. Only fired for interaction, not for [`MapState::set_view`]
    pub fn on_view_change(mut self, on_view_change: impl Fn(MapView) -> Message + 'static) -> Self {
        self.on_view_change = Some(Box::new(on_view_change));
        self
    }

    /// Adds every action's defaults.
    ///
    /// A new widget is static, usually this is the first method you should call creating the widget.
    pub fn default_controls(mut self) -> Self {
        self.controls.extend(controls::default_controls());
        self
    }

    /// Replaces every binding. An empty set makes a map the user cannot move
    ///
    /// ```no_run
    /// # use galileo_iced::input::{Input, drag, wheel_with};
    /// # use galileo_iced::{MapState, MapWidget, Pan, Zoom};
    /// # use iced::keyboard::Modifiers;
    /// # use iced::{Element, Widget, mouse};
    /// # #[derive(Debug, Clone)]
    /// # enum Message { Settled(galileo::MapView) }
    /// # fn view(state: &MapState) -> impl Widget<Message> + '_ {
    /// // Pan with the middle button, zoom only with Ctrl held so a plain
    /// // wheel scrolls the page around the map.
    /// MapWidget::<_, Element<'_, Message>>::new(state).controls([
    ///     Pan::with(drag(mouse::Button::Middle)).on_end(|v| Message::Settled(v.clone())),
    ///     Zoom::with(wheel_with(Modifiers::CTRL).scale(Zoom::PER_WHEEL_LINE))
    ///         .on_end(|v| Message::Settled(v.clone())),
    /// ])
    /// # }
    /// ```
    pub fn controls(mut self, controls: impl IntoIterator<Item = Binding<Message>>) -> Self {
        self.controls = controls.into_iter().collect();
        self
    }

    /// Adds one binding. Binding is an action on the map connected to a specific input like `Pan::with(drag(mouse::Button::Middle))`.
    pub fn bind(mut self, binding: Binding<Message>) -> Self {
        self.controls.push(binding);
        self
    }

    /// Limits the views user interaction can reach: zoom, tilt and rotation.
    pub fn view_limits(mut self, limits: ViewLimits) -> Self {
        self.limits = limits;
        self
    }

    /// Sets the [`Id`] of the widget
    pub fn id(mut self, id: impl Into<Id>) -> Self {
        self.id = Some(id.into());
        self
    }

    /// Whether to show grab/grabbing mouse cursors over the map
    pub fn grab_cursor(mut self, grab_cursor: bool) -> Self {
        self.grab_cursor = grab_cursor;
        self
    }

    /// Produces a message with the position the pointer is over, and `None`
    /// once it leaves the map or comes to rest above the horizon of a tilted
    /// one. The position comes out as WGS 84 latitude and longitude
    pub fn on_cursor_move(
        mut self,
        on_cursor_move: impl Fn(Option<GeoPoint2d>) -> Message + 'static,
    ) -> Self {
        self.on_cursor_move = Some(Box::new(on_cursor_move));
        self
    }

    /// Produces a message when a mouse button is clicked on the map, as
    /// opposed to used to drag it.
    ///
    /// ```no_run
    /// # use galileo_iced::{Click, MapState, MapWidget};
    /// # use iced::{Element, Widget, mouse};
    /// # #[derive(Debug, Clone)]
    /// # enum Message { Inspect(Click), Menu(Click) }
    /// # fn view(state: &MapState) -> impl Widget<Message> + '_ {
    /// MapWidget::<_, Element<'_, Message>>::new(state)
    ///     .on_click(|click| match click.button {
    ///         mouse::Button::Right => Message::Menu(click),
    ///         _ => Message::Inspect(click),
    ///     })
    /// # }
    /// ```
    pub fn on_click(mut self, on_click: impl Fn(Click) -> Message + 'static) -> Self {
        self.on_click = Some(Box::new(on_click));
        self
    }

    /// Attaches a handler to the features of a layer created with
    /// [`MapState::add_feature_layer`](crate::MapState::add_feature_layer).
    ///
    /// Layers are probed topmost first, in the reverse of the order they were
    /// attached here, and the first feature hit takes the event.
    ///
    /// ```no_run
    /// # use galileo_iced::{FeatureEvent, FeatureLayerKey, Features, MapState, MapWidget};
    /// # use iced::{Element, Widget};
    /// # #[derive(Debug, Clone)]
    /// # enum Message { Clicked(galileo::layer::FeatureId) }
    /// # struct City;
    /// # fn view(map: &MapState, cities: FeatureLayerKey<City>) -> impl Widget<Message> {
    /// MapWidget::<_, Element<'static, Message>>::new(map).features(Features::new(cities).on_event(
    ///     |event| match event {
    ///         FeatureEvent::Clicked(hit) => Some(Message::Clicked(hit.id)),
    ///         _ => None,
    ///     },
    /// ))
    /// # }
    /// ```
    pub fn features<T>(mut self, features: Features<T, Message>) -> Self
    where
        T: Send + Sync + 'static,
        Message: 'static,
    {
        self.features.push(Box::new(features));
        self
    }

    fn binds_keys(&self) -> bool {
        self.controls.iter().any(|binding| binding.binds_keys())
    }

    fn binds_drag(&self) -> bool {
        self.controls.iter().any(|binding| binding.binds_drag())
    }

    /// The attached layer with this key, if it is still attached.
    fn feature_layer(&self, key: LayerKey) -> Option<&dyn FeatureDispatch<Message>> {
        self.features
            .iter()
            .find(|layer| layer.layer() == key)
            .map(|layer| &**layer)
    }

    /// Runs the handler of the layer `target` belongs to.
    fn emit(
        &self,
        layers: &mut LayerCollection,
        kind: Kind,
        (key, id): Target,
        ctx: &EventContext<'_>,
    ) -> Option<Message> {
        self.feature_layer(key)?.emit(layers, kind, id, ctx)
    }

    /// Moves the hover to `hit`, reporting the feature left and the one
    /// entered. Nothing happens while it stays on the same feature.
    fn set_hover(
        &self,
        layers: &mut LayerCollection,
        ws: &mut WidgetState,
        hit: Option<Target>,
        ctx: &EventContext<'_>,
        shell: &mut Shell<'_, Message>,
    ) {
        if ws.hover == hit {
            return;
        }

        let left = std::mem::replace(&mut ws.hover, hit);

        if let Some(message) = left.and_then(|left| self.emit(layers, Kind::Exit, left, ctx)) {
            shell.publish(message);
        }

        if let Some(message) = hit.and_then(|hit| self.emit(layers, Kind::Enter, hit, ctx)) {
            shell.publish(message);
        }
    }

    /// Hit-tests the attached layers and runs their handlers for `event`.
    fn dispatch_features(
        &self,
        ws: &mut WidgetState,
        event: &Event,
        bounds: Rectangle,
        cursor: mouse::Cursor,
        shell: &mut Shell<'_, Message>,
    ) -> (Option<Target>, bool) {
        if self.features.is_empty() {
            ws.hover = None;
            return (None, false);
        }

        // Only for events the feature dispatch acts on: a keystroke with the
        // pointer over the map must not scan every feature.
        if !pointing(event) {
            return (None, false);
        }

        // Nor does a pan: the cursor shows `Grabbing` throughout, and hover
        // catches up on the first move after the drag ends.
        let moving = matches!(
            event,
            Event::Mouse(mouse::Event::CursorMoved { .. })
                | Event::Touch(touch::Event::FingerMoved { .. })
        );

        // Nor does dragging a feature, which keeps its hover throughout.
        if moving && (ws.recognizer.is_dragging() || ws.grab.is_some_and(|grab| grab.active)) {
            return (None, false);
        }

        // The cursor here is the one the pinned children may have levitated,
        // so a pin over a feature hides the feature, as it hides the map.
        let local = cursor.position_in(bounds);

        let button = match event {
            Event::Mouse(
                mouse::Event::ButtonPressed(button) | mouse::Event::ButtonReleased(button),
            ) => Some(*button),
            _ => None,
        };

        self.state.with_map_mut_silent(|map| {
            // The map only learns its new size in `prepare`, after layout has
            // run, so using the map's own size would be a frame behind during
            // a resize. Same reasoning as `layout`.
            let view = map
                .view()
                .with_size(MapSize::new(bounds.width as f64, bounds.height as f64));
            let layers = map.layers_mut();

            // Silent on purpose: filling the projected-geometry cache must not
            // request a redraw, or an idle map would repaint on mouse moves.
            let hit = local.and_then(|local| {
                // One `Projector` serves every layer: it is the whole reason
                // projecting a few thousand positions per event is affordable.
                let projector = Projector::new(&view)?;
                let mut ctx = HitContext::new(&projector, &view, local);

                self.features
                    .iter()
                    .rev()
                    .find_map(|layer| layer.hit(layers, &mut ctx).map(|id| (layer.layer(), id)))
            });

            let ctx = EventContext::new(button, local.unwrap_or(Point::ORIGIN), &view);

            let claimed = match event {
                Event::Mouse(mouse::Event::CursorMoved { .. })
                | Event::Touch(touch::Event::FingerMoved { .. }) => {
                    self.set_hover(layers, ws, hit, &ctx, shell);
                    false
                }
                Event::Mouse(mouse::Event::CursorLeft) => {
                    self.set_hover(layers, ws, None, &ctx, shell);
                    false
                }
                Event::Mouse(mouse::Event::ButtonPressed(button)) => {
                    if let Some(message) =
                        hit.and_then(|hit| self.emit(layers, Kind::Press, hit, &ctx))
                    {
                        shell.publish(message);
                    }

                    let input = MouseInput {
                        button: *button,
                        modifiers: ws.recognizer.modifiers(),
                    };

                    // One grab at a time: another button pressed while a
                    // feature is held is ignored, by the map too.
                    if let Some(hit) = hit.filter(|_| ws.grab.is_none())
                        && self
                            .feature_layer(hit.0)
                            .is_some_and(|layer| layer.drags(input))
                    {
                        ws.grab = Some(Grab::new(
                            hit,
                            Pointer::Mouse(*button),
                            ctx.cursor,
                            unproject(&view, ctx.cursor),
                        ));
                    }
                    false
                }
                Event::Touch(touch::Event::FingerPressed { id, .. }) => {
                    // There is no hover without contact, so a held finger is
                    // the closest thing touch has to one.
                    self.set_hover(layers, ws, hit, &ctx, shell);

                    if let Some(message) =
                        hit.and_then(|hit| self.emit(layers, Kind::Press, hit, &ctx))
                    {
                        shell.publish(message);
                    }

                    // Only a first finger grabs: one added to a pan or a pinch
                    // belongs to that gesture.
                    if let Some(hit) =
                        hit.filter(|_| ws.grab.is_none() && !ws.recognizer.touching())
                        && self
                            .feature_layer(hit.0)
                            .is_some_and(|layer| layer.drags_touch())
                    {
                        ws.grab = Some(Grab::new(
                            hit,
                            Pointer::Finger(*id),
                            ctx.cursor,
                            unproject(&view, ctx.cursor),
                        ));
                    }
                    false
                }
                Event::Mouse(mouse::Event::ButtonReleased(_))
                | Event::Touch(
                    touch::Event::FingerLifted { .. } | touch::Event::FingerLost { .. },
                ) => {
                    let mut clicked_feature = false;

                    let claimed = hit.is_some_and(|hit| {
                        if let Some(message) = self.emit(layers, Kind::Release, hit, &ctx) {
                            shell.publish(message);
                        }

                        // The press has to have landed on the same feature,
                        // and the gesture has to have been a click rather
                        // than a drag that happened to end where it started.
                        let Some(press) = ws
                            .press
                            .as_ref()
                            .filter(|press| press.feature == Some(hit) && press.is_click())
                        else {
                            return false;
                        };

                        clicked_feature = true;

                        let now = Instant::now();
                        let (button, pressed_at) = (press.button, press.cursor);

                        // The second half of a double click: only the double
                        // click is reported, and the first click never is.
                        if ws.pending_click.is_some_and(|pending| {
                            pending.completed_by(hit, button, pressed_at, now)
                        }) {
                            ws.pending_click = None;

                            if let Some(message) = self.emit(layers, Kind::DoubleClick, hit, &ctx) {
                                shell.publish(message);
                            }

                            // The layer took the gesture when it held the
                            // first click; this one is its other half.
                            return true;
                        }

                        // A held click this one does not complete can no
                        // longer become a double click.
                        self.flush_click(layers, ws, &view, shell);

                        let waits = self
                            .feature_layer(hit.0)
                            .is_some_and(|layer| layer.waits_for_double_click());

                        if waits {
                            let pending = PendingClick {
                                target: hit,
                                button,
                                pressed_at,
                                cursor: ctx.cursor,
                                at: now,
                            };

                            // Wakes `update` with `RedrawRequested` once the
                            // window has closed, to report the click then.
                            shell.request_redraw_at(pending.deadline());
                            ws.pending_click = Some(pending);

                            // Whether `on_event` would answer the click is not
                            // known until the window closes; claim it now so
                            // the widget's own `on_click` cannot fire for it.
                            return true;
                        }

                        // Answering the click with a message is what claims it.
                        match self.emit(layers, Kind::Click, hit, &ctx) {
                            Some(message) => {
                                shell.publish(message);
                                true
                            }
                            None => false,
                        }
                    });

                    // Anything but a feature click — a click on the map, a
                    // drag — ends a click sequence: a held click is reported
                    // now rather than waiting out the window.
                    if !clicked_feature {
                        self.flush_click(layers, ws, &view, shell);
                    }

                    if matches!(event, Event::Touch(_)) {
                        self.set_hover(layers, ws, None, &ctx, shell);
                    }

                    claimed
                }
                _ => false,
            };

            (hit, claimed)
        })
    }

    fn track_grab(
        &self,
        ws: &mut WidgetState,
        event: &Event,
        bounds: Rectangle,
        shell: &mut Shell<'_, Message>,
    ) {
        let Some(grab) = &mut ws.grab else {
            return;
        };

        if let Some(to) = grab.moved_to(event, bounds) {
            let kinds = grab.moved(to);

            // The move is the feature's, not the pan or the hover of
            // anything behind the map.
            if grab.active {
                shell.capture_event();
            }

            let grab = *grab;
            self.emit_grab(&grab, kinds, bounds, shell);
        } else if grab.released_by(event) {
            let grab = *grab;
            ws.grab = None;

            // Not active means it was a click, which the ordinary release
            // path reports.
            if let Some(kind) = grab.released() {
                shell.capture_event();
                self.emit_grab(&grab, &[kind], bounds, shell);
            }
        }
    }

    fn emit_grab(
        &self,
        grab: &Grab,
        kinds: &[Kind],
        bounds: Rectangle,
        shell: &mut Shell<'_, Message>,
    ) {
        if kinds.is_empty() {
            return;
        }

        self.state.with_map_mut_silent(|map| {
            let view = map
                .view()
                .with_size(MapSize::new(bounds.width as f64, bounds.height as f64));
            let ctx = EventContext::for_grab(grab, grab.last, &view);
            let layers = map.layers_mut();

            for &kind in kinds {
                if let Some(message) = self.emit(layers, kind, grab.target, &ctx) {
                    shell.publish(message);
                }
            }
        });
    }

    fn flush_click(
        &self,
        layers: &mut LayerCollection,
        ws: &mut WidgetState,
        view: &MapView,
        shell: &mut Shell<'_, Message>,
    ) {
        let Some(pending) = ws.pending_click.take() else {
            return;
        };

        let ctx = EventContext::new(Some(pending.button), pending.cursor, view);

        // `None` when the layer is no longer attached or the feature is gone.
        if let Some(message) = self.emit(layers, Kind::Click, pending.target, &ctx) {
            shell.publish(message);
        }
    }

    fn flush_due_click(
        &self,
        ws: &mut WidgetState,
        bounds: Rectangle,
        shell: &mut Shell<'_, Message>,
    ) {
        let Some(pending) = ws.pending_click else {
            return;
        };

        if Instant::now() < pending.deadline() {
            // Woken early by some other redraw; iced asks again each update.
            shell.request_redraw_at(pending.deadline());
            return;
        }

        self.state.with_map_mut_silent(|map| {
            let view = map
                .view()
                .with_size(MapSize::new(bounds.width as f64, bounds.height as f64));

            self.flush_click(map.layers_mut(), ws, &view, shell);
        });
    }

    fn track_press(
        ws: &mut WidgetState,
        event: &Event,
        bounds: Rectangle,
        cursor: mouse::Cursor,
        feature: Option<Target>,
    ) {
        match event {
            Event::Mouse(mouse::Event::ButtonPressed(button)) => {
                // Only a press that lands on the map counts, which rules out
                // presses taken by a pinned widget: `Cursor::levitate` makes
                // `position_in` return `None`.
                ws.press = cursor.position_in(bounds).map(|cursor| Press {
                    button: *button,
                    at: Instant::now(),
                    cursor,
                    travelled: 0.0,
                    feature,
                });
            }
            Event::Mouse(mouse::Event::CursorMoved { position }) => {
                if let Some(press) = &mut ws.press {
                    let moved = Point::new(position.x - bounds.x, position.y - bounds.y);

                    press.travelled = press.travelled.max(press.cursor.distance(moved));
                }
            }
            _ => {}
        }
    }

    /// Publishes the widget's own click, unless a feature already claimed it.
    fn publish_click(
        &self,
        ws: &mut WidgetState,
        event: &Event,
        claimed: bool,
        shell: &mut Shell<'_, Message>,
    ) {
        let Event::Mouse(mouse::Event::ButtonReleased(button)) = event else {
            return;
        };

        let Some(press) = ws.press.take_if(|press| press.button == *button) else {
            return;
        };

        let Some(on_click) = &self.on_click else {
            return;
        };

        if claimed || !press.is_click() {
            return;
        }

        shell.publish(on_click(Click {
            button: *button,
            // The press point, not the release: within the click distance of
            // each other by definition, and the press is what was aimed at.
            position: self.state.unproject(press.cursor),
            cursor: press.cursor,
        }));
    }

    fn publish_cursor(
        &self,
        ws: &mut WidgetState,
        event: &Event,
        bounds: Rectangle,
        is_over: bool,
        shell: &mut Shell<'_, Message>,
    ) {
        let Some(on_cursor_move) = &self.on_cursor_move else {
            return;
        };

        let left = match event {
            Event::Mouse(mouse::Event::CursorMoved { position }) if is_over => {
                let local = Point::new(position.x - bounds.x, position.y - bounds.y);

                ws.cursor_inside = true;
                shell.publish(on_cursor_move(self.state.unproject(local)));

                return;
            }
            Event::Mouse(mouse::Event::CursorMoved { .. } | mouse::Event::CursorLeft) => true,
            _ => false,
        };

        if left && ws.cursor_inside {
            ws.cursor_inside = false;
            shell.publish(on_cursor_move(None));
        }
    }

    fn publish_animation_step(&self, ws: &mut WidgetState, shell: &mut Shell<'_, Message>) {
        let Some(animation) = ws.animation.as_mut() else {
            return;
        };

        let current = self.state.view();

        if view_changed(&animation.reported, &current) {
            if let Some(on_view_change) = &self.on_view_change {
                shell.publish(on_view_change(current.clone()));
            }

            self.publish(&animation.source, Phase::Change, &current, shell);
            animation.reported = current;
        }

        // The final step lands exactly on the target, so this runs one frame
        // after the last move: the view published above is the settled one.
        if !self.state.is_aniamting() {
            self.end_animation(ws, shell);
        }
    }

    /// Ends the animated gesture in flight, if any.
    fn end_animation(&self, ws: &mut WidgetState, shell: &mut Shell<'_, Message>) {
        if let Some(animation) = ws.animation.take() {
            let view = self.state.view();

            self.publish(&animation.source, Phase::End, &view, shell);
        }
    }

    /// Publishes the messages of every binding `source` triggers.
    fn publish(
        &self,
        source: &Recognized,
        phase: Phase,
        view: &MapView,
        shell: &mut Shell<'_, Message>,
    ) {
        for binding in matching(&self.controls, source) {
            if let Some(message) = binding.message(phase, view) {
                shell.publish(message);
            }
        }
    }

    /// Moves the map for one recognised gesture.
    fn run_gesture(
        &self,
        ws: &mut WidgetState,
        gesture: Recognized,
        shell: &mut Shell<'_, Message>,
    ) {
        if gesture.kind.is_discrete() {
            self.run_step(ws, gesture, shell);
            return;
        }

        self.track_selection(ws, &gesture, shell);

        if gesture.phase != Phase::Change {
            self.publish(&gesture, gesture.phase, &self.state.view(), shell);
            return;
        }

        let bindings = matching(&self.controls, &gesture);

        let view = self.state.with_map_mut_silent(|map| {
            let next = controls::apply(map.view(), &bindings, &gesture, &self.limits);

            if view_changed(&next, map.view()) {
                map.set_view(next.clone());
            }

            next
        });

        for binding in bindings {
            if let Some(message) = binding.message(Phase::Change, &view) {
                shell.publish(message);
            }
        }
    }

    fn track_selection(
        &self,
        ws: &mut WidgetState,
        gesture: &Recognized,
        shell: &mut Shell<'_, Message>,
    ) {
        let selects: Vec<_> = matching(&self.controls, gesture)
            .into_iter()
            .filter(|binding| binding.action() == MapAction::Select)
            .collect();

        if selects.is_empty() {
            return;
        }

        match gesture.phase {
            Phase::Start => ws.selecting = Some((gesture.at, gesture.at)),
            Phase::Change => {
                if let Some((_, corner)) = &mut ws.selecting {
                    *corner = gesture.at;
                }
            }
            Phase::End => {
                let Some((start, corner)) = ws.selecting.take() else {
                    return;
                };

                let selection = Selection::between(start, corner);

                for binding in selects {
                    if let Some(message) = binding.select(&selection) {
                        shell.publish(message);
                    }
                }
            }
        }

        shell.request_redraw();
    }

    fn run_step(&self, ws: &mut WidgetState, step: Recognized, shell: &mut Shell<'_, Message>) {
        let bindings = matching(&self.controls, &step);

        let continuing = ws
            .animation
            .as_ref()
            .is_some_and(|animation| animation.source.kind.same_source(&step.kind));

        if !continuing {
            self.end_animation(ws, shell);

            let view = self.state.view();

            for binding in &bindings {
                if let Some(message) = binding.message(Phase::Start, &view) {
                    shell.publish(message);
                }
            }

            ws.animation = Some(Animation {
                source: step.clone(),
                reported: view,
            });
        }

        self.state.with_map_mut_silent(|map| {
            let target = controls::apply(map.target_view(), &bindings, &step, &self.limits);

            if view_changed(&target, map.target_view()) {
                map.animate_to(target, step.kind.duration());
            }
        });

        // Held against a limit, nothing moves: the gesture is over.
        if !self.state.is_aniamting() {
            self.end_animation(ws, shell);
        }
    }
}

struct Animation {
    source: Recognized,
    reported: MapView,
}

struct WidgetState {
    recognizer: Recognizer,
    cursor_inside: bool,
    press: Option<Press>,
    animation: Option<Animation>,
    /// The feature the pointer is over.
    hover: Option<Target>,
    pending_click: Option<PendingClick>,
    /// The corners of a selection box being drawn: where the drag started,
    /// and where the pointer is.
    selecting: Option<(Point, Point)>,
    /// The feature a press on a draggable layer is holding.
    grab: Option<Grab>,
}

/// A feature click not yet reported, because its layer waits for double
/// clicks.
#[derive(Debug, Clone, Copy)]
struct PendingClick {
    target: Target,
    button: mouse::Button,
    pressed_at: Point,
    cursor: Point,
    at: Instant,
}

impl PendingClick {
    fn deadline(&self) -> Instant {
        self.at + DOUBLE_CLICK_WINDOW
    }

    fn completed_by(
        &self,
        target: Target,
        button: mouse::Button,
        pressed_at: Point,
        now: Instant,
    ) -> bool {
        self.target == target
            && self.button == button
            && self.pressed_at.distance(pressed_at) < DOUBLE_CLICK_DISTANCE
            && now.saturating_duration_since(self.at) <= DOUBLE_CLICK_WINDOW
    }
}

impl<Message, W> Meta for MapWidget<Message, W> {}

impl<Message, Theme, Renderer, W> Widget<Message, Theme, Renderer> for MapWidget<Message, W>
where
    Renderer: iced_wgpu::primitive::Renderer,
    W: Widget<Message, Theme, Renderer>,
{
    fn tag(&self) -> tree::Tag {
        tree::Tag::of::<WidgetState>()
    }

    fn state(&self) -> tree::State {
        tree::State::new(WidgetState {
            recognizer: Recognizer::default(),
            cursor_inside: false,
            press: None,
            animation: None,
            hover: None,
            pending_click: None,
            selecting: None,
            grab: None,
        })
    }

    fn diff(&mut self, tree: &mut Tree) {
        tree.diff_children(&mut self.children);
    }

    fn size(&self) -> Size<Length> {
        Size::new(self.width, self.height)
    }

    fn layout(&mut self, tree: &mut Tree, renderer: &Renderer, limits: &layout::Limits) {
        let size = limits.resolve(self.width, self.height, Size::ZERO);

        tree.size = size;

        if self.children.is_empty() {
            return;
        }

        let view = self
            .state
            .view()
            .with_size(MapSize::new(size.width as f64, size.height as f64));

        let projector = Projector::new(&view);

        let child_limits = layout::Limits::new(Size::ZERO, size);

        for ((element, pin), tree) in self
            .children
            .iter_mut()
            .zip(&self.pins)
            .zip(&mut tree.children)
        {
            element.layout(tree, renderer, &child_limits);

            let corner = match projector
                .as_ref()
                .and_then(|projector| projector.project(&pin.position))
            {
                Some(point) => pin.anchor(point, tree.size),
                // Off screen, or behind the camera on a tilted map
                None => Point::new(size.width, size.height),
            };

            tree.translation = Vector::new(corner.x, corner.y);
        }
    }

    fn operate(
        &mut self,
        tree: &mut Tree,
        layout: Layout,
        viewport: &Rectangle,
        renderer: &Renderer,
        operation: &mut dyn Operation,
    ) {
        if self.binds_keys() {
            let ws = tree.state.downcast_mut::<WidgetState>();

            operation.focusable(self.id.as_ref(), layout.bounds(), &mut ws.recognizer);
        }

        operation.container(self.id.as_ref(), layout.bounds(), viewport);
        operation.traverse(&mut |operation| {
            self.children
                .iter_mut()
                .zip(layout.iter_mut(&mut tree.children))
                .for_each(|(element, (layout, tree))| {
                    element.operate(tree, layout, viewport, renderer, operation);
                });
        });
    }

    fn update(
        &mut self,
        tree: &mut Tree,
        event: &Event,
        layout: Layout,
        cursor: mouse::Cursor,
        renderer: &Renderer,
        shell: &mut Shell<'_, Message>,
        viewport: &Rectangle,
    ) {
        let bounds = layout.bounds();
        let Tree {
            state,
            children: child_trees,
            ..
        } = tree;

        let mut cursor = cursor;

        let positional = positional(event);

        for (element, (layout, tree)) in self
            .children
            .iter_mut()
            .rev()
            .zip(layout.iter_mut(child_trees).rev())
        {
            let reachable = layout.bounds().intersects(&bounds);

            if positional && !reachable {
                continue;
            }

            element.update(tree, event, layout, cursor, renderer, shell, viewport);

            if shell.is_event_captured() {
                return;
            }

            if !reachable {
                continue;
            }

            let interaction = element.mouse_interaction(tree, layout, cursor, viewport, renderer);

            if interaction != mouse::Interaction::None {
                cursor = cursor.levitate();
            }
        }

        let ws = state.downcast_mut::<WidgetState>();

        if let Event::Window(iced_core::window::Event::RedrawRequested(_)) = event {
            self.publish_animation_step(ws, shell);
            self.flush_due_click(ws, bounds, shell);

            if self.state.needs_redraw() || self.state.is_aniamting() {
                shell.request_redraw();
            }

            return;
        }

        let is_over = cursor.is_over(bounds);

        self.track_grab(ws, event, bounds, shell);

        let (hit, claimed) = self.dispatch_features(ws, event, bounds, cursor, shell);

        // After the feature dispatch, which reads the press recorded by an
        // earlier event to decide whether a release ends a click, and before
        // the release consumes it in `publish_click`.
        Self::track_press(ws, event, bounds, cursor, hit);

        let outcome = ws.recognizer.handle(
            event,
            &Context {
                bounds,
                local: cursor.position_in(bounds),
                claimed,
                grabbed: ws.grab.is_some(),
            },
            &self.controls,
        );

        if outcome.capture {
            shell.capture_event();
        }

        if !outcome.gestures.is_empty() {
            let before = self.on_view_change.as_ref().map(|_| self.state.view());

            for gesture in outcome.gestures {
                self.run_gesture(ws, gesture, shell);
            }

            if self.state.needs_redraw() || self.state.is_aniamting() {
                shell.request_redraw();
            }

            if let (Some(on_view_change), Some(before)) = (&self.on_view_change, before) {
                let after = self.state.view();

                if view_changed(&before, &after) {
                    shell.publish(on_view_change(after.clone()));

                    if let Some(animation) = &mut ws.animation {
                        animation.reported = after;
                    }
                }
            }
        }

        self.publish_click(ws, event, claimed, shell);
        self.publish_cursor(ws, event, bounds, is_over, shell);
    }

    fn mouse_interaction(
        &self,
        tree: &Tree,
        layout: Layout,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
        renderer: &Renderer,
    ) -> mouse::Interaction {
        let bounds = layout.bounds();

        let pinned = self
            .children
            .iter()
            .rev()
            .zip(layout.iter(&tree.children).rev())
            .filter(|(_, (layout, _))| layout.bounds().intersects(&bounds))
            .map(|(element, (layout, tree))| {
                element.mouse_interaction(tree, layout, cursor, viewport, renderer)
            })
            .find(|interaction| *interaction != mouse::Interaction::None);

        if let Some(interaction) = pinned {
            return interaction;
        }

        let ws = tree.state.downcast_ref::<WidgetState>();

        if ws.selecting.is_some() {
            return mouse::Interaction::Crosshair;
        }

        if ws.grab.is_some_and(|grab| grab.active) {
            return mouse::Interaction::Grabbing;
        }

        // A pan in progress keeps its cursor, even over a feature.
        if ws.recognizer.is_dragging() {
            return if self.grab_cursor {
                mouse::Interaction::Grabbing
            } else {
                mouse::Interaction::None
            };
        }

        // `update` has just hit-tested this pointer position; scanning every
        // feature again here would double the cost of each mouse move.
        if let Some(interaction) = ws
            .hover
            .filter(|_| cursor.is_over(bounds))
            .and_then(|(key, _)| self.feature_layer(key))
            .and_then(|layer| layer.interaction())
        {
            return interaction;
        }

        // Nothing to grab when no button drags the map.
        if !self.grab_cursor || !self.binds_drag() {
            return mouse::Interaction::None;
        }

        if cursor.is_over(layout.bounds()) {
            mouse::Interaction::Grab
        } else {
            mouse::Interaction::None
        }
    }

    fn draw(
        &self,
        tree: &Tree,
        renderer: &mut Renderer,
        theme: &Theme,
        style: &renderer::Style,
        layout: Layout,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
    ) {
        let bounds = layout.bounds();

        let Some(visible) = bounds.intersection(viewport) else {
            return;
        };

        renderer.draw_primitive(
            bounds,
            MapPrimitive {
                state: self.state.clone(),
            },
        );

        let selecting = tree.state.downcast_ref::<WidgetState>().selecting;

        if self.children.is_empty() && selecting.is_none() {
            return;
        }

        renderer.with_layer(visible, |renderer| {
            // Over the map, under the pins, which stay on top of everything.
            if let Some((start, corner)) = selecting {
                let rect = Selection::between(start, corner).rect;

                renderer.fill_quad(
                    renderer::Quad {
                        bounds: Rectangle {
                            x: rect.x + bounds.x,
                            y: rect.y + bounds.y,
                            ..rect
                        },
                        border: Border {
                            color: SELECTION_BORDER,
                            width: 1.0,
                            radius: 0.0.into(),
                        },
                        ..renderer::Quad::default()
                    },
                    SELECTION_FILL,
                );
            }

            for (element, (layout, tree)) in self.children.iter().zip(layout.iter(&tree.children)) {
                if !layout.bounds().intersects(&visible) {
                    continue;
                }

                element.draw(tree, renderer, theme, style, layout, cursor, &visible);
            }
        });
    }

    fn overlay<'b>(
        &'b mut self,
        tree: &'b mut Tree,
        layout: Layout,
        renderer: &Renderer,
        viewport: &Rectangle,
        translation: Vector,
        window: Size,
    ) -> Vec<overlay::Element<'b, Message, Theme, Renderer>> {
        overlay::from_children(
            &mut self.children,
            tree,
            layout,
            renderer,
            viewport,
            translation,
            window,
        )
    }
}

/// Whether an event moves or clicks a pointer, and so can land on a feature.
fn pointing(event: &Event) -> bool {
    matches!(
        event,
        Event::Mouse(
            mouse::Event::CursorMoved { .. }
                | mouse::Event::CursorLeft
                | mouse::Event::ButtonPressed(_)
                | mouse::Event::ButtonReleased(_)
        ) | Event::Touch(_)
    )
}

/// Whether an event is aimed at a place on screen, e.g. depends on coordinates
fn positional(event: &Event) -> bool {
    match event {
        Event::Mouse(event) => !matches!(event, mouse::Event::ButtonReleased(_)),
        Event::Touch(event) => !matches!(
            event,
            touch::Event::FingerLifted { .. } | touch::Event::FingerLost { .. }
        ),
        _ => false,
    }
}
