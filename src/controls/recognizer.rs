//! Turns iced events into [`Recognized`] gestures.
//!
//! The widget recognises gestures itself rather than going through galileo's
//! `EventProcessor`: that one hardcodes its drag threshold, knows nothing of
//! keyboard modifiers, and folds iced's Back, Forward and extra buttons into
//! one `MouseButton::Other`.

use std::time::{Duration, Instant};

use iced_core::keyboard::{self, Key, Modifiers};
use iced_core::{Event, Point, Rectangle, Vector, mouse, touch};

use super::Binding;
use super::input::MouseInput;

/// How many logical pixels of trackpad scrolling make one wheel "line".
const PIXELS_PER_SCROLL_LINE: f32 = 50.0;

/// Scrolls smaller than this, in lines, are ignored as noise.
const SCROLL_EPSILON: f32 = 1e-4;

pub(crate) const DRAG_DISTANCE: f32 = 3.0;
pub(crate) const CLICK_DURATION: Duration = Duration::from_millis(500);
const DOUBLE_CLICK_WINDOW: Duration = Duration::from_millis(300);
const DOUBLE_CLICK_DISTANCE: f32 = 6.0;

/// How long a wheel step animates
const WHEEL_DURATION: Duration = Duration::from_millis(50);

/// How long a key or click step animates.
const STEP_DURATION: Duration = Duration::from_millis(100);

