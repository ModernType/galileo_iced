use iced_core::keyboard::{Key, Modifiers};
use iced_core::{Vector, mouse};

use super::recognizer::{Kind, Recognized};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
/// Input made with mouse and optionally holding some modifiers
pub struct MouseInput {
    /// The button that was pressed
    pub button: mouse::Button,
    /// The modifiers that were held while the button was pressed
    pub modifiers: Modifiers,
}

impl MouseInput {
    /// Creates a new [`MouseInput`] without any modifiers
    pub fn new(button: mouse::Button) -> Self {
        Self {
            button,
            modifiers: Modifiers::empty(),
        }
    }
}

impl From<mouse::Button> for MouseInput {
    fn from(button: mouse::Button) -> Self {
        Self::new(button)
    }
}

impl From<(Modifiers, mouse::Button)> for MouseInput {
    fn from((modifiers, button): (Modifiers, mouse::Button)) -> Self {
        Self { button, modifiers }
    }
}

use super::sealed::{Detect, Info, ReadMotion, ReadScalar};

/// Represents any input to the map
pub trait Input: Detect + Sized {
    /// Scales the input by a `factor`
    fn scale(self, factor: f64) -> Scaled<Self> {
        Scaled {
            input: self,
            factor,
        }
    }
}

#[diagnostic::on_unimplemented(
    message = "`{Self}` does not measure a movement, so it cannot drive `Pan`",
    note = "a key or click measures nothing: give it a step with `.pixels(x, y)`"
)]
/// Represents an input represented by a Vector
pub trait Motion: Input + ReadMotion {
    /// Returns the x-axis of the motion that implements `Scalar`
    fn x(self) -> AxisX<Self> {
        AxisX(self)
    }

    /// Returns the y-axis of the motion that implements `Scalar`
    fn y(self) -> AxisY<Self> {
        AxisY(self)
    }
}

/// An input that measures one number.
///
/// The unit is the input's own: pixels for an axis of a [`Motion`], lines for
/// the [`wheel`], zoom levels for a [`pinch`]. Bound to an action, the number
/// is read in the action's unit, so convert with [`Input::scale`].
#[diagnostic::on_unimplemented(
    message = "`{Self}` does not measure a single number, so it cannot drive `Rotate`, `Tilt` or `Zoom`",
    note = "take one axis of a movement with `.x()` or `.y()`, then convert its pixels with `.scale(k)`",
    note = "a key or click measures nothing: give it an amount with `.amount(v)`"
)]
pub trait Scalar: Input + ReadScalar {}

/// An input that measures nothing: a key, a click, a double click.
pub trait Trigger: Input {
    /// Moves the content by `(x, y)` logical pixels each time it fires.
    fn pixels(self, x: f32, y: f32) -> Pixels<Self> {
        Pixels {
            trigger: self,
            step: Vector::new(x, y),
        }
    }

    /// Reads as `amount` each time it fires, in the unit of the action it is
    /// bound to: radians for [`Rotate`](crate::Rotate), zoom levels for
    /// [`Zoom`](crate::Zoom).
    fn amount(self, amount: f64) -> Amount<Self> {
        Amount {
            trigger: self,
            amount,
        }
    }
}

/// Dragging with a mouse button.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Drag(MouseInput);

/// Dragging with `button`, or `(Modifiers, Button)`
pub fn drag(button: impl Into<MouseInput>) -> Drag {
    Drag(button.into())
}

impl Detect for Drag {
    fn reacts(&self, event: &Recognized) -> bool {
        matches!(&event.kind, Kind::Drag { input, .. } if *input == self.0)
    }

    fn info(&self) -> Info {
        Info {
            button: Some(self.0.button),
            drags: true,
            ..Info::default()
        }
    }
}

impl ReadMotion for Drag {
    fn motion(&self, event: &Recognized) -> Option<Vector> {
        match &event.kind {
            Kind::Drag { input, delta } if *input == self.0 => Some(*delta),
            _ => None,
        }
    }
}

impl Input for Drag {}
impl Motion for Drag {}

/// The mouse wheel or trackpad scrolling. Made by [`wheel`] or [`wheel_with`].
///
/// A [`Scalar`] of lines scrolled, up positive, and a [`Motion`] of the
/// pixels scrolled, for panning with a trackpad.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Wheel(Modifiers);

/// The wheel with no modifiers held.
pub fn wheel() -> Wheel {
    Wheel(Modifiers::empty())
}

