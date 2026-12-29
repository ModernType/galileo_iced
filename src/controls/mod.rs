#[allow(missing_docs)]
pub mod input;
mod recognizer;

use galileo::MapView;
use galileo::galileo_types::cartesian::{CartesianPoint2d, CartesianPoint3d, Point2, Vector2};
use iced_core::{Point, Rectangle, Vector, mouse};

use input::{Input, Motion, Scalar, drag, pinch, touch_drag, wheel};
use sealed::{Detect, Info, ReadMotion, ReadScalar};

pub(crate) use recognizer::{
    CLICK_DURATION, Context, DRAG_DISTANCE, Phase, Recognized, Recognizer,
};

mod sealed {
    use iced_core::{Vector, mouse};

    use super::recognizer::Recognized;

    #[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
    pub struct Info {
        pub button: Option<mouse::Button>,
        pub drags: bool,
        pub keys: bool,
        pub touch: bool,
    }

    pub trait Detect: 'static {
        fn reacts(&self, event: &Recognized) -> bool;

        fn info(&self) -> Info;
    }

    pub trait ReadMotion: Detect {
        fn motion(&self, event: &Recognized) -> Option<Vector>;
    }

    pub trait ReadScalar: Detect {
        fn scalar(&self, event: &Recognized) -> Option<f64>;
    }
}

/// Which action a [`Binding`] performs: for [`MapWidget::unbind`](crate::MapWidget::unbind),
/// and to tell bindings apart.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum MapAction {
    /// [`Pan`]
    Pan,
    /// [`Rotate`]
    Rotate,
    /// [`Tilt`]
    Tilt,
    /// [`Zoom`]
    Zoom,
    /// [`Select`]
    Select,
}

/// Moves the map with a [`Motion`]: the content follows it, in logical pixels.
///
/// ```
/// # use galileo_iced::{Binding, Pan};
/// # use galileo_iced::input::{Trigger, drag, key, wheel};
/// # use iced::keyboard::key::Named;
/// # use iced::mouse::Button;
/// # enum Message {}
/// let bindings: Vec<Binding<Message>> = vec![
///     Pan::with(drag(Button::Middle)),
///     // Trackpad scrolling pans, as in a document.
///     Pan::with(wheel()),
///     // The left arrow moves the content right, to show what lies west.
///     Pan::with(key(Named::ArrowLeft).pixels(100.0, 0.0)),
/// ];
/// ```
#[derive(Debug, Clone, Copy)]
pub struct Pan;

impl Pan {
    /// Binds panning to `input`.
    pub fn with<Message>(input: impl Motion) -> Binding<Message> {
        Binding::new(PanBy(Box::new(input)))
    }

    /// Left drag, one finger, and the centre of a pinch.
    pub fn default_controls<Message>() -> Vec<Binding<Message>> {
        vec![
            Self::with(drag(mouse::Button::Left)),
            Self::with(touch_drag()),
            Self::with(pinch()),
        ]
    }
}

/// Turns the map around the vertical axis with a [`Scalar`] read in radians,
/// counterclockwise.
///
/// A drag measures pixels, so scale it: [`Rotate::PER_PIXEL`] is galileo's rate.
///
/// ```
/// # use galileo_iced::{Binding, Rotate};
/// # use galileo_iced::input::{Input, Motion, Trigger, drag, key};
/// # use iced::keyboard::{Key, Modifiers};
/// # use iced::mouse::Button;
/// # enum Message {}
/// let bindings: Vec<Binding<Message>> = vec![
///     Rotate::with(drag((Modifiers::SHIFT, Button::Left)).x().scale(Rotate::PER_PIXEL)),
///     Rotate::with(key(Key::Character("q".into())).amount(15f64.to_radians())),
/// ];
/// ```
#[derive(Debug, Clone, Copy)]
pub struct Rotate;

impl Rotate {
    /// Radians per pixel dragged: galileo's rate.
    pub const PER_PIXEL: f64 = 0.005;

    /// Binds rotation to `input`.
    pub fn with<Message>(input: impl Scalar) -> Binding<Message> {
        Binding::new(RotateBy(Box::new(input)))
    }

