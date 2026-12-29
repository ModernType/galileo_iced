use std::any::Any;
use std::sync::Arc;

use galileo::LayerCollection;
use galileo::MapView;
use galileo::Messenger;
use galileo::galileo_types::cartesian::{CartesianPoint2d, Point2, Point3, Rect};
use galileo::galileo_types::geo::impls::GeoPoint2d;
use galileo::galileo_types::geo::{Crs, GeoPoint, NewGeoPoint};
use galileo::galileo_types::geometry::{CartesianGeometry2d, Geom, Geometry};
use galileo::galileo_types::geometry_type::GeoSpace2d;
use galileo::layer::Layer;
use galileo::layer::attribution::Attribution;
use galileo::layer::feature_layer::{
    Feature, FeatureId, FeatureLayer, FeatureLayerOptions, Symbol as GalileoSymbol,
};
use galileo::render::Canvas;
use galileo::render::render_bundle::RenderBundle;
use iced_core::{Point, Rectangle};

#[cfg(doc)]
use crate::state::{FeatureLayerKey, MapState};
use crate::state::{LayerKey, Projector};
use crate::symbol::Symbol;

pub(crate) const HIT_TOLERANCE: f32 = 3.0;

/// The shape the pointer is tested against.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum HitArea {
    /// A circle of `radius` around the projected position.
    Point {
        /// Radius in logical pixels.
        radius: f32,
    },
    /// A rectangle placed relative to the projected position — what an icon
    /// needs.
    Rect(Rectangle),
    /// The geometry itself, within `tolerance` of it
    Geometry {
        /// Tolerance in logical pixels.
        tolerance: f32,
    },
    /// Never hit.
    None,
}

impl HitArea {
    /// The area galileo actually covers on screen when a symbol draws this
    /// size, at `dpi_scale_factor`.
    ///
    /// **This replicates a galileo bug** (at the pinned rev), so that clicks
    /// land on what is drawn rather than on what was asked for. Pixel-sized
    /// geometry in galileo's world render set — circle points, line widths,
    /// polygon strokes — gets the scale factor applied twice:
    ///
    /// - building the geometry multiplies the size by `dpi_scale_factor`
    ///   (`render_bundle/world_set.rs`: `radius * self.dpi_scale_factor` in
    ///   `add_circle_sector`, `paint.width * self.dpi_scale_factor` for lines);
    /// - the `map_ref` shader multiplies those offsets by the `resolution`
    ///   uniform, which is `MapView::resolution()` (`render/wgpu/mod.rs`), and
    ///   that multiplies by `dpi_scale_factor` again (`view.rs`).
    ///
    /// The projection meanwhile uses the stored resolution with the logical
    /// size, so such a shape is drawn `dpi_scale_factor²` times its stated
    /// size in logical pixels: 4× on a 2× display, exact on a 1× one.
    ///
    /// `Rect` is left alone: images and text go through the screen render set,
    /// whose shaders divide by the physical target size and draw correctly.
    ///
    /// When galileo fixes this, delete the scaling here — otherwise hit areas
    /// on HiDPI screens become `dpi_scale_factor²` too large.
    pub(crate) fn as_drawn_by_galileo(self, dpi_scale_factor: f32) -> Self {
        let scale = dpi_scale_factor * dpi_scale_factor;

        match self {
            Self::Point { radius } => Self::Point {
                radius: radius * scale,
            },
            Self::Geometry { tolerance } => Self::Geometry {
                tolerance: tolerance * scale,
            },
            Self::Rect(_) | Self::None => self,
        }
    }

    /// The same area grown by `by` logical pixels on every side.
    pub fn padded(self, by: f32) -> Self {
        match self {
            Self::Point { radius } => Self::Point {
                radius: radius + by,
            },
            Self::Rect(rect) => Self::Rect(rect.expand(by)),
            Self::Geometry { tolerance } => Self::Geometry {
                tolerance: tolerance + by,
            },
            Self::None => Self::None,
        }
    }
}

/// A feature which can be added to the map and wired to the `iced`.
/// This feature can store any optional data of type `T` which can affect its
/// rendering on the map and hit detection.
pub struct MapFeature<T = ()> {
    data: T,
    geometry: Geom<GeoPoint2d>,
    hit: Option<HitArea>,
    hidden: bool,
    id: Option<FeatureId>,
    projected: Option<Projected>,
}

