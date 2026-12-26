//! Shared state of a map widget.
//!
//! [`MapState`] owns the [`galileo::Map`], the galileo event processor and the
//! GPU resources used to draw the map. It is a cheap handle (an `Arc` under the
//! hood): keep one in your application state, and hand clones to
//! [`MapWidget`](crate::MapWidget) from `view`.

use std::hash::{Hash, Hasher};
use std::marker::PhantomData;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};

use galileo::control::{
    EventProcessor, EventPropagation, MapController, UserEvent, UserEventHandler,
};
use galileo::galileo_types::cartesian::{CartesianPoint2d, Point2, Size as MapSize};
use galileo::galileo_types::geo::impls::GeoPoint2d;
use galileo::galileo_types::geo::{GeoPoint, NewGeoPoint, Projection};
use galileo::layer::attribution::Attribution;
use galileo::layer::feature_layer::FeatureLayerOptions;
use galileo::render::WgpuRenderer;
use galileo::{Map, MapView, Messenger};
use iced_core::Point;
use iced_futures::futures::channel::mpsc;
use iced_futures::futures::{Stream, StreamExt};
use iced_futures::{BoxStream, Subscription};
use iced_wgpu::wgpu;

use crate::feature::{LayerState, MapFeature, find_layer};
use crate::symbol::Symbol;

/// Minimum render target size. A zero-sized texture is invalid
const MIN_SIZE: u32 = 1;

/// GPU resources belonging to map widget.
pub(crate) struct MapGpu {
    pub renderer: WgpuRenderer,
    pub texture_view: wgpu::TextureView,
    pub bind_group: wgpu::BindGroup,
    pub physical: MapSize<u32>,
}

pub(crate) struct Inner {
    pub map: Map,
    pub gpu: Option<MapGpu>,
    pub logical: (f32, f32),
    pub scale_factor: f32,
    /// `false` until the widget has been laid out at least once with a real
    /// size. Loading layers before that would request tiles for a 1x1 map.
    pub sized: bool,
}

/// Keeps galileo's `tokio::spawn` calls working no matter which thread they
/// are made from.
///
/// `galileo::async_runtime::spawn` is `tokio::spawn` on native targets, and
/// that panics outside of a runtime context. iced's render path gives no
/// such context, so we need to capture runtime ourselves
enum TokioRuntime {
    Ambient(tokio::runtime::Handle),
    Owned(tokio::runtime::Runtime),
}

impl TokioRuntime {
    fn acquire() -> Self {
        match tokio::runtime::Handle::try_current() {
            Ok(handle) => Self::Ambient(handle),
            Err(_) => Self::Owned(
                tokio::runtime::Builder::new_multi_thread()
                    .enable_all()
                    .build()
                    .expect("failed to start a tokio runtime for galileo"),
            ),
        }
    }

    fn handle(&self) -> &tokio::runtime::Handle {
        match self {
            Self::Ambient(handle) => handle,
            Self::Owned(runtime) => runtime.handle(),
        }
    }
}

pub(crate) struct Handle {
    pub inner: Mutex<Inner>,
    pub needs_redraw: Arc<AtomicBool>,
    /// Identifies this map for subscription hashing.
    pub id: u64,
    /// Taken by the first [`MapState::redraw_subscription`] that runs.
    redraw_rx: Mutex<Option<mpsc::UnboundedReceiver<()>>>,
    runtime: TokioRuntime,
    handlers: Vec<Arc<dyn UserEventHandler>>,
    messenger: IcedMessenger,
}

/// Identifies one feature layer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) struct LayerKey(usize);

impl LayerKey {
    fn next() -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);

        // Only uniqueness matters, not ordering against other memory.
        Self(NEXT.fetch_add(1, Ordering::Relaxed))
    }
}

/// Names a feature layer of a [`MapState`], and the type of its payload.
pub struct FeatureLayerKey<T> {
    pub(crate) key: LayerKey,
    // `fn() -> T` keeps the key `Send + Sync` and `Copy` whatever `T` is.
    _payload: PhantomData<fn() -> T>,
}

impl<T> FeatureLayerKey<T> {
    fn new(key: LayerKey) -> Self {
        Self {
            key,
            _payload: PhantomData,
        }
    }
}

// Spelled out: derives would demand the same traits of `T`.
impl<T> Clone for FeatureLayerKey<T> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<T> Copy for FeatureLayerKey<T> {}