    /// Horizontal movement of a Right drag.
    pub fn default_controls<Message>() -> Vec<Binding<Message>> {
        vec![Self::with(
            drag(mouse::Button::Right).x().scale(Self::PER_PIXEL),
        )]
    }
}

/// Tilts the map with a [`Scalar`] read in radians: positive tilts towards the
/// horizon, `0` looks straight down.
///
/// ```
/// # use galileo_iced::{Binding, Tilt};
/// # use galileo_iced::input::{Input, Motion, drag};
/// # use iced::mouse::Button;
/// # enum Message {}
/// // Dragging up tilts towards the horizon.
/// let tilt: Binding<Message> = Tilt::with(drag(Button::Right).y().scale(-Tilt::PER_PIXEL));
/// ```
#[derive(Debug, Clone, Copy)]
pub struct Tilt;

impl Tilt {
    /// Radians per pixel dragged: galileo's rate.
    pub const PER_PIXEL: f64 = 0.005;

    /// Binds tilting to `input`.
    pub fn with<Message>(input: impl Scalar) -> Binding<Message> {
        Binding::new(TiltBy(Box::new(input)))
    }

    /// Vertical movement of a Right drag: up tilts towards the horizon.
    pub fn default_controls<Message>() -> Vec<Binding<Message>> {
        vec![Self::with(
            drag(mouse::Button::Right).y().scale(-Self::PER_PIXEL),
        )]
    }
}

/// Zooms with a [`Scalar`] read in zoom levels: `+1` magnifies twice, `-1`
/// halves, around where the input happened.
///
/// A [`pinch`](input::pinch) already reads zoom levels. The wheel reads lines,
/// so scale it: [`Zoom::PER_WHEEL_LINE`] is galileo's rate.
///
/// ```
/// # use galileo_iced::{Binding, Zoom};
/// # use galileo_iced::input::{Input, Motion, Trigger, double_click, drag, pinch, wheel_with};
/// # use iced::keyboard::Modifiers;
/// # use iced::mouse::Button;
/// # enum Message {}
/// let bindings: Vec<Binding<Message>> = vec![
///     Zoom::with(wheel_with(Modifiers::CTRL).scale(Zoom::PER_WHEEL_LINE)),
///     Zoom::with(pinch()),
///     Zoom::with(double_click(Button::Left).amount(1.0)),
///     // 100 px up is one level in.
///     Zoom::with(drag((Modifiers::ALT, Button::Left)).y().scale(-0.01)),
/// ];
/// ```
#[derive(Debug, Clone, Copy)]
pub struct Zoom;

impl Zoom {
    /// Zoom levels per wheel line: galileo zooms 20 % a line, and
    /// `log2(1.2)` levels is 20 %.
    pub const PER_WHEEL_LINE: f64 = 0.263_034_405_833_793_8;

    /// Binds zooming to `input`.
    pub fn with<Message>(input: impl Scalar) -> Binding<Message> {
        Binding::new(ZoomBy(Box::new(input)))
    }

    /// The wheel and a pinch.
    pub fn default_controls<Message>() -> Vec<Binding<Message>> {
        vec![
            Self::with(wheel().scale(Self::PER_WHEEL_LINE)),
            Self::with(pinch()),
        ]
    }
}

/// Draws a selection box with a drag
#[derive(Debug, Clone, Copy)]
pub struct Select;

impl Select {
    /// Binds box selection to `input`
    pub fn with<Message>(
        input: impl Motion,
        on_select: impl Fn(&Selection) -> Message + 'static,
    ) -> Binding<Message> {
        let mut binding = Binding::new(SelectBy(Box::new(input)));
        binding.on_select = Some(Box::new(on_select));
        binding
    }
}

/// A box the user drew with a [`Select`] binding.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Selection {
    /// The box in logical pixels from the widget's top left corner
    pub rect: Rectangle,
}

impl Selection {
    pub(crate) fn between(a: Point, b: Point) -> Self {
        Self {
            rect: Rectangle {
                x: a.x.min(b.x),
                y: a.y.min(b.y),
                width: (a.x - b.x).abs(),
                height: (a.y - b.y).abs(),
            },
        }
    }
}