/// Where a gesture is in its life.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Phase {
    Start,
    Change,
    End,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Recognized {
    pub kind: Kind,
    pub(crate) phase: Phase,
    /// Anchor of a gesture
    pub at: Point,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Kind {
    Drag {
        input: MouseInput,
        delta: Vector,
    },
    TouchDrag {
        delta: Vector,
    },
    /// The centre of two fingers moved by `delta`, and they spread by
    /// `levels` doublings of their distance (negative when pinching in).
    Pinch {
        delta: Vector,
        levels: f64,
    },
    Wheel {
        modifiers: Modifiers,
        pixels: Vector,
        /// Up is positive.
        lines: f64,
    },
    Key {
        key: Key,
        modified: Key,
        modifiers: Modifiers,
    },
    Click(MouseInput),
    DoubleClick(MouseInput),
}

impl Kind {
    /// Whether the gesture animates instead of moving the map directly.
    pub(crate) fn is_discrete(&self) -> bool {
        matches!(
            self,
            Self::Wheel { .. } | Self::Key { .. } | Self::Click(_) | Self::DoubleClick(_)
        )
    }

    pub(crate) fn duration(&self) -> Duration {
        match self {
            Self::Wheel { .. } => WHEEL_DURATION,
            _ => STEP_DURATION,
        }
    }

    pub(crate) fn same_source(&self, other: &Kind) -> bool {
        match (self, other) {
            (Self::Drag { input: a, .. }, Self::Drag { input: b, .. }) => a == b,
            (Self::TouchDrag { .. }, Self::TouchDrag { .. })
            | (Self::Pinch { .. }, Self::Pinch { .. }) => true,
            (Self::Wheel { modifiers: a, .. }, Self::Wheel { modifiers: b, .. }) => a == b,
            (Self::Key { .. }, Self::Key { .. }) => self == other,
            (Self::Click(a), Self::Click(b)) | (Self::DoubleClick(a), Self::DoubleClick(b)) => {
                a == b
            }
            _ => false,
        }
    }

    /// The same source, measuring nothing: the event that starts or ends a
    /// gesture.
    fn still(&self) -> Kind {
        match self {
            Self::Drag { input, .. } => Self::Drag {
                input: *input,
                delta: Vector::ZERO,
            },
            Self::TouchDrag { .. } => Self::TouchDrag {
                delta: Vector::ZERO,
            },
            Self::Pinch { .. } => Self::Pinch {
                delta: Vector::ZERO,
                levels: 0.0,
            },
            other => other.clone(),
        }
    }
}

/// The event the recognizer is given, with what the widget knows about it.
pub(crate) struct Context {
    pub bounds: Rectangle,
    /// The pointer inside the map
    pub local: Option<Point>,
    pub claimed: bool,
    /// A draggable feature holds the pointer
    pub grabbed: bool,
}

/// A mouse button held down on the map.
#[derive(Debug, Clone, Copy)]
struct MouseDrag {
    input: MouseInput,
    at: Instant,
    start: Point,
    last: Point,
    /// The furthest the pointer has been from `start`
    travelled: f32,
    active: bool,
}

impl MouseDrag {
    fn is_click(&self) -> bool {
        !self.active && self.travelled <= DRAG_DISTANCE && self.at.elapsed() <= CLICK_DURATION
    }
}

#[derive(Debug, Clone, Copy)]
struct Finger {
    id: touch::Finger,
    start: Point,
    last: Point,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TouchGesture {
    None,
    Drag,
    Pinch,
}

#[derive(Debug, Clone, Copy)]
struct LastClick {
    input: MouseInput,
    at: Instant,
    position: Point,
}

#[derive(Debug)]
pub(crate) struct Recognizer {
    modifiers: Modifiers,
    mouse: Option<MouseDrag>,
    fingers: Vec<Finger>,
    touch: TouchGesture,
    last_click: Option<LastClick>,
    pub focused: bool,
}

impl Default for Recognizer {
    fn default() -> Self {
        Self {
            modifiers: Modifiers::empty(),
            mouse: None,
            fingers: Vec::new(),
            touch: TouchGesture::None,
            last_click: None,
            focused: false,
        }
    }
}

/// What the recognizer did with an event.
#[derive(Debug, Default)]
pub(crate) struct Outcome {
    pub gestures: Vec<Recognized>,
    pub capture: bool,
}

impl Outcome {
    fn push(&mut self, kind: Kind, phase: Phase, at: Point) {
        self.gestures.push(Recognized { kind, phase, at });
    }
}

/// Whether any binding reacts to `kind`.
fn wanted<Message>(bindings: &[Binding<Message>], kind: Kind) -> bool {
    let event = Recognized {
        kind,
        phase: Phase::Start,
        at: Point::ORIGIN,
    };

    bindings.iter().any(|binding| binding.reacts(&event))
}

impl Recognizer {
    /// The modifiers held now, which a press is matched with.
    pub fn modifiers(&self) -> Modifiers {
        self.modifiers
    }

    /// Whether a finger is down on the map.
    pub fn touching(&self) -> bool {
        !self.fingers.is_empty()
    }

    pub fn is_dragging(&self) -> bool {
        self.mouse.is_some_and(|drag| drag.active) || self.touch != TouchGesture::None
    }

    pub fn handle<Message>(
        &mut self,
        event: &Event,
        ctx: &Context,
        bindings: &[Binding<Message>],
    ) -> Outcome {
        let mut out = Outcome::default();
        let local =
            |position: Point| Point::new(position.x - ctx.bounds.x, position.y - ctx.bounds.y);

        match event {
            Event::Keyboard(keyboard::Event::ModifiersChanged(modifiers)) => {
                self.modifiers = *modifiers;
            }
            Event::Keyboard(keyboard::Event::KeyPressed {
                key,
                modified_key,
                modifiers,
                ..
            }) if self.focused => {
                let kind = Kind::Key {
                    key: key.clone(),
                    modified: modified_key.clone(),
                    modifiers: *modifiers,
                };

                if wanted(bindings, kind.clone()) {
                    let centre = Point::new(ctx.bounds.width / 2.0, ctx.bounds.height / 2.0);

                    out.push(kind, Phase::Change, centre);
                    out.capture = true;
                }
            }
            Event::Mouse(mouse::Event::ButtonPressed(button)) => {
                // Pressing anywhere else takes focus away, as it does from a
                // `text_input`, so arrow keys go back to the rest of the UI.
                self.focused = ctx.local.is_some();

                let Some(position) = ctx.local else {
                    return out;
                };

                // The press grabbed a feature: recording it would pan the map
                // under the feature, or count it toward a map double click.
                if ctx.grabbed {
                    out.capture = true;
                    return out;
                }

                // One button at a time, like galileo: a second button pressed
                // during a drag neither ends it nor starts another. The same
                // button again means its release was lost (outside the
                // window), so that one starts afresh.
                if self.mouse.is_some_and(|drag| drag.input.button != *button) {
                    out.capture = true;
                    return out;
                }

                self.mouse = Some(MouseDrag {
                    input: MouseInput {
                        button: *button,
                        modifiers: self.modifiers,
                    },
                    at: Instant::now(),
                    start: position,
                    last: position,
                    travelled: 0.0,
                    active: false,
                });

                // A press that some binding could use belongs to the map; any
                // other is left to the widgets around it.
                out.capture = bindings
                    .iter()
                    .any(|binding| binding.info().button == Some(*button));
            }
            Event::Mouse(mouse::Event::CursorMoved { position }) => {
                let Some(drag) = &mut self.mouse else {
                    return out;
                };

                let position = local(*position);

                // Tracked even for a button no drag is bound to, which is
                // what tells a click from a press that wandered off.
                drag.travelled = drag.travelled.max(drag.start.distance(position));

                let kind = Kind::Drag {
                    input: drag.input,
                    delta: position - drag.last,
                };

                if !drag.active {
                    if drag.travelled <= DRAG_DISTANCE || !wanted(bindings, kind.still()) {
                        return out;
                    }

                    drag.active = true;
                    out.push(kind.still(), Phase::Start, drag.start);
                }

                drag.last = position;
                out.push(kind, Phase::Change, position);
                out.capture = true;
            }
            Event::Mouse(mouse::Event::ButtonReleased(button)) => {
                let Some(drag) = self.mouse.filter(|drag| drag.input.button == *button) else {
                    return out;
                };

                self.mouse = None;

                if drag.active {
                    out.push(
                        Kind::Drag {
                            input: drag.input,
                            delta: Vector::ZERO,
                        },
                        Phase::End,
                        drag.last,
                    );
                    out.capture = true;
                    self.last_click = None;
                    return out;
                }

                if ctx.claimed || !drag.is_click() {
                    self.last_click = None;
                    return out;
                }

                if wanted(bindings, Kind::Click(drag.input)) {
                    out.push(Kind::Click(drag.input), Phase::Change, drag.start);
                    out.capture = true;
                }

                let now = Instant::now();
                let click = LastClick {
                    input: drag.input,
                    at: now,
                    position: drag.start,
                };

                let double = self.last_click.take().is_some_and(|last| {
                    last.input == click.input
                        && now.saturating_duration_since(last.at) <= DOUBLE_CLICK_WINDOW
                        && last.position.distance(click.position) < DOUBLE_CLICK_DISTANCE
                });

                if !double {
                    self.last_click = Some(click);
                } else if wanted(bindings, Kind::DoubleClick(drag.input)) {
                    out.push(Kind::DoubleClick(drag.input), Phase::Change, drag.start);
                    out.capture = true;
                }
            }
            Event::Mouse(mouse::Event::WheelScrolled { delta }) => {
                let Some(position) = ctx.local else {
                    return out;
                };

                let (pixels, lines) = match delta {
                    mouse::ScrollDelta::Lines { x, y } => (
                        Vector::new(x * PIXELS_PER_SCROLL_LINE, y * PIXELS_PER_SCROLL_LINE),
                        *y,
                    ),
                    mouse::ScrollDelta::Pixels { x, y } => {
                        (Vector::new(*x, *y), y / PIXELS_PER_SCROLL_LINE)
                    }
                };

                let kind = Kind::Wheel {
                    modifiers: self.modifiers,
                    pixels,
                    lines: lines as f64,
                };

                if !wanted(bindings, kind.clone()) {
                    return out;
                }

                // Captured even when too small to act on: the map owns this
                // wheel, so a trickle of trackpad momentum must not leak out
                // and scroll whatever is behind it.
                out.capture = true;

                if lines.abs() < SCROLL_EPSILON && pixels.x.abs() < SCROLL_EPSILON {
                    return out;
                }

                out.push(kind, Phase::Change, position);
            }
            Event::Touch(event) => self.touch(event, ctx, bindings, &mut out),
            _ => {}
        }

        out
    }

    fn touch<Message>(
        &mut self,
        event: &touch::Event,
        ctx: &Context,
        bindings: &[Binding<Message>],
        out: &mut Outcome,
    ) {
        let local =
            |position: Point| Point::new(position.x - ctx.bounds.x, position.y - ctx.bounds.y);

        let touch_drag = Kind::TouchDrag {
            delta: Vector::ZERO,
        };
        let pinch = Kind::Pinch {
            delta: Vector::ZERO,
            levels: 0.0,
        };

        match *event {
            touch::Event::FingerPressed { id, position } => {
                if ctx.local.is_none() && self.fingers.is_empty() {
                    return;
                }

                // As for the mouse: a finger holding a feature, or one added
                // while a feature is held, must not pan or pinch.
                if ctx.grabbed {
                    out.capture = true;
                    return;
                }

                let position = local(position);

                // A finger id cannot be down twice; a stale one would never
                // be lifted.
                self.fingers.retain(|finger| finger.id != id);

                // A second finger turns a one-finger drag into a pinch.
                if self.touch == TouchGesture::Drag {
                    out.push(touch_drag, Phase::End, self.fingers[0].last);
                    self.touch = TouchGesture::None;
                }

                self.fingers.push(Finger {
                    id,
                    start: position,
                    last: position,
                });

                out.capture = bindings.iter().any(|binding| binding.info().touch);
            }
            touch::Event::FingerMoved { id, position } => {
                let Some(index) = self.fingers.iter().position(|finger| finger.id == id) else {
                    return;
                };

                let position = local(position);

                match self.fingers.len() {
                    1 => {
                        let finger = self.fingers[0];

                        if self.touch == TouchGesture::None {
                            if finger.start.distance(position) <= DRAG_DISTANCE
                                || !wanted(bindings, touch_drag.clone())
                            {
                                return;
                            }

                            self.touch = TouchGesture::Drag;
                            out.push(touch_drag, Phase::Start, finger.start);
                        }

                        out.push(
                            Kind::TouchDrag {
                                delta: position - finger.last,
                            },
                            Phase::Change,
                            position,
                        );
                        out.capture = true;
                    }
                    2 => {
                        let other = self.fingers[1 - index].last;
                        let last = self.fingers[index].last;

                        if self.touch == TouchGesture::None {
                            if !wanted(bindings, pinch.clone()) {
                                self.fingers[index].last = position;
                                return;
                            }

                            self.touch = TouchGesture::Pinch;
                            out.push(pinch, Phase::Start, midpoint(other, last));
                        }

                        let before = other.distance(last) as f64;
                        let after = other.distance(position) as f64;
                        let centre = midpoint(other, position);

                        // Both distances use the other finger's current
                        // position; galileo mixes the moving finger's old and
                        // new ones.
                        let levels = if before > f64::EPSILON && after > f64::EPSILON {
                            (after / before).log2()
                        } else {
                            0.0
                        };

                        out.push(
                            Kind::Pinch {
                                delta: centre - midpoint(other, last),
                                levels,
                            },
                            Phase::Change,
                            // The actions pan before they zoom, so the zoom
                            // is anchored where the centre is now.
                            centre,
                        );
                        out.capture = true;
                    }
                    // Three or more fingers: not a gesture the map knows.
                    _ => {}
                }

                self.fingers[index].last = position;
            }
            touch::Event::FingerLifted { id, .. } | touch::Event::FingerLost { id, .. } => {
                let Some(index) = self.fingers.iter().position(|finger| finger.id == id) else {
                    return;
                };

                let lifted = self.fingers.remove(index);

                match self.touch {
                    TouchGesture::Drag => {
                        out.push(touch_drag, Phase::End, lifted.last);
                        self.touch = TouchGesture::None;
                        out.capture = true;
                    }
                    TouchGesture::Pinch if self.fingers.len() < 2 => {
                        out.push(pinch, Phase::End, lifted.last);
                        self.touch = TouchGesture::None;
                        out.capture = true;

                        // The finger left behind starts afresh, so it has to
                        // travel the threshold before it drags.
                        for finger in &mut self.fingers {
                            finger.start = finger.last;
                        }
                    }
                    _ => {}
                }
            }
        }
    }
}

impl iced_core::widget::operation::Focusable for Recognizer {
    fn is_focused(&self) -> bool {
        self.focused
    }

    fn focus(&mut self) {
        self.focused = true;
    }

    fn unfocus(&mut self) {
        self.focused = false;
    }
}

fn midpoint(a: Point, b: Point) -> Point {
    Point::new((a.x + b.x) / 2.0, (a.y + b.y) / 2.0)
}