struct Projected {
    crs: Crs,
    geometry: Geom<Point2>,
    bounds: Option<Rect>,
}

impl<T> MapFeature<T> {
    /// A feature with the given geometry, in WGS 84 latitude and longitude.
    pub fn new(data: T, geometry: impl Into<Geom<GeoPoint2d>>) -> Self {
        Self {
            data,
            geometry: geometry.into(),
            hit: None,
            hidden: false,
            id: None,
            projected: None,
        }
    }

    /// Shortcut for a point feature with associated data
    pub fn point(position: impl GeoPoint<Num = f64>, data: T) -> Self {
        Self::new(
            data,
            Geom::Point(GeoPoint2d::latlon(position.lat(), position.lon())),
        )
    }

    /// Overrides the shape the pointer is tested against, which otherwise
    /// comes from the layer's [`Symbol::hit_area`]
    pub fn with_hit_area(mut self, hit: HitArea) -> Self {
        self.hit = Some(hit);
        self
    }

    /// Builds the feature hidden. A hidden feature keeps its place and its id,
    /// and is simply not drawn
    pub fn with_hidden(mut self, hidden: bool) -> Self {
        self.hidden = hidden;
        self
    }

    /// The feature's id, once it is in a layer
    pub fn id(&self) -> Option<FeatureId> {
        self.id
    }

    /// The payload.
    pub fn data(&self) -> &T {
        &self.data
    }

    /// The payload, mutably
    pub fn data_mut(&mut self) -> &mut T {
        &mut self.data
    }

    /// Whether the feature is drawn
    pub fn is_hidden(&self) -> bool {
        self.hidden
    }

    /// The feature's geometry
    pub fn geometry(&self) -> &Geom<GeoPoint2d> {
        &self.geometry
    }

    /// Uses new geometry for this feature
    pub fn set_geometry(&mut self, geometry: impl Into<Geom<GeoPoint2d>>) {
        self.geometry = geometry.into();
        self.projected = None;
    }

    /// The shape the pointer is tested against: the feature's own, used
    /// exactly as given, or the symbol's — scaled to what galileo really draws
    /// at `dpi_scale_factor`, then padded by the layer's tolerance
    fn hit_area(&self, symbol: &dyn Symbol<T>, tolerance: f32, dpi_scale_factor: f32) -> HitArea {
        self.hit.unwrap_or_else(|| {
            symbol
                .hit_area(&self.data)
                .as_drawn_by_galileo(dpi_scale_factor)
                .padded(tolerance)
        })
    }
}

impl<T> Feature for MapFeature<T> {
    type Geom = Geom<GeoPoint2d>;

    fn geometry(&self) -> &Self::Geom {
        &self.geometry
    }
}

struct LayerSymbol<T>(Arc<dyn Symbol<T>>);

impl<T> GalileoSymbol<MapFeature<T>> for LayerSymbol<T> {
    fn render(
        &self,
        feature: &MapFeature<T>,
        geometry: &Geom<Point3>,
        min_resolution: f64,
        bundle: &mut RenderBundle,
    ) {
        if feature.hidden {
            return;
        }

        self.0
            .render(&feature.data, geometry, min_resolution, bundle);
    }
}

type Inner<T> = FeatureLayer<GeoPoint2d, MapFeature<T>, LayerSymbol<T>, GeoSpace2d>;

/// A feature layer, as the map owns it.
///
/// Created with [`MapState::add_feature_layer`], which hands back a
/// [`FeatureLayerKey`], and reached through
/// [`MapState::feature_layer`] with that key:
///
/// ```no_run
/// # use galileo_iced::{FeatureLayerKey, MapState};
/// # use galileo::layer::FeatureId;
/// # struct City { visited: bool }
/// # fn f(map: &MapState, cities: FeatureLayerKey<City>, id: FeatureId) {
/// map.feature_layer(cities, |layer| {
///     layer.modify(id, |city| city.data_mut().visited = true);
/// });
/// # }
/// ```
pub struct LayerState<T> {
    layer: Inner<T>,
    /// The same symbol galileo draws with, for hit testing.
    symbol: Arc<dyn Symbol<T>>,
    hit_tolerance: f32,
    key: LayerKey,
    dirty: bool,
}