/// Every action's `default_controls`: what
/// [`MapWidget::default_controls`](crate::MapWidget::default_controls) adds.
/// A widget starts with none.
pub fn default_controls<Message>() -> Vec<Binding<Message>> {
    let mut controls = Pan::default_controls();
    controls.extend(Rotate::default_controls());
    controls.extend(Tilt::default_controls());
    controls.extend(Zoom::default_controls());
    controls
}

/// An action bound to its input. The trait object a [`Binding`] holds.
trait Act {
    fn action(&self) -> MapAction;

    fn input(&self) -> &dyn Detect;

    /// `view` moved by this action, or `None` if `event` is not its input's.
    fn apply(&self, view: &MapView, event: &Recognized, limits: &ViewLimits) -> Option<MapView>;
}

struct PanBy(Box<dyn ReadMotion>);
struct RotateBy(Box<dyn ReadScalar>);
struct TiltBy(Box<dyn ReadScalar>);
struct ZoomBy(Box<dyn ReadScalar>);
struct SelectBy(Box<dyn ReadMotion>);

impl Act for SelectBy {
    fn action(&self) -> MapAction {
        MapAction::Select
    }

    fn input(&self) -> &dyn Detect {
        &*self.0
    }

    fn apply(&self, _: &MapView, _: &Recognized, _: &ViewLimits) -> Option<MapView> {
        None
    }
}

impl Act for PanBy {
    fn action(&self) -> MapAction {
        MapAction::Pan
    }

    fn input(&self) -> &dyn Detect {
        &*self.0
    }

    fn apply(&self, view: &MapView, event: &Recognized, limits: &ViewLimits) -> Option<MapView> {
        let by = self.0.motion(event)?;

        Some(limits.clamp(pan(view, by, event.at)))
    }
}

impl Act for RotateBy {
    fn action(&self) -> MapAction {
        MapAction::Rotate
    }

    fn input(&self) -> &dyn Detect {
        &*self.0
    }

    fn apply(&self, view: &MapView, event: &Recognized, limits: &ViewLimits) -> Option<MapView> {
        let radians = self.0.scalar(event)?;

        Some(limits.clamp(view.with_rotation_z(view.rotation_z() + radians)))
    }
}

impl Act for TiltBy {
    fn action(&self) -> MapAction {
        MapAction::Tilt
    }

    fn input(&self) -> &dyn Detect {
        &*self.0
    }

    fn apply(&self, view: &MapView, event: &Recognized, limits: &ViewLimits) -> Option<MapView> {
        let radians = self.0.scalar(event)?;

        Some(limits.clamp(view.with_rotation_x(view.rotation_x() + radians)))
    }
}

impl Act for ZoomBy {
    fn action(&self) -> MapAction {
        MapAction::Zoom
    }

    fn input(&self) -> &dyn Detect {
        &*self.0
    }

    fn apply(&self, view: &MapView, event: &Recognized, limits: &ViewLimits) -> Option<MapView> {
        let levels = self.0.scalar(event)?;

        // Clamp the factor, not the result: clamping the resolution after
        // zooming around the anchor would leave the position moved towards
        // it, and a zoom held against the limit would pan.
        let resolution = limits.clamp_resolution(view.resolution() * 2f64.powf(-levels));
        let factor = resolution / view.resolution();

        Some(limits.clamp(zoom(view, factor, event.at)))
    }
}

type ViewHandler<Message> = Box<dyn Fn(&MapView) -> Message>;
type SelectHandler<Message> = Box<dyn Fn(&Selection) -> Message>;

/// An action bound to an input, with the messages it produces.
///
/// Made with [`Pan::with`], [`Rotate::with`], [`Tilt::with`] or [`Zoom::with`].
/// When several bindings of the same action match an event, the first one
/// wins; bindings of different actions all apply, which is how one Right drag
/// both rotates and tilts.
///
/// ```
/// # use galileo_iced::{Binding, Pan};
/// # use galileo_iced::input::drag;
/// # use galileo::MapView;
/// # enum Message { Settled(MapView) }
/// let pan: Binding<Message> = Pan::with(drag(iced::mouse::Button::Left))
///     .on_end(|view| Message::Settled(view.clone()));
/// ```
pub struct Binding<Message> {
    act: Box<dyn Act>,
    on_start: Option<ViewHandler<Message>>,
    on_change: Option<ViewHandler<Message>>,
    on_end: Option<ViewHandler<Message>>,
    on_select: Option<SelectHandler<Message>>,
}