/// The wheel with `modifiers` held. Scrolling with other modifiers is not
/// captured, so it reaches the widgets around the map: bind only
/// `wheel_with(Modifiers::CTRL)` and a plain wheel scrolls the page.
pub fn wheel_with(modifiers: Modifiers) -> Wheel {
    Wheel(modifiers)
}

impl Detect for Wheel {
    fn reacts(&self, event: &Recognized) -> bool {
        matches!(&event.kind, Kind::Wheel { modifiers, .. } if *modifiers == self.0)
    }

    fn info(&self) -> Info {
        Info::default()
    }
}

impl ReadMotion for Wheel {
    fn motion(&self, event: &Recognized) -> Option<Vector> {
        match &event.kind {
            Kind::Wheel {
                modifiers, pixels, ..
            } if *modifiers == self.0 => Some(*pixels),
            _ => None,
        }
    }
}

impl ReadScalar for Wheel {
    fn scalar(&self, event: &Recognized) -> Option<f64> {
        match &event.kind {
            Kind::Wheel {
                modifiers, lines, ..
            } if *modifiers == self.0 => Some(*lines),
            _ => None,
        }
    }
}

impl Input for Wheel {}
impl Motion for Wheel {}
impl Scalar for Wheel {}

/// One finger moving on a touch screen.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TouchDrag;

/// One finger moving on a touch screen.
pub fn touch_drag() -> TouchDrag {
    TouchDrag
}

impl Detect for TouchDrag {
    fn reacts(&self, event: &Recognized) -> bool {
        matches!(event.kind, Kind::TouchDrag { .. })
    }

    fn info(&self) -> Info {
        Info {
            touch: true,
            ..Info::default()
        }
    }
}

impl ReadMotion for TouchDrag {
    fn motion(&self, event: &Recognized) -> Option<Vector> {
        match event.kind {
            Kind::TouchDrag { delta } => Some(delta),
            _ => None,
        }
    }
}

impl Input for TouchDrag {}
impl Motion for TouchDrag {}

/// Two fingers on a touch screen.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Pinch;

/// Two fingers on a touch screen.
pub fn pinch() -> Pinch {
    Pinch
}

impl Detect for Pinch {
    fn reacts(&self, event: &Recognized) -> bool {
        matches!(event.kind, Kind::Pinch { .. })
    }

    fn info(&self) -> Info {
        Info {
            touch: true,
            ..Info::default()
        }
    }
}

impl ReadMotion for Pinch {
    fn motion(&self, event: &Recognized) -> Option<Vector> {
        match event.kind {
            Kind::Pinch { delta, .. } => Some(delta),
            _ => None,
        }
    }
}

impl ReadScalar for Pinch {
    fn scalar(&self, event: &Recognized) -> Option<f64> {
        match event.kind {
            Kind::Pinch { levels, .. } => Some(levels),
            _ => None,
        }
    }
}

impl Input for Pinch {}
impl Motion for Pinch {}
impl Scalar for Pinch {}

/// A key, while the map has focus.
#[derive(Debug, Clone, PartialEq)]
pub struct KeyInput {
    key: Key,
    modifiers: Modifiers,
}

/// A key with no modifiers held.
pub fn key(key: impl Into<Key>) -> KeyInput {
    KeyInput {
        key: key.into(),
        modifiers: Modifiers::empty(),
    }
}

impl KeyInput {
    /// The modifiers that have to be held.
    pub fn modifiers(mut self, modifiers: Modifiers) -> Self {
        self.modifiers = modifiers;
        self
    }
}

impl Detect for KeyInput {
    fn reacts(&self, event: &Recognized) -> bool {
        let Kind::Key {
            key,
            modified,
            modifiers,
        } = &event.kind
        else {
            return false;
        };

        (self.key == *key && self.modifiers == *modifiers)
            || (self.key == *modified
                && self.modifiers.difference(Modifiers::SHIFT)
                    == modifiers.difference(Modifiers::SHIFT))
    }

    fn info(&self) -> Info {
        Info {
            keys: true,
            ..Info::default()
        }
    }
}

impl Input for KeyInput {}
impl Trigger for KeyInput {}

/// A click: a press and release that neither dragged nor took longer than a
/// click may.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Click(MouseInput);

/// A click with `button`, or `(Modifiers, Button)`. Fires where the button
/// went down.
pub fn click(button: impl Into<MouseInput>) -> Click {
    Click(button.into())
}

impl Detect for Click {
    fn reacts(&self, event: &Recognized) -> bool {
        matches!(&event.kind, Kind::Click(input) if *input == self.0)
    }

    fn info(&self) -> Info {
        Info {
            button: Some(self.0.button),
            ..Info::default()
        }
    }
}