impl<T: Send + Sync + 'static> Layer for LayerState<T> {
    fn render(&self, view: &MapView, canvas: &mut dyn Canvas) {
        self.layer.render(view, canvas);
    }

    fn prepare(&self, view: &MapView) {
        self.layer.prepare(view);
    }

    fn set_messenger(&mut self, messenger: Arc<dyn Messenger>) {
        self.layer.set_messenger(messenger);
    }

    fn as_any(&self) -> &dyn Any {
        self
    }

    fn as_any_mut(&mut self) -> &mut dyn Any {
        self
    }

    fn attribution(&self) -> Option<Attribution> {
        None
    }
}

impl<T: Send + Sync + 'static> std::fmt::Debug for LayerState<T> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LayerState")
            .field("len", &self.len())
            .finish_non_exhaustive()
    }
}

impl<T: Send + Sync + 'static> LayerState<T> {
    pub(crate) fn new<S>(
        key: LayerKey,
        features: Vec<MapFeature<T>>,
        symbol: S,
        options: FeatureLayerOptions,
    ) -> Self
    where
        S: Symbol<T> + 'static,
    {
        let symbol: Arc<dyn Symbol<T>> = Arc::new(symbol);
        let mut layer = FeatureLayer::new(
            features,
            LayerSymbol(symbol.clone()),
            // Features are stored in WGS 84; a geo-space layer projects into
            // whatever CRS the view uses, so this is only a declaration.
            Crs::WGS84,
        )
        .with_options(options);

        // Every feature knows its own id (`MapFeature::id`).
        for (id, feature) in layer.features_mut().iter_mut() {
            feature.id = Some(id);
        }

        Self {
            layer,
            symbol,
            hit_tolerance: HIT_TOLERANCE,
            key,
            dirty: false,
        }
    }

    pub(crate) fn take_dirty(&mut self) -> bool {
        std::mem::take(&mut self.dirty)
    }

    /// How many logical pixels past what the symbol draws still count as a
    /// hit. 3 by default; it keeps small dots and thin lines easy to click.
    /// Features with their own [`MapFeature::with_hit_area`] ignore it.
    pub fn set_hit_tolerance(&mut self, tolerance: f32) {
        self.hit_tolerance = tolerance;
    }

    /// Gets a feature by its id.
    pub fn get(&self, id: FeatureId) -> Option<&MapFeature<T>> {
        self.layer.features().get(id)
    }

    /// Mutates one feature and marks exactly that feature for re-rendering.
    pub fn modify<R>(
        &mut self,
        id: FeatureId,
        f: impl FnOnce(&mut MapFeature<T>) -> R,
    ) -> Option<R> {
        let result = self.layer.features_mut().get_mut(id).map(f)?;

        self.layer.update_feature(id);
        self.dirty = true;

        Some(result)
    }

    /// Mutates several features.
    pub fn modify_many(&mut self, ids: &[FeatureId], mut f: impl FnMut(&mut MapFeature<T>)) {
        for &id in ids {
            self.modify(id, &mut f);
        }
    }

    /// Shows or hides one feature. It keeps its id and its place in the layer.
    pub fn set_hidden(&mut self, id: FeatureId, hidden: bool) {
        self.modify(id, |feature| feature.hidden = hidden);
    }

    /// Adds a feature to the layer
    pub fn insert(&mut self, feature: MapFeature<T>) -> FeatureId {
        let id = self.layer.features_mut().add(feature);

        if let Some(feature) = self.layer.features_mut().get_mut(id) {
            feature.id = Some(id);
        }

        self.layer.update_feature(id);
        self.dirty = true;

        id
    }

    /// Adds several features
    pub fn extend(&mut self, features: impl IntoIterator<Item = MapFeature<T>>) {
        for feature in features {
            self.insert(feature);
        }
    }

    /// Removes a feature.
    ///
    /// Note that galileo's feature store reindexes on removal, so removing
    /// many features one by one is quadratic. Prefer
    /// [`set_hidden`](Self::set_hidden) for features that may come back.
    pub fn remove(&mut self, id: FeatureId) -> Option<MapFeature<T>> {
        self.layer.update_feature(id);
        self.dirty = true;

        self.layer.features_mut().remove(id)
    }

    /// Removes all features.
    pub fn clear(&mut self) {
        let ids: Vec<_> = self.layer.features().iter().map(|(id, _)| id).collect();

        for id in ids {
            self.layer.features_mut().remove(id);
        }

        self.layer.update_all_features();
        self.dirty = true;
    }

    /// How many features the layer holds, hidden ones included.
    pub fn len(&self) -> usize {
        self.layer.features().iter().count()
    }

    /// Whether the layer holds any features.
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Every feature, in drawing order.
    pub fn iter(&self) -> impl Iterator<Item = (FeatureId, &MapFeature<T>)> + '_ {
        self.layer.features().iter()
    }

    /// Replaces the symbol every feature is drawn with, and re-renders the
    /// whole layer.
    pub fn set_symbol(&mut self, symbol: impl Symbol<T> + 'static) {
        let symbol: Arc<dyn Symbol<T>> = Arc::new(symbol);

        self.layer.set_symbol(LayerSymbol(symbol.clone()));
        self.symbol = symbol;
        self.dirty = true;
    }

    /// The topmost feature under `ctx.cursor`.
    pub(crate) fn hit(&mut self, ctx: &mut HitContext<'_>) -> Option<FeatureId> {
        let Self {
            layer,
            symbol,
            hit_tolerance,
            ..
        } = self;
        // The map's view carries the scale factor `prepare` set on it.
        let dpi_scale_factor = ctx.view.dpi_scale_factor();
        let mut found = None;

        // Forward order, keeping the last match: features are drawn in
        // insertion order, so the last one to match is the topmost. Scanning
        // forward avoids collecting the store into a reversible iterator.
        for (id, feature) in layer.features_mut().iter_mut() {
            if feature.hidden {
                continue;
            }

            let area = feature.hit_area(&**symbol, *hit_tolerance, dpi_scale_factor);

            if hits(feature, area, ctx) {
                found = Some(id);
            }
        }

        found
    }
}

