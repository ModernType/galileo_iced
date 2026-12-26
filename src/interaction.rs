use std::cell::OnceCell;

use galileo::galileo_types::geo::impls::GeoPoint2d;
use galileo::layer::feature_layer::FeatureId;
use galileo::{LayerCollection, MapView};
use iced_core::{Point, mouse};

use crate::feature::{HitContext, find_layer, find_visible_layer};
use crate::state::{FeatureLayerKey, LayerKey, unproject};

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
    /// A button went down on the feature. The press still reaches the map, so
    /// a drag that starts on a feature pans as usual.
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
}

pub(crate) struct EventContext<'a> {
    pub button: Option<mouse::Button>,
    pub cursor: Point,
    view: &'a MapView,
    /// Computed once a handler actually reads it, and at most once per event.
    position: OnceCell<Option<GeoPoint2d>>,
}

impl<'a> EventContext<'a> {
    pub fn new(button: Option<mouse::Button>, cursor: Point, view: &'a MapView) -> Self {
        Self {
            button,
            cursor,
            view,
            position: OnceCell::new(),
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
}

impl<T, Message> Features<T, Message> {
    /// The features of the layer `key` names, with no handler yet.
    pub fn new(key: FeatureLayerKey<T>) -> Self {
        Self {
            key,
            on_event: None,
            on_double_click: None,
            interaction: None,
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
        if self.on_event.is_none() && self.on_double_click.is_none() && self.interaction.is_none() {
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

        let event = match kind {
            Kind::DoubleClick => return self.on_double_click.as_ref()?(hit),
            Kind::Press => FeatureEvent::Pressed(hit),
            Kind::Release => FeatureEvent::Released(hit),
            Kind::Click => FeatureEvent::Clicked(hit),
            Kind::Enter => FeatureEvent::Entered(hit),
            Kind::Exit => unreachable!("handled above"),
        };

        self.on_event.as_ref()?(event)
    }
}