impl<T> PartialEq for FeatureLayerKey<T> {
    fn eq(&self, other: &Self) -> bool {
        self.key == other.key
    }
}

impl<T> Eq for FeatureLayerKey<T> {}

impl<T> std::hash::Hash for FeatureLayerKey<T> {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        self.key.hash(state);
    }
}

impl<T> std::fmt::Debug for FeatureLayerKey<T> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_tuple("FeatureLayerKey").field(&self.key).finish()
    }
}

// Necessary to avoid overflow on auto-trait check
unsafe impl Send for Handle {}
unsafe impl Sync for Handle {}

struct Shared(Arc<dyn UserEventHandler>);

impl UserEventHandler for Shared {
    fn handle(&self, event: &UserEvent, map: &mut Map) -> EventPropagation {
        self.0.handle(event, map)
    }
}

impl Handle {
    pub fn lock(&self) -> MutexGuard<'_, Inner> {
        // A poisoned lock means a previous frame panicked. The map state is
        // still structurally valid, so recovering beats taking the whole UI
        // down on the next frame.
        self.inner.lock().unwrap_or_else(|err| err.into_inner())
    }

    /// Runs `f` inside a tokio runtime context so galileo can spawn tasks.
    pub fn in_runtime<R>(&self, f: impl FnOnce() -> R) -> R {
        let _guard = self.runtime.handle().enter();
        f()
    }
}

/// Shared state of a Galileo map.
///
/// Cloning is cheap and all clones refer to the same map.
///
/// ```no_run
/// use galileo::MapBuilder;
/// use galileo::layer::raster_tile_layer::RasterTileLayerBuilder;
/// use galileo_iced::MapState;
///
/// let layer = RasterTileLayerBuilder::new_osm().build().unwrap();
/// let state = MapState::new(MapBuilder::default().with_layer(layer).build());
/// ```
#[derive(Clone)]
pub struct MapState {
    pub(crate) handle: Arc<Handle>,
}

impl std::fmt::Debug for MapState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MapState")
            .field("id", &self.handle.id)
            .finish_non_exhaustive()
    }
}

impl MapState {
    /// Creates the state for `map` with the default [`MapController`], which
    /// provides grab-to-pan, wheel zoom and rotation.
    pub fn new(map: Map) -> Self {
        Self::with_handlers(map, Vec::<Arc<dyn UserEventHandler>>::new())
    }

    /// Creates the state for `map` with extra event handlers. The handlers see events before the default [`MapController`]
    ///
    /// Accepts anything that converts into `Arc<dyn UserEventHandler>`, so
    /// `Box<dyn UserEventHandler>` and `Arc<dyn UserEventHandler>` both work.
    /// The handlers are shared by every widget displaying this map, so a
    /// handler with interior state sees the events of all of them.
    pub fn with_handlers<H>(mut map: Map, handlers: impl IntoIterator<Item = H>) -> Self
    where
        H: Into<Arc<dyn UserEventHandler>>,
    {
        static NEXT_ID: AtomicU64 = AtomicU64::new(0);

        let (tx, rx) = mpsc::unbounded();
        let needs_redraw = Arc::new(AtomicBool::new(true));
        let messenger = IcedMessenger {
            needs_redraw: needs_redraw.clone(),
            tx,
        };

        map.set_messenger(Some(messenger.clone()));
        for layer in map.layers_mut().iter_mut() {
            layer.set_messenger(messenger.shared());
        }

        // Placeholder size; replaced on the first layout.
        map.set_size(MapSize::new(MIN_SIZE as f64, MIN_SIZE as f64));

        Self {
            handle: Arc::new(Handle {
                inner: Mutex::new(Inner {
                    map,
                    gpu: None,
                    logical: (0.0, 0.0),
                    scale_factor: 1.0,
                    sized: false,
                }),
                needs_redraw,
                id: NEXT_ID.fetch_add(1, Ordering::Relaxed),
                redraw_rx: Mutex::new(Some(rx)),
                runtime: TokioRuntime::acquire(),
                handlers: handlers.into_iter().map(Into::into).collect(),
                messenger,
            }),
        }
    }