impl<T: Send + Sync + 'static> LayerState<T> {
    /// The features whose hit areas touch `rect`
    pub(crate) fn in_rect(
        &mut self,
        projector: &Projector,
        view: &MapView,
        rect: Rectangle,
    ) -> Vec<FeatureId> {
        let Self {
            layer,
            symbol,
            hit_tolerance,
            ..
        } = self;
        let dpi_scale_factor = view.dpi_scale_factor();

        layer
            .features_mut()
            .iter_mut()
            .filter(|(_, feature)| !feature.hidden)
            .filter_map(|(id, feature)| {
                let area = feature.hit_area(&**symbol, *hit_tolerance, dpi_scale_factor);

                touches(feature, area, projector, view, rect).then_some(id)
            })
            .collect()
    }
}

fn touches<T>(
    feature: &mut MapFeature<T>,
    area: HitArea,
    projector: &Projector,
    view: &MapView,
    rect: Rectangle,
) -> bool {
    // Unclipped: a dot just outside the viewport whose radius reaches into
    // the box still counts. Only positions behind the camera are dropped.
    let screen = |feature: &MapFeature<T>| {
        points(&feature.geometry)
            .filter_map(|p| projector.project_unclipped(&p))
            .collect::<Vec<_>>()
    };

    match area {
        HitArea::None => false,
        HitArea::Point { radius } => screen(feature)
            .into_iter()
            .any(|point| distance_to(rect, point) <= radius),
        HitArea::Rect(area) => screen(feature).into_iter().any(|point| {
            overlaps(
                rect,
                Rectangle {
                    x: point.x + area.x,
                    y: point.y + area.y,
                    ..area
                },
            )
        }),
        HitArea::Geometry { tolerance } => {
            let Some(projected) = feature.projected(view.crs()) else {
                return false;
            };

            geometry_touches(&projected.geometry, projector, grow(rect, tolerance))
        }
    }
}

fn geometry_touches(geometry: &Geom<Point2>, projector: &Projector, rect: Rectangle) -> bool {
    use galileo::galileo_types::{Contour, MultiContour, MultiPoint, MultiPolygon, Polygon};

    let screen = |point: Point2| projector.map_to_screen(&point);

    match geometry {
        Geom::Point(point) => screen(*point).is_some_and(|p| contains(rect, p)),
        Geom::MultiPoint(points) => points
            .iter_points()
            .any(|point| screen(point).is_some_and(|p| contains(rect, p))),
        Geom::Contour(contour) => {
            path_touches(contour.iter_points().map(screen), contour.is_closed(), rect)
        }
        Geom::MultiContour(contours) => contours.contours().any(|contour| {
            path_touches(contour.iter_points().map(screen), contour.is_closed(), rect)
        }),
        Geom::Polygon(polygon) => polygon_touches(
            polygon
                .iter_contours()
                .map(|ring| ring.iter_points().map(screen).collect()),
            rect,
        ),
        Geom::MultiPolygon(polygons) => polygons.polygons().any(|polygon| {
            polygon_touches(
                polygon
                    .iter_contours()
                    .map(|ring| ring.iter_points().map(screen).collect()),
                rect,
            )
        }),
    }
}