impl<Message> Binding<Message> {
    fn new(act: impl Act + 'static) -> Self {
        Self {
            act: Box::new(act),
            on_start: None,
            on_change: None,
            on_end: None,
            on_select: None,
        }
    }

    pub(crate) fn select(&self, selection: &Selection) -> Option<Message> {
        self.on_select.as_ref().map(|f| f(selection))
    }

    /// The action this binding performs.
    pub fn action(&self) -> MapAction {
        self.act.action()
    }

    /// A message when the gesture starts, with the view before it moved.
    pub fn on_start(mut self, f: impl Fn(&MapView) -> Message + 'static) -> Self {
        self.on_start = Some(Box::new(f));
        self
    }

    /// A message every time the gesture moves the map, with the new view.
    /// Animated steps report every frame of the animation.
    pub fn on_change(mut self, f: impl Fn(&MapView) -> Message + 'static) -> Self {
        self.on_change = Some(Box::new(f));
        self
    }

    /// A message when the gesture is over: the button or finger is lifted, or
    /// the animation of a wheel, key or click step settles. Wheel ticks that
    /// arrive while an animation runs belong to the same gesture.
    pub fn on_end(mut self, f: impl Fn(&MapView) -> Message + 'static) -> Self {
        self.on_end = Some(Box::new(f));
        self
    }

    pub(crate) fn reacts(&self, event: &Recognized) -> bool {
        self.act.input().reacts(event)
    }

    pub(crate) fn info(&self) -> Info {
        self.act.input().info()
    }

    pub(crate) fn binds_keys(&self) -> bool {
        self.info().keys
    }

    pub(crate) fn binds_drag(&self) -> bool {
        self.info().drags
    }

    pub(crate) fn apply(
        &self,
        view: &MapView,
        event: &Recognized,
        limits: &ViewLimits,
    ) -> Option<MapView> {
        self.act.apply(view, event, limits)
    }

    pub(crate) fn message(&self, phase: Phase, view: &MapView) -> Option<Message> {
        let handler = match phase {
            Phase::Start => &self.on_start,
            Phase::Change => &self.on_change,
            Phase::End => &self.on_end,
        };

        handler.as_ref().map(|f| f(view))
    }
}

impl<Message> std::fmt::Debug for Binding<Message> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Binding")
            .field("action", &self.action())
            .finish_non_exhaustive()
    }
}

/// The bindings `event` triggers: the first match per action, in the order
/// actions are applied (Pan first, so a pinch zooms around where its centre
/// has moved to).
pub(crate) fn matching<'a, Message>(
    bindings: &'a [Binding<Message>],
    event: &Recognized,
) -> Vec<&'a Binding<Message>> {
    let mut matched: Vec<&Binding<Message>> = Vec::new();

    for binding in bindings {
        if binding.reacts(event) && !matched.iter().any(|m| m.action() == binding.action()) {
            matched.push(binding);
        }
    }

    matched.sort_by_key(|binding| binding.action());
    matched
}

/// Applies every binding in `bindings` to `view` for `event`.
pub(crate) fn apply<Message>(
    view: &MapView,
    bindings: &[&Binding<Message>],
    event: &Recognized,
    limits: &ViewLimits,
) -> MapView {
    bindings.iter().fold(view.clone(), |view, binding| {
        binding.apply(&view, event, limits).unwrap_or(view)
    })
}

/// The range of views user interaction may reach.
///
/// Only interaction is clamped: [`MapState::set_view`](crate::MapState::set_view)
/// goes wherever it is told.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ViewLimits {
    resolution: (f64, f64),
    tilt: (f64, f64),
    rotation: (f64, f64),
}

