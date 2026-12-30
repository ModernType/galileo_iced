use std::cell::OnceCell;

use galileo::galileo_types::geo::impls::GeoPoint2d;
use galileo::layer::feature_layer::FeatureId;
use galileo::{LayerCollection, MapView};
use iced_core::{Event, Point, Rectangle, mouse, touch};

use crate::controls::DRAG_DISTANCE;
use crate::controls::input::MouseInput;
use crate::feature::{HitContext, find_layer, find_visible_layer};
use crate::state::{FeatureLayerKey, LayerKey, unproject};

/// A feature of an attached layer, by the layer's key
pub(crate) type Target = (LayerKey, FeatureId);

/// A pointer event on a feature of one layer.
///
/// ```no_run
/// # use galileo_iced::FeatureEvent;
/// # use galileo::layer::FeatureId;
/// # enum Message { Clicked(FeatureId), Hovered(Option<String>) }
/// # struct City { name: String }
/// # fn handler(event: FeatureEvent<'_, City>) -> Option<Message> {
/// match event {
///     FeatureEvent::Clicked(hit) => Some(Message::Clicked(hit.id)),
///     FeatureEvent::Entered(hit) => Some(Message::Hovered(Some(hit.data.name.clone()))),
///     FeatureEvent::Exited(_) => Some(Message::Hovered(None)),
///     _ => None,
/// }
/// # }
/// ```
pub enum FeatureEvent<'a, T> {
    /// A button went down on the feature.
    Pressed(FeatureHit<'a, T>),
    /// A button came up over the feature.
    Released(FeatureHit<'a, T>),
    /// The feature was pressed and released without the pointer going
    /// anywhere much in between.
    ///
    /// Returning a message for it claims the click: the widget's own
    /// [`on_click`](crate::MapWidget::on_click) stays quiet, so one click
    /// produces one message.
    Clicked(FeatureHit<'a, T>),
    /// The pointer came over the feature. On touch, a finger went down on it.
    Entered(FeatureHit<'a, T>),
    /// The pointer left the feature, or a finger lifted off it
    Exited(FeatureId),
    /// A press on a [`draggable`](Features::draggable) feature
    DragStarted(FeatureDrag<'a, T>),
    /// The pointer moved while dragging a feature.
    Dragged(FeatureDrag<'a, T>),
    /// The drag was released
    DragEnded(FeatureDrag<'a, T>),
}

/// One step of a drag on a feature.
///
/// Positions are absolute — where the drag began and where the pointer is
/// now — so the application decides what the move means: follow the
/// pointer, snap, constrain, or refuse.
pub struct FeatureDrag<'a, T> {
    /// The feature, and where the pointer is now.
    /// `button` is the dragging button, `None` on touch.
    pub hit: FeatureHit<'a, T>,
    /// Where the press went down in logical pixels
    pub start: Point,
    /// Where on the map the press went down.
    pub start_position: Option<GeoPoint2d>,
}

/// The feature an event landed on, and where.
pub struct FeatureHit<'a, T> {
    /// The feature's id used to identify it. Used in [`LayerState::modify`](crate::LayerState::modify).
    pub id: FeatureId,
    /// The feature's data
    pub data: &'a T,
    /// Which button, for press, release and click. `None` for touch and hover.
    pub button: Option<mouse::Button>,
    /// Where in the widget the pointer was, in logical pixels from the top
    /// left corner.
    pub cursor: Point,
    /// Where on the map the pointer was.
    pub position: Option<GeoPoint2d>,
}

/// Which [`FeatureEvent`] to build, for the widget's side of the dispatch.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Kind {
    Press,
    Release,
    Click,
    DoubleClick,
    Enter,
    Exit,
    DragStart,
    Drag,
    DragEnd,
}

pub(crate) struct EventContext<'a> {
    pub button: Option<mouse::Button>,
    pub cursor: Point,
    view: &'a MapView,
    /// Computed once a handler actually reads it, and at most once per event.
    position: OnceCell<Option<GeoPoint2d>>,
    /// Where the drag began, for the drag kinds.
    drag: Option<(Point, Option<GeoPoint2d>)>,
}

impl<'a> EventContext<'a> {
    pub fn new(button: Option<mouse::Button>, cursor: Point, view: &'a MapView) -> Self {
        Self {
            button,
            cursor,
            view,
            position: OnceCell::new(),
            drag: None,
        }
    }

    /// The context of one step of `grab`, with the pointer at `cursor`.
    pub fn for_grab(grab: &Grab, cursor: Point, view: &'a MapView) -> Self {
        Self {
            drag: Some((grab.start, grab.start_position)),
            ..Self::new(grab.pointer.button(), cursor, view)
        }
    }

    fn position(&self) -> Option<GeoPoint2d> {
        *self
            .position
            .get_or_init(|| unproject(self.view, self.cursor))
    }
}

type Handler<T, Message> = Box<dyn Fn(FeatureEvent<'_, T>) -> Option<Message>>;
type HitHandler<T, Message> = Box<dyn Fn(FeatureHit<'_, T>) -> Option<Message>>;

pub(crate) const DOUBLE_CLICK_WINDOW: std::time::Duration = std::time::Duration::from_millis(200);

pub(crate) const DOUBLE_CLICK_DISTANCE: f32 = 6.0;

/// The handler for the features of one layer, attached to the widget with
/// [`MapWidget::features`](crate::MapWidget::features).
///
/// ```no_run
/// # use galileo_iced::{FeatureEvent, FeatureLayerKey, Features, MapState, MapWidget};
/// # use iced::{Element, Widget, mouse};
/// # #[derive(Debug, Clone)]
/// # enum Message { Clicked(galileo::layer::FeatureId) }
/// # struct City;
/// fn view(map: &MapState, cities: FeatureLayerKey<City>) -> impl Widget<Message> {
///     MapWidget::<_, Element<'static, Message>>::new(map).features(
///         Features::new(cities)
///             .on_event(|event| match event {
///                 FeatureEvent::Clicked(hit) => Some(Message::Clicked(hit.id)),
///                 _ => None,
///             })
///             .interaction(mouse::Interaction::Pointer),
///     )
/// }
/// ```
///
/// The handler runs with the map locked, which is what lets it borrow the
/// payload. It must not call back into the [`MapState`](crate::MapState):
/// that would wait on the same lock forever. Build a message and do the work
/// in your `update`, which is where the [`FeatureId`] is meant to be used.
pub struct Features<T, Message> {
    key: FeatureLayerKey<T>,
    on_event: Option<Handler<T, Message>>,
    on_double_click: Option<HitHandler<T, Message>>,
    interaction: Option<mouse::Interaction>,
    drag: Option<MouseInput>,
}

impl<T, Message> Features<T, Message> {
    /// The features of the layer `key` names, with no handler yet.
    pub fn new(key: FeatureLayerKey<T>) -> Self {
        Self {
            key,
            on_event: None,
            on_double_click: None,
            interaction: None,
            drag: None,
        }
    }

    /// Sets the handler for every pointer event on the layer's features.
    /// Return `None` for the events you are not interested in.
    pub fn on_event(
        mut self,
        f: impl Fn(FeatureEvent<'_, T>) -> Option<Message> + 'static,
    ) -> Self {
        self.on_event = Some(Box::new(f));
        self
    }

    /// Sets the handler for every pointer event on the layer's features if provided.
    /// Return `None` for the events you are not interested in.
    pub fn on_event_maybe(
        mut self,
        f: Option<impl Fn(FeatureEvent<'_, T>) -> Option<Message> + 'static>,
    ) -> Self {
        if let Some(f) = f {
            self.on_event = Some(Box::new(f));
        }
        self
    }

    /// Sets the handler for double clicks: two clicks on the same feature, with
    /// the same button.
    pub fn on_double_click(
        mut self,
        f: impl Fn(FeatureHit<'_, T>) -> Option<Message> + 'static,
    ) -> Self {
        self.on_double_click = Some(Box::new(f));
        self
    }

    /// The mouse cursor to show while a feature of this layer is under the
    /// pointer, in place of the map's grab cursor.
    pub fn interaction(mut self, interaction: mouse::Interaction) -> Self {
        self.interaction = Some(interaction);
        self
    }

    /// Lets the layer's features be dragged with `input`, or with one finger.
    ///
    /// A press on a feature with exactly this button and these modifiers
    /// belongs to the feature: the map does not pan, and does not count it
    /// toward its own click or double click bindings.
    ///
    /// The crate doesn't move anything, the user must update the state themselves.
    ///
    /// ```no_run
    /// # use galileo_iced::{FeatureEvent, FeatureLayerKey, Features};
    /// # use galileo::galileo_types::geo::impls::GeoPoint2d;
    /// # use galileo::layer::FeatureId;
    /// # use iced::keyboard::Modifiers;
    /// # use iced::mouse::Button;
    /// # enum Message { Moved(FeatureId, GeoPoint2d, GeoPoint2d) }
    /// # struct City;
    /// # fn layer(cities: FeatureLayerKey<City>) -> Features<City, Message> {
    /// Features::new(cities)
    ///     .draggable((Modifiers::ALT, Button::Left))
    ///     .on_event(|event| match event {
    ///         FeatureEvent::Dragged(drag) => Some(Message::Moved(
    ///             drag.hit.id,
    ///             drag.start_position?,
    ///             drag.hit.position?,
    ///         )),
    ///         _ => None,
    ///     })
    /// # }
    /// ```
    pub fn draggable(mut self, input: impl Into<MouseInput>) -> Self {
        self.drag = Some(input.into());
        self
    }
}

/// `Features` with its payload type erased.
pub(crate) trait FeatureDispatch<Message> {
    /// The layer's identity, stable across `view` calls.
    fn layer(&self) -> LayerKey;
    /// The topmost feature of this layer under the pointer. `None` for a
    /// hidden layer, or one no longer in the map.
    fn hit(&self, layers: &mut LayerCollection, ctx: &mut HitContext<'_>) -> Option<FeatureId>;
    /// The cursor to show over this layer's features.
    fn interaction(&self) -> Option<mouse::Interaction>;
    /// Whether a click must be held back to see if a second one follows.
    fn waits_for_double_click(&self) -> bool;
    /// Whether a press with `input` on a feature grabs it.
    fn drags(&self, input: MouseInput) -> bool;
    /// Whether a finger on a feature grabs it.
    fn drags_touch(&self) -> bool;
    /// Runs the handler. `None` when there is no handler, it is not
    /// interested, or the feature no longer exists.
    fn emit(
        &self,
        layers: &mut LayerCollection,
        kind: Kind,
        id: FeatureId,
        ctx: &EventContext<'_>,
    ) -> Option<Message>;
}

impl<T, Message> FeatureDispatch<Message> for Features<T, Message>
where
    T: Send + Sync + 'static,
{
    fn layer(&self) -> LayerKey {
        self.key.key
    }

    fn hit(&self, layers: &mut LayerCollection, ctx: &mut HitContext<'_>) -> Option<FeatureId> {
        if self.on_event.is_none()
            && self.on_double_click.is_none()
            && self.interaction.is_none()
            && self.drag.is_none()
        {
            return None;
        }

        find_visible_layer::<T>(layers, self.key.key)?.hit(ctx)
    }

    fn interaction(&self) -> Option<mouse::Interaction> {
        self.interaction
    }

    fn waits_for_double_click(&self) -> bool {
        self.on_double_click.is_some()
    }

    fn drags(&self, input: MouseInput) -> bool {
        // Exactly, as bindings match: Alt + Left must not grab when only Left
        // was asked for, or Shift + Left selection could not start on a feature.
        self.drag == Some(input)
    }

    fn drags_touch(&self) -> bool {
        self.drag.is_some()
    }

    fn emit(
        &self,
        layers: &mut LayerCollection,
        kind: Kind,
        id: FeatureId,
        ctx: &EventContext<'_>,
    ) -> Option<Message> {
        if kind == Kind::Exit {
            return self.on_event.as_ref()?(FeatureEvent::Exited(id));
        }

        // Check for a handler before the layer lookup: nothing to run means
        // nothing to look up.
        if kind == Kind::DoubleClick {
            self.on_double_click.as_ref()?;
        } else {
            self.on_event.as_ref()?;
        }

        let (_, layer) = find_layer::<T>(layers, self.key.key)?;
        let feature = layer.get(id)?;

        let hit = FeatureHit {
            id,
            data: feature.data(),
            button: ctx.button,
            cursor: ctx.cursor,
            position: ctx.position(),
        };

        let drag = |hit| {
            let (start, start_position) = ctx.drag.unwrap_or((ctx.cursor, None));

            FeatureDrag {
                hit,
                start,
                start_position,
            }
        };

        let event = match kind {
            Kind::DoubleClick => return self.on_double_click.as_ref()?(hit),
            Kind::DragStart => FeatureEvent::DragStarted(drag(hit)),
            Kind::Drag => FeatureEvent::Dragged(drag(hit)),
            Kind::DragEnd => FeatureEvent::DragEnded(drag(hit)),
            Kind::Press => FeatureEvent::Pressed(hit),
            Kind::Release => FeatureEvent::Released(hit),
            Kind::Click => FeatureEvent::Clicked(hit),
            Kind::Enter => FeatureEvent::Entered(hit),
            Kind::Exit => unreachable!("handled above"),
        };

        self.on_event.as_ref()?(event)
    }
}

/// What is holding a grabbed feature.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Pointer {
    Mouse(mouse::Button),
    Finger(touch::Finger),
}

impl Pointer {
    fn button(self) -> Option<mouse::Button> {
        match self {
            Pointer::Mouse(button) => Some(button),
            Pointer::Finger(_) => None,
        }
    }
}

/// A feature held by a press on a [`draggable`](Features::draggable) layer.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Grab {
    pub target: Target,
    pub pointer: Pointer,
    pub start: Point,
    pub start_position: Option<GeoPoint2d>,
    pub last: Point,
    travelled: f32,
    pub active: bool,
}

impl Grab {
    pub fn new(
        target: Target,
        pointer: Pointer,
        start: Point,
        start_position: Option<GeoPoint2d>,
    ) -> Self {
        Self {
            target,
            pointer,
            start,
            start_position,
            last: start,
            travelled: 0.0,
            active: false,
        }
    }

    /// The pointer went to `to`: the events to report, in order.
    pub fn moved(&mut self, to: Point) -> &'static [Kind] {
        self.travelled = self.travelled.max(self.start.distance(to));

        if !self.active {
            if self.travelled <= DRAG_DISTANCE {
                return &[];
            }

            self.active = true;
            self.last = to;

            return &[Kind::DragStart, Kind::Drag];
        }

        if to == self.last {
            return &[];
        }

        self.last = to;

        &[Kind::Drag]
    }

    /// The pointer let go
    pub fn released(&self) -> Option<Kind> {
        self.active.then_some(Kind::DragEnd)
    }

    /// Where `event` moved this grab's pointer to, in widget-local pixels.
    pub fn moved_to(&self, event: &Event, bounds: Rectangle) -> Option<Point> {
        let position = match (event, self.pointer) {
            (Event::Mouse(mouse::Event::CursorMoved { position }), Pointer::Mouse(_)) => *position,
            (Event::Touch(touch::Event::FingerMoved { id, position }), Pointer::Finger(finger))
                if *id == finger =>
            {
                *position
            }
            _ => return None,
        };

        Some(Point::new(position.x - bounds.x, position.y - bounds.y))
    }

    /// Whether `event` lets go of this grab. A second press of the held
    /// button counts too: its release was lost outside the window, as the
    /// recognizer assumes for a map drag.
    pub fn released_by(&self, event: &Event) -> bool {
        match (event, self.pointer) {
            (
                Event::Mouse(
                    mouse::Event::ButtonReleased(button) | mouse::Event::ButtonPressed(button),
                ),
                Pointer::Mouse(held),
            ) => *button == held,
            (
                Event::Touch(
                    touch::Event::FingerLifted { id, .. } | touch::Event::FingerLost { id, .. },
                ),
                Pointer::Finger(held),
            ) => *id == held,
            _ => false,
        }
    }
}