fn path_touches(
    points: impl Iterator<Item = Option<Point>>,
    closed: bool,
    rect: Rectangle,
) -> bool {
    let points: Vec<Option<Point>> = points.collect();

    if points.iter().flatten().any(|&p| contains(rect, p)) {
        return true;
    }

    let closing = closed
        .then(|| {
            (
                points.last().copied().flatten(),
                points.first().copied().flatten(),
            )
        })
        .into_iter();

    points
        .windows(2)
        .map(|pair| (pair[0], pair[1]))
        .chain(closing)
        .any(|segment| match segment {
            (Some(a), Some(b)) => segment_crosses(rect, a, b),
            _ => false,
        })
}

fn polygon_touches(rings: impl Iterator<Item = Vec<Option<Point>>>, rect: Rectangle) -> bool {
    let rings: Vec<Vec<Option<Point>>> = rings.collect();

    if rings
        .iter()
        .any(|ring| path_touches(ring.iter().copied(), true, rect))
    {
        return true;
    }

    let Some(rings) = rings
        .iter()
        .map(|ring| ring.iter().copied().collect::<Option<Vec<Point>>>())
        .collect::<Option<Vec<_>>>()
    else {
        return false;
    };

    inside(&rings, rect.center())
}

fn inside(rings: &[Vec<Point>], point: Point) -> bool {
    let mut inside = false;

    for ring in rings {
        let Some(&last) = ring.last() else {
            continue;
        };

        let mut previous = last;

        for &current in ring {
            if (current.y > point.y) != (previous.y > point.y)
                && point.x
                    < (previous.x - current.x) * (point.y - current.y) / (previous.y - current.y)
                        + current.x
            {
                inside = !inside;
            }

            previous = current;
        }
    }

    inside
}

fn segment_crosses(rect: Rectangle, a: Point, b: Point) -> bool {
    let (dx, dy) = (b.x - a.x, b.y - a.y);
    let (mut t0, mut t1) = (0.0f32, 1.0f32);

    for (p, q) in [
        (-dx, a.x - rect.x),
        (dx, rect.x + rect.width - a.x),
        (-dy, a.y - rect.y),
        (dy, rect.y + rect.height - a.y),
    ] {
        if p == 0.0 {
            // Parallel to this edge: outside it means no crossing at all.
            if q < 0.0 {
                return false;
            }
        } else {
            let t = q / p;

            if p < 0.0 {
                t0 = t0.max(t);
            } else {
                t1 = t1.min(t);
            }

            if t0 > t1 {
                return false;
            }
        }
    }

    true
}

fn contains(rect: Rectangle, point: Point) -> bool {
    point.x >= rect.x
        && point.x <= rect.x + rect.width
        && point.y >= rect.y
        && point.y <= rect.y + rect.height
}

fn overlaps(a: Rectangle, b: Rectangle) -> bool {
    a.x <= b.x + b.width && b.x <= a.x + a.width && a.y <= b.y + b.height && b.y <= a.y + a.height
}

fn distance_to(rect: Rectangle, point: Point) -> f32 {
    let dx = (rect.x - point.x)
        .max(point.x - (rect.x + rect.width))
        .max(0.0);
    let dy = (rect.y - point.y)
        .max(point.y - (rect.y + rect.height))
        .max(0.0);

    dx.hypot(dy)
}

fn grow(rect: Rectangle, by: f32) -> Rectangle {
    Rectangle {
        x: rect.x - by,
        y: rect.y - by,
        width: rect.width + 2.0 * by,
        height: rect.height + 2.0 * by,
    }
}