impl Input for Click {}
impl Trigger for Click {}

/// A double click.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DoubleClick(MouseInput);

/// A double click with `button`, or `(Modifiers, Button)`. Fires where the
/// second click went down.
pub fn double_click(button: impl Into<MouseInput>) -> DoubleClick {
    DoubleClick(button.into())
}

impl Detect for DoubleClick {
    fn reacts(&self, event: &Recognized) -> bool {
        matches!(&event.kind, Kind::DoubleClick(input) if *input == self.0)
    }

    fn info(&self) -> Info {
        Info {
            button: Some(self.0.button),
            ..Info::default()
        }
    }
}

impl Input for DoubleClick {}
impl Trigger for DoubleClick {}

/// An input with what it measures multiplied.
#[derive(Debug, Clone, PartialEq)]
pub struct Scaled<I> {
    input: I,
    factor: f64,
}

impl<I: Detect> Detect for Scaled<I> {
    fn reacts(&self, event: &Recognized) -> bool {
        self.input.reacts(event)
    }

    fn info(&self) -> Info {
        self.input.info()
    }
}

impl<I: ReadMotion> ReadMotion for Scaled<I> {
    fn motion(&self, event: &Recognized) -> Option<Vector> {
        self.input.motion(event).map(|v| v * self.factor as f32)
    }
}

impl<I: ReadScalar> ReadScalar for Scaled<I> {
    fn scalar(&self, event: &Recognized) -> Option<f64> {
        self.input.scalar(event).map(|v| v * self.factor)
    }
}

impl<I: Input> Input for Scaled<I> {}
impl<I: Motion> Motion for Scaled<I> {}
impl<I: Scalar> Scalar for Scaled<I> {}

/// The horizontal component of a [`Motion`].
#[derive(Debug, Clone, PartialEq)]
pub struct AxisX<M>(M);

/// The vertical component of a [`Motion`].
#[derive(Debug, Clone, PartialEq)]
pub struct AxisY<M>(M);

impl<M: Detect> Detect for AxisX<M> {
    fn reacts(&self, event: &Recognized) -> bool {
        self.0.reacts(event)
    }

    fn info(&self) -> Info {
        self.0.info()
    }
}

impl<M: ReadMotion> ReadScalar for AxisX<M> {
    fn scalar(&self, event: &Recognized) -> Option<f64> {
        self.0.motion(event).map(|v| v.x as f64)
    }
}

impl<M: Detect> Detect for AxisY<M> {
    fn reacts(&self, event: &Recognized) -> bool {
        self.0.reacts(event)
    }

    fn info(&self) -> Info {
        self.0.info()
    }
}

impl<M: ReadMotion> ReadScalar for AxisY<M> {
    fn scalar(&self, event: &Recognized) -> Option<f64> {
        self.0.motion(event).map(|v| v.y as f64)
    }
}

impl<M: Motion> Input for AxisX<M> {}
impl<M: Motion> Scalar for AxisX<M> {}
impl<M: Motion> Input for AxisY<M> {}
impl<M: Motion> Scalar for AxisY<M> {}

/// A [`Trigger`] that moves the content a fixed step.
#[derive(Debug, Clone, PartialEq)]
pub struct Pixels<T> {
    trigger: T,
    step: Vector,
}

impl<T: Detect> Detect for Pixels<T> {
    fn reacts(&self, event: &Recognized) -> bool {
        self.trigger.reacts(event)
    }

    fn info(&self) -> Info {
        self.trigger.info()
    }
}

impl<T: Detect> ReadMotion for Pixels<T> {
    fn motion(&self, event: &Recognized) -> Option<Vector> {
        self.trigger.reacts(event).then_some(self.step)
    }
}

impl<T: Trigger> Input for Pixels<T> {}
impl<T: Trigger> Motion for Pixels<T> {}

/// A [`Trigger`] that reads as a fixed number.
#[derive(Debug, Clone, PartialEq)]
pub struct Amount<T> {
    trigger: T,
    amount: f64,
}

impl<T: Detect> Detect for Amount<T> {
    fn reacts(&self, event: &Recognized) -> bool {
        self.trigger.reacts(event)
    }

    fn info(&self) -> Info {
        self.trigger.info()
    }
}

impl<T: Detect> ReadScalar for Amount<T> {
    fn scalar(&self, event: &Recognized) -> Option<f64> {
        self.trigger.reacts(event).then_some(self.amount)
    }
}

impl<T: Trigger> Input for Amount<T> {}
impl<T: Trigger> Scalar for Amount<T> {}