    /// Adds a layer on top of the ones already in the map.
    ///
    /// Prefer this to `with_map_mut(|map| map.layers_mut().push(..))`: galileo
    /// does not hand a layer the map's messenger when it is pushed, and a layer
    /// without one never asks iced to redraw.
    pub fn add_layer(&self, mut layer: impl galileo::layer::Layer + 'static) {
        layer.set_messenger(self.handle.messenger.shared());

        self.with_map_mut(|map| map.layers_mut().push(layer));
    }

    /// Adds a layer of geometry drawn with `symbol`, and returns the key that
    /// names it.
    ///
    /// Reach the features through [`feature_layer`](Self::feature_layer), and
    /// attach a handler with [`Features`](crate::Features) in your `view`;
    /// both take the returned key.
    ///
    /// ```no_run
    /// # use galileo::{Color, MapBuilder};
    /// # use galileo::galileo_types::latlon;
    /// # use galileo::layer::feature_layer::symbol::CirclePointSymbol;
    /// # use galileo_iced::{MapFeature, MapState};
    /// # struct City { name: String }
    /// # fn load() -> Vec<City> { vec![] }
    /// # let state = MapState::new(MapBuilder::default().build());
    /// let cities = state.add_feature_layer(
    ///     load()
    ///         .into_iter()
    ///         .map(|city| MapFeature::point(latlon!(37.566, 126.978), city)),
    ///     CirclePointSymbol::new(Color::RED, 10.0),
    /// );
    /// ```
    pub fn add_feature_layer<T, S>(
        &self,
        features: impl IntoIterator<Item = MapFeature<T>>,
        symbol: S,
    ) -> FeatureLayerKey<T>
    where
        T: Send + Sync + 'static,
        S: Symbol<T> + 'static,
    {
        self.add_feature_layer_with_options(features, symbol, FeatureLayerOptions::default())
    }

    /// [`add_feature_layer`](Self::add_feature_layer) with galileo's layer
    /// options set.
    pub fn add_feature_layer_with_options<T, S>(
        &self,
        features: impl IntoIterator<Item = MapFeature<T>>,
        symbol: S,
        options: FeatureLayerOptions,
    ) -> FeatureLayerKey<T>
    where
        T: Send + Sync + 'static,
        S: Symbol<T> + 'static,
    {
        let features = features.into_iter().collect();
        let key = LayerKey::next();

        self.add_layer(LayerState::new(key, features, symbol, options));

        FeatureLayerKey::new(key)
    }

    /// Modifies a feature layer if it still exists
    pub fn feature_layer<T, R>(
        &self,
        key: FeatureLayerKey<T>,
        f: impl FnOnce(&mut LayerState<T>) -> R,
    ) -> Option<R>
    where
        T: Send + Sync + 'static,
    {
        let (result, dirty) = {
            let mut inner = self.handle.lock();
            let (_, layer) = find_layer::<T>(inner.map.layers_mut(), key.key)?;
            let result = f(layer);

            (result, layer.take_dirty())
        };

        if dirty {
            self.request_redraw();
        }

        Some(result)
    }

    /// Shows or hides a whole feature layer. A hidden layer is not drawn and
    /// its features are not hit.
    pub fn set_layer_visible<T>(&self, key: FeatureLayerKey<T>, visible: bool)
    where
        T: Send + Sync + 'static,
    {
        let changed = {
            let mut inner = self.handle.lock();
            let layers = inner.map.layers_mut();

            match find_layer::<T>(layers, key.key) {
                Some((index, _)) => {
                    if visible {
                        layers.show(index);
                    } else {
                        layers.hide(index);
                    }
                    true
                }
                None => false,
            }
        };

        if changed {
            self.request_redraw();
        }
    }

    /// Takes a feature layer out of the map. Returns whether it was there.
    pub fn remove_feature_layer<T>(&self, key: FeatureLayerKey<T>) -> bool
    where
        T: Send + Sync + 'static,
    {
        let removed = {
            let mut inner = self.handle.lock();
            let layers = inner.map.layers_mut();

            find_layer::<T>(layers, key.key)
                .map(|(index, _)| index)
                .map(|index| layers.remove(index))
        };

        if removed.is_some() {
            self.request_redraw();
        }

        removed.is_some()
    }

    pub(crate) fn event_processor(&self) -> EventProcessor {
        let mut events = EventProcessor::default();

        for handler in &self.handle.handlers {
            events.add_handler(Shared(handler.clone()));
        }

        // Added last so that custom handlers can consume events first
        events.add_handler(MapController::default());

        events
    }