pub(crate) fn find_visible_layer<T: Send + Sync + 'static>(
    layers: &mut LayerCollection,
    key: LayerKey,
) -> Option<&mut LayerState<T>> {
    let index = layers.iter().position(|layer| {
        layer
            .as_any()
            .downcast_ref::<LayerState<T>>()
            .is_some_and(|layer| layer.key == key)
    })?;

    if !layers.is_visible(index) {
        return None;
    }

    layers.get_mut(index)?.as_any_mut().downcast_mut()
}

pub(crate) fn find_layer<T: Send + Sync + 'static>(
    layers: &mut LayerCollection,
    key: LayerKey,
) -> Option<(usize, &mut LayerState<T>)> {
    layers.iter_mut().enumerate().find_map(|(index, layer)| {
        layer
            .as_any_mut()
            .downcast_mut::<LayerState<T>>()
            .filter(|layer| layer.key == key)
            .map(|layer| (index, layer))
    })
}

/// What a hit test needs, prepared once per event rather than per feature.
pub(crate) struct HitContext<'a> {
    pub projector: &'a Projector,
    pub view: &'a MapView,
    /// Widget-local, logical pixels.
    pub cursor: Point,
    /// `cursor` in the view's CRS, for geometry tests. Computed on first use,
    /// so a layer of points never pays for it.
    map_cursor: Option<Option<Point2>>,
}

impl<'a> HitContext<'a> {
    pub fn new(projector: &'a Projector, view: &'a MapView, cursor: Point) -> Self {
        Self {
            projector,
            view,
            cursor,
            map_cursor: None,
        }
    }

    fn map_cursor(&mut self) -> Option<Point2> {
        *self.map_cursor.get_or_insert_with(|| {
            self.view
                .screen_to_map(Point2::new(self.cursor.x as f64, self.cursor.y as f64))
        })
    }
}

fn hits<T>(feature: &mut MapFeature<T>, hit: HitArea, ctx: &mut HitContext<'_>) -> bool {
    match hit {
        HitArea::None => false,
        HitArea::Point { radius } => {
            points(&feature.geometry).any(|position| match ctx.projector.project(&position) {
                Some(point) => point.distance(ctx.cursor) <= radius,
                None => false,
            })
        }
        HitArea::Rect(rect) => {
            points(&feature.geometry).any(|position| match ctx.projector.project(&position) {
                Some(point) => Rectangle {
                    x: point.x + rect.x,
                    y: point.y + rect.y,
                    ..rect
                }
                .contains(ctx.cursor),
                None => false,
            })
        }
        HitArea::Geometry { tolerance } => {
            let Some(cursor) = ctx.map_cursor() else {
                return false;
            };

            // A pixel tolerance in map units. `resolution` is map units per
            // logical pixel, which is the same thing `Projector` works in.
            let tolerance = tolerance as f64 * ctx.view.resolution();

            let Some(projected) = feature.projected(ctx.view.crs()) else {
                return false;
            };

            // The bounding box rejects the overwhelming majority for the price
            // of four comparisons.
            if let Some(bounds) = projected.bounds
                && (cursor.x() < bounds.x_min() - tolerance
                    || cursor.x() > bounds.x_max() + tolerance
                    || cursor.y() < bounds.y_min() - tolerance
                    || cursor.y() > bounds.y_max() + tolerance)
            {
                return false;
            }

            projected.geometry.is_point_inside(&cursor, tolerance)
        }
    }
}

impl<T> MapFeature<T> {
    /// The geometry in `crs`, projecting and caching it if needed.
    fn projected(&mut self, crs: &Crs) -> Option<&Projected> {
        if self.projected.as_ref().is_none_or(|p| &p.crs != crs) {
            let projection = crs.get_projection::<GeoPoint2d, Point2>()?;
            let geometry = self.geometry.project(&*projection)?;

            self.projected = Some(Projected {
                crs: crs.clone(),
                bounds: geometry.bounding_rectangle(),
                geometry,
            });
        }

        self.projected.as_ref()
    }
}

/// The positions of a geometry, for the point-shaped hit areas.
fn points(geometry: &Geom<GeoPoint2d>) -> impl Iterator<Item = GeoPoint2d> + '_ {
    use galileo::galileo_types::MultiPoint;

    let (single, many) = match geometry {
        Geom::Point(point) => (Some(*point), None),
        Geom::MultiPoint(points) => (None, Some(points.iter_points())),
        _ => (None, None),
    };

    single.into_iter().chain(many.into_iter().flatten())
}