impl Default for ViewLimits {
    fn default() -> Self {
        const TOP: f64 = 156543.03392800014 / 8.0;

        Self {
            resolution: (TOP / 2.0f64.powi(16), TOP),
            tilt: (0.0, 80f64.to_radians()),
            rotation: (f64::MIN, f64::MAX),
        }
    }
}

impl ViewLimits {
    /// Limits the resolution, in map units per pixel: `min` is the most
    /// zoomed-in.
    pub fn resolution(mut self, min: f64, max: f64) -> Self {
        self.resolution = (min, max);
        self
    }

    /// Limits the tilt, in radians: `0.0` looks straight down.
    pub fn tilt(mut self, min: f64, max: f64) -> Self {
        self.tilt = (min, max);
        self
    }

    /// Limits the rotation, in radians, counterclockwise.
    pub fn rotation(mut self, min: f64, max: f64) -> Self {
        self.rotation = (min, max);
        self
    }

    /// Keeps the map looking straight down.
    pub fn no_tilt(self) -> Self {
        self.tilt(0.0, 0.0)
    }

    /// Keeps north up.
    pub fn no_rotation(self) -> Self {
        self.rotation(0.0, 0.0)
    }

    fn clamp_resolution(&self, resolution: f64) -> f64 {
        resolution.clamp(self.resolution.0, self.resolution.1)
    }

    /// Restates galileo's private `MapController::adjust_target_view`.
    fn clamp(&self, view: MapView) -> MapView {
        let resolution = self.clamp_resolution(view.resolution());
        let tilt = view.rotation_x().clamp(self.tilt.0, self.tilt.1);
        let rotation = view.rotation_z().clamp(self.rotation.0, self.rotation.1);

        let view = if resolution != view.resolution() {
            view.with_resolution(resolution)
        } else {
            view
        };

        if tilt != view.rotation_x() || rotation != view.rotation_z() {
            view.with_rotation(tilt, rotation)
        } else {
            view
        }
    }
}

fn point(p: Point) -> Point2 {
    Point2::new(p.x as f64, p.y as f64)
}

/// `view` moved so the content under `at - by` comes to `at`.
fn pan(view: &MapView, by: Vector, at: Point) -> MapView {
    if by == Vector::ZERO {
        return view.clone();
    }

    view.translate_by_pixels(point(at - by), point(at))
}