    /// Gives read access to the underlying map
    pub fn with_map<R>(&self, f: impl FnOnce(&Map) -> R) -> R {
        f(&self.handle.lock().map)
    }

    /// Mutates the underlying map. A redraw is requested afterwards
    pub fn with_map_mut<R>(&self, f: impl FnOnce(&mut Map) -> R) -> R {
        let result = {
            let mut inner = self.handle.lock();
            f(&mut inner.map)
        };
        self.request_redraw();
        result
    }

    pub(crate) fn with_map_mut_silent<R>(&self, f: impl FnOnce(&mut Map) -> R) -> R {
        f(&mut self.handle.lock().map)
    }

    pub(crate) fn needs_redraw(&self) -> bool {
        self.handle.needs_redraw.load(Ordering::Relaxed)
    }

    /// Current view of the map (position, resolution, rotation, size).
    pub fn view(&self) -> MapView {
        self.handle.lock().map.view().clone()
    }

    /// Moves the map to `view`
    pub fn set_view(&self, view: MapView) {
        let mut inner = self.handle.lock();
        let current = inner.map.view().clone();
        let view = view
            .with_size(current.size())
            .with_dpi_scale_factor(current.dpi_scale_factor());
        inner.map.set_view(view);
    }

    /// Projects a geographic position to a point inside the map widget, in
    /// logical pixels relative to the widget's top left corner
    ///
    /// Returns `None` when the position is not on screen, which includes the
    /// case of it being behind the camera on a tilted map
    pub fn project(&self, position: &impl GeoPoint<Num = f64>) -> Option<Point> {
        project(&self.view(), position)
    }

    /// The map's current transform, for projecting many positions at once.
    ///
    /// [`project`](Self::project) locks the map and prepares the transform
    /// again for every position; this does both once. Use it whenever the
    /// number of positions is more than a handful — deciding which of a few
    /// thousand markers are on screen, say.
    ///
    /// The result is a snapshot: it stops agreeing with the map as soon as the
    /// view moves, so build one per frame rather than keeping it.
    pub fn projector(&self) -> Option<Projector> {
        Projector::new(&self.view())
    }

    /// The geographic position under a point inside the map widget, given in
    /// logical pixels relative to the widget's top left corner
    ///
    /// Returns `None` for points the map does not reach, which on a tilted map means anything above the
    /// horizon
    pub fn unproject(&self, point: Point) -> Option<GeoPoint2d> {
        unproject(&self.view(), point)
    }

    /// Attributions of all layers currently in the map.
    pub fn attributions(&self) -> Vec<Attribution> {
        self.handle
            .lock()
            .map
            .layers()
            .iter()
            .filter_map(|layer| layer.attribution())
            .collect()
    }

    /// Asks for the map to be re-rendered on the next frame.
    pub fn request_redraw(&self) {
        self.handle.lock().map.redraw();
    }

    /// A subscription that produces a message every time galileo needs the map
    /// to be redrawn. Without it the map stays blank until some other
    /// event happens to wake iced up, because tiles are loaded in the
    /// background
    pub fn redraw_subscription<Message: Send + 'static>(
        &self,
        on_redraw: impl Fn() -> Message + Clone + Send + Sync + 'static,
    ) -> Subscription<Message> {
        // `Subscription::run_with` takes a plain `fn` pointer, so the receiver
        // has to travel inside the (hashable) data argument.
        struct Source(Arc<Handle>);

        impl Hash for Source {
            fn hash<H: Hasher>(&self, state: &mut H) {
                self.0.id.hash(state);
            }
        }

        fn build(source: &Source) -> BoxStream<()> {
            struct Pending;
            impl Stream for Pending {
                type Item = ();

                fn poll_next(
                    self: std::pin::Pin<&mut Self>,
                    _cx: &mut std::task::Context<'_>,
                ) -> std::task::Poll<Option<Self::Item>> {
                    std::task::Poll::Pending
                }
            }

            match source
                .0
                .redraw_rx
                .lock()
                .unwrap_or_else(|err| err.into_inner())
                .take()
            {
                Some(rx) => rx.boxed(),
                // The subscription was already running; iced keeps the first
                // instance alive, so this one just has to stay quiet.
                None => Pending.boxed(),
            }
        }

        Subscription::run_with(Source(self.handle.clone()), build).map(move |()| on_redraw())
    }

    /// Returns `true` if map is currently animating a transition
    pub fn is_aniamting(&self) -> bool {
        self.with_map(|map| view_changed(map.view(), map.target_view()))
    }
}

pub(crate) fn view_changed(before: &MapView, after: &MapView) -> bool {
    let moved = match (before.position(), after.position()) {
        (Some(before), Some(after)) => {
            use galileo::galileo_types::geo::GeoPoint;

            before.lat() != after.lat() || before.lon() != after.lon()
        }
        (before, after) => before.is_some() != after.is_some(),
    };

    moved
        || before.resolution() != after.resolution()
        || before.rotation_x() != after.rotation_x()
        || before.rotation_z() != after.rotation_z()
}

/// A view's geographic → screen transform, prepared once and applied many
/// times.
///
/// A projector is a snapshot of one [`MapView`]. Keeping one across frames would
/// project against a view the map has left
pub struct Projector {
    projection: Box<dyn Projection<InPoint = GeoPoint2d, OutPoint = Point2>>,
    /// The rows of `MapView::map_to_scene_transform` that a point on the map
    /// plane needs: x, y and w, each as the coefficients of (map x, map y, 1).
    x: [f64; 3],
    y: [f64; 3],
    w: [f64; 3],
    size: MapSize,
}

impl Projector {
    /// `None` when the view cannot project at all: an empty size, a CRS
    /// without a projection, or no position.
    pub fn new(view: &MapView) -> Option<Self> {
        let transform = view.map_to_scene_transform()?;

        let columns = transform.data.0;
        let row = |index: usize| [columns[0][index], columns[1][index], columns[3][index]];

        Some(Self {
            projection: view.crs().get_projection()?,
            x: row(0),
            y: row(1),
            w: row(3),
            size: view.size(),
        })
    }

    /// Projects `position`, in logical pixels relative to the widget's top
    /// left corner, or `None` when it is not on screen.
    pub fn project(&self, position: &impl GeoPoint<Num = f64>) -> Option<Point> {
        let geo = GeoPoint2d::latlon(position.lat(), position.lon());
        let map = self.projection.project(&geo)?;

        let (x, y) = (map.x(), map.y());
        let apply = |row: [f64; 3]| row[0] * x + row[1] * y + row[2];

        let w = apply(self.w);

        // Galileo divides by `w` without looking at its sign, which turns a
        // position behind the camera of a tilted map into a mirrored point
        // somewhere in front of it. `map_geo_to_screen_clipped` only rejects
        // the ones that land outside the viewport
        if w <= 0.0 {
            return None;
        }

        let screen_x = (apply(self.x) / w + 1.0) * self.size.width() / 2.0;
        let screen_y = (1.0 - apply(self.y) / w) * self.size.height() / 2.0;

        if screen_x < 0.0
            || screen_x > self.size.width()
            || screen_y < 0.0
            || screen_y > self.size.height()
        {
            return None;
        }

        Some(Point::new(screen_x as f32, screen_y as f32))
    }
}

/// Projects `position` through `view`, in logical pixels relative to the
/// widget's top left corner.
///
/// Use [`Projector`] for more than a handful of positions as it caches transformations per map view
pub fn project(view: &MapView, position: &impl GeoPoint<Num = f64>) -> Option<Point> {
    Projector::new(view)?.project(position)
}

/// Finds the geographic position under a widget-local point in `view`.
pub fn unproject(view: &MapView, point: Point) -> Option<GeoPoint2d> {
    view.screen_to_map_geo(Point2::new(point.x as f64, point.y as f64))
}

/// Messenger to transfer galileo requests to iced
#[derive(Clone)]
struct IcedMessenger {
    needs_redraw: Arc<AtomicBool>,
    tx: mpsc::UnboundedSender<()>,
}

impl IcedMessenger {
    fn shared(&self) -> Arc<dyn Messenger> {
        Arc::new(self.clone())
    }
}

impl Messenger for IcedMessenger {
    fn request_redraw(&self) {
        // Only poke the event loop on the 0 -> 1 edge: a single frame will
        // consume every request made since the last render.
        if !self.needs_redraw.swap(true, Ordering::Relaxed) {
            let _ = self.tx.unbounded_send(());
        }
    }
}