/// `view` with its resolution multiplied by `factor`, keeping the point under
/// `anchor` in place.
///
/// Restates galileo's `MapView::zoom`, which is `pub(crate)`. Where galileo
/// loses the position when `anchor` is off the map (above the horizon), this
/// zooms around the centre instead.
fn zoom(view: &MapView, factor: f64, anchor: Point) -> MapView {
    if factor == 1.0 {
        return view.clone();
    }

    let zoomed = view.with_resolution(view.resolution() * factor);

    let (Some(base), Some(position)) =
        (view.screen_to_map(point(anchor)), view.projected_position())
    else {
        return zoomed;
    };

    // `translate` moves the position *against* its argument.
    let k = 1.0 - factor;

    zoomed.translate(Vector2::new(
        (position.x() - base.x()) * k,
        (position.y() - base.y()) * k,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::controls::input::{Input, Trigger, click, key};
    use crate::controls::recognizer::Kind;
    use galileo::galileo_types::cartesian::Size as MapSize;
    use galileo::galileo_types::latlon;
    use iced_core::keyboard::{Key, Modifiers};

    type Bindings = Vec<Binding<()>>;

    fn view() -> MapView {
        MapView::new(&latlon!(37.566, 126.978), 100.0).with_size(MapSize::new(800.0, 600.0))
    }

    fn event(kind: Kind, at: Point) -> Recognized {
        Recognized {
            kind,
            phase: Phase::Change,
            at,
        }
    }

    fn right_drag(delta: Vector) -> Recognized {
        event(
            Kind::Drag {
                input: input::MouseInput::new(mouse::Button::Right),
                delta,
            },
            Point::new(400.0, 300.0),
        )
    }

    fn wheel_lines(lines: f64) -> Recognized {
        event(
            Kind::Wheel {
                modifiers: Modifiers::empty(),
                pixels: Vector::ZERO,
                lines,
            },
            Point::new(400.0, 300.0),
        )
    }

    fn actions(bindings: &[&Binding<()>]) -> Vec<MapAction> {
        bindings.iter().map(|b| b.action()).collect()
    }

    #[test]
    fn defaults_are_the_galileo_controls() {
        let b: Bindings = default_controls();

        let actions: Vec<_> = b.iter().map(|b| b.action()).collect();
        assert_eq!(
            actions,
            vec![
                MapAction::Pan,
                MapAction::Pan,
                MapAction::Pan,
                MapAction::Rotate,
                MapAction::Tilt,
                MapAction::Zoom,
                MapAction::Zoom,
            ]
        );
    }

    #[test]
    fn a_right_drag_rotates_and_tilts_at_galileos_rate() {
        let b: Bindings = default_controls();
        let start = view();
        let drag = right_drag(Vector::new(100.0, -100.0));

        let matched = matching(&b, &drag);
        assert_eq!(actions(&matched), vec![MapAction::Rotate, MapAction::Tilt]);

        let moved = apply(&start, &matched, &drag, &ViewLimits::default());

        // galileo: rotation_z += dx * 0.005, rotation_x -= dy * 0.005.
        assert!((moved.rotation_z() - 0.5).abs() < 1e-9);
        assert!((moved.rotation_x() - 0.5).abs() < 1e-9);
    }

    #[test]
    fn a_wheel_line_zooms_twenty_percent() {
        let b: Bindings = default_controls();
        let start = view();
        let tick = wheel_lines(1.0);

        let zoomed = apply(&start, &matching(&b, &tick), &tick, &ViewLimits::default());

        assert!((zoomed.resolution() - start.resolution() / 1.2).abs() < 1e-9);
    }

    #[test]
    fn scaling_the_wheel_changes_the_zoom_per_line() {
        let b: Bindings = vec![Zoom::with(input::wheel().scale(1.0))];
        let start = view();
        let tick = wheel_lines(1.0);

        let zoomed = apply(&start, &matching(&b, &tick), &tick, &ViewLimits::default());

        assert!((zoomed.resolution() - start.resolution() / 2.0).abs() < 1e-9);
    }

    #[test]
    fn a_negative_scale_reverses_the_direction() {
        let b: Bindings = vec![Rotate::with(
            input::drag(mouse::Button::Right).x().scale(-0.01),
        )];
        let drag = right_drag(Vector::new(10.0, 0.0));

        let rotated = apply(&view(), &matching(&b, &drag), &drag, &ViewLimits::default());

        assert!((rotated.rotation_z() + 0.1).abs() < 1e-9);
    }

    #[test]
    fn a_key_amount_rotates_by_exactly_that() {
        let b: Bindings = vec![Rotate::with(key(Key::Character("q".into())).amount(0.25))];
        let press = event(
            Kind::Key {
                key: Key::Character("q".into()),
                modified: Key::Character("q".into()),
                modifiers: Modifiers::empty(),
            },
            Point::new(400.0, 300.0),
        );

        let rotated = apply(
            &view(),
            &matching(&b, &press),
            &press,
            &ViewLimits::default(),
        );

        assert!((rotated.rotation_z() - 0.25).abs() < 1e-9);
    }

    #[test]
    fn a_shifted_character_matches_as_typed() {
        let plus: Bindings = vec![Zoom::with(key(Key::Character("+".into())).amount(1.0))];
        let ctrl_plus: Bindings = vec![Zoom::with(
            key(Key::Character("+".into()))
                .modifiers(Modifiers::CTRL)
                .amount(1.0),
        )];
        let typed = event(
            Kind::Key {
                key: Key::Character("=".into()),
                modified: Key::Character("+".into()),
                modifiers: Modifiers::SHIFT,
            },
            Point::ORIGIN,
        );

        assert!(plus[0].reacts(&typed));
        assert!(!ctrl_plus[0].reacts(&typed));
    }

    #[test]
    fn a_click_step_is_the_bindings_own() {
        let b: Bindings = vec![
            Pan::with(click(mouse::Button::Left).pixels(10.0, 0.0)),
            Zoom::with(click(mouse::Button::Left).amount(1.0)),
        ];
        let clicked = event(
            Kind::Click(input::MouseInput::new(mouse::Button::Left)),
            Point::new(400.0, 300.0),
        );
        let start = view();

        let matched = matching(&b, &clicked);
        assert_eq!(actions(&matched), vec![MapAction::Pan, MapAction::Zoom]);

        let moved = apply(&start, &matched, &clicked, &ViewLimits::default());
        assert!((moved.resolution() - start.resolution() / 2.0).abs() < 1e-9);
    }

    #[test]
    fn the_first_binding_of_an_action_wins_and_actions_are_ordered() {
        let b: Bindings = vec![
            Zoom::with(input::drag(mouse::Button::Right).y().scale(0.01)),
            Pan::with(input::drag(mouse::Button::Right).scale(2.0)),
            Pan::with(input::drag(mouse::Button::Right)),
        ];
        let drag = right_drag(Vector::new(10.0, 0.0));

        let matched = matching(&b, &drag);

        assert_eq!(actions(&matched), vec![MapAction::Pan, MapAction::Zoom]);
        assert!(std::ptr::eq(matched[0], &b[1]));
    }

    #[test]
    fn a_pinch_feeds_pan_with_its_centre_and_zoom_with_its_spread() {
        let b: Bindings = default_controls();
        let spread = event(
            Kind::Pinch {
                delta: Vector::new(5.0, 0.0),
                levels: 1.0,
            },
            Point::new(400.0, 300.0),
        );
        let start = view();

        let matched = matching(&b, &spread);
        assert_eq!(actions(&matched), vec![MapAction::Pan, MapAction::Zoom]);

        let moved = apply(&start, &matched, &spread, &ViewLimits::default());
        assert!((moved.resolution() - start.resolution() / 2.0).abs() < 1e-9);
    }

    #[test]
    fn zoom_is_clamped_without_moving_the_map() {
        let limits = ViewLimits::default().resolution(50.0, 200.0);
        let b: Bindings = vec![Zoom::with(input::wheel().scale(10.0))];
        let tick = event(
            Kind::Wheel {
                modifiers: Modifiers::empty(),
                pixels: Vector::ZERO,
                lines: 1.0,
            },
            Point::ORIGIN,
        );
        let matched = matching(&b, &tick);

        let zoomed = apply(&view(), &matched, &tick, &limits);
        assert_eq!(zoomed.resolution(), 50.0);

        // Held against the limit, further zooming changes nothing.
        let again = apply(&zoomed, &matched, &tick, &limits);
        assert_eq!(again.projected_position(), zoomed.projected_position());
    }

    #[test]
    fn zoom_keeps_the_anchor_in_place() {
        let start = view();
        let anchor = Point::new(100.0, 100.0);
        let under = start.screen_to_map(point(anchor)).unwrap();

        let zoomed = zoom(&start, 0.5, anchor);
        let after = zoomed.screen_to_map(point(anchor)).unwrap();

        // Galileo snaps the centre to whole pixels, so allow about one.
        assert!((under.x() - after.x()).abs() < zoomed.resolution());
        assert!((under.y() - after.y()).abs() < zoomed.resolution());
        assert_eq!(zoomed.resolution(), 50.0);
    }

    #[test]
    fn pan_moves_the_content_with_the_pointer() {
        let start = view();
        let under = start.screen_to_map(Point2::new(350.0, 300.0)).unwrap();

        let panned = pan(&start, Vector::new(50.0, 0.0), Point::new(400.0, 300.0));

        let now = panned.screen_to_map(Point2::new(400.0, 300.0)).unwrap();
        assert!((under.x() - now.x()).abs() < start.resolution());
    }

    #[test]
    fn tilt_is_clamped() {
        let b: Bindings = Tilt::default_controls();
        let drag = right_drag(Vector::new(0.0, -100.0));

        let tilted = apply(
            &view(),
            &matching(&b, &drag),
            &drag,
            &ViewLimits::default().no_tilt(),
        );

        assert_eq!(tilted.rotation_x(), 0.0);
    }
}
