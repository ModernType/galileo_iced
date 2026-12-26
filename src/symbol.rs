use std::sync::Arc;

use galileo::decoded_image::DecodedImage;
use galileo::error::GalileoError;
use galileo::galileo_types::cartesian::{Point3, Size as MapSize, Vector2};
use galileo::galileo_types::geometry::Geom;
use galileo::layer::feature_layer::Symbol as GalileoSymbol;
use galileo::layer::feature_layer::symbol::{
    CirclePointSymbol, SimpleContourSymbol, SimplePolygonSymbol,
};
use galileo::render::point_paint::MarkerStyle;
use galileo::render::render_bundle::RenderBundle;
use iced_core::Rectangle;

use crate::feature::HitArea;

/// Draws the features of a layer and says where the pointer hits them.
///
/// This is essentially galileo's `Symbol` plus [`hit_area`](Self::hit_area).
///
/// ```no_run
/// # use galileo::galileo_types::cartesian::Point3;
/// # use galileo::galileo_types::geometry::Geom;
/// # use galileo::render::point_paint::PointPaint;
/// # use galileo::render::render_bundle::RenderBundle;
/// # use galileo::Color;
/// # use galileo_iced::{HitArea, Symbol};
/// struct Place { selected: bool }
///
/// struct PlaceSymbol;
///
/// impl PlaceSymbol {
///     fn diameter(place: &Place) -> f32 {
///         if place.selected { 14.0 } else { 8.0 }
///     }
/// }
///
/// impl Symbol<Place> for PlaceSymbol {
///     fn render(&self, place: &Place, geometry: &Geom<Point3>, min_resolution: f64, bundle: &mut RenderBundle) {
///         if let Geom::Point(point) = geometry {
///             let paint = PointPaint::circle(Color::RED, Self::diameter(place));
///             bundle.add_point(point, &paint, min_resolution);
///         }
///     }
///
///     fn hit_area(&self, place: &Place) -> HitArea {
///         HitArea::Point { radius: Self::diameter(place) / 2.0 }
///     }
/// }
/// ```
pub trait Symbol<T>: Send + Sync {
    /// Draws one feature; see galileo's `Symbol::render`. Hidden features are
    /// skipped before this is called.
    fn render(
        &self,
        data: &T,
        geometry: &Geom<Point3>,
        min_resolution: f64,
        bundle: &mut RenderBundle,
    );

    /// Determines how the click on symbol is registered. Should match the
    /// symbol's [`render`](Self::render) output or be some sensible value.
    fn hit_area(&self, _data: &T) -> HitArea {
        HitArea::None
    }
}

impl<T> Symbol<T> for CirclePointSymbol {
    fn render(
        &self,
        data: &T,
        geometry: &Geom<Point3>,
        min_resolution: f64,
        bundle: &mut RenderBundle,
    ) {
        GalileoSymbol::render(self, data, geometry, min_resolution, bundle);
    }

    fn hit_area(&self, _data: &T) -> HitArea {
        // `size` is the diameter (`PointPaint::circle`).
        HitArea::Point {
            radius: self.size as f32 / 2.0,
        }
    }
}

impl<T> Symbol<T> for SimpleContourSymbol {
    fn render(
        &self,
        data: &T,
        geometry: &Geom<Point3>,
        min_resolution: f64,
        bundle: &mut RenderBundle,
    ) {
        GalileoSymbol::render(self, data, geometry, min_resolution, bundle);
    }

    fn hit_area(&self, _data: &T) -> HitArea {
        // The line is centred on the geometry, so half its width either side.
        HitArea::Geometry {
            tolerance: self.width as f32 / 2.0,
        }
    }
}

impl<T> Symbol<T> for SimplePolygonSymbol {
    fn render(
        &self,
        data: &T,
        geometry: &Geom<Point3>,
        min_resolution: f64,
        bundle: &mut RenderBundle,
    ) {
        GalileoSymbol::render(self, data, geometry, min_resolution, bundle);
    }

    fn hit_area(&self, _data: &T) -> HitArea {
        // The fill, plus however far the stroke reaches past the outline:
        // half its width, moved out by its offset.
        HitArea::Geometry {
            tolerance: (self.stroke_width / 2.0 + self.stroke_offset.abs()) as f32,
        }
    }
}

/// Makes any galileo symbol a [`Symbol`] by stating its hit area.
///
/// For galileo symbols that keep their size private (`ImagePointSymbol`,
/// `ArbitraryGeometrySymbol`), or a third-party one. Every feature gets the
/// same hit area; a symbol that varies by feature should implement
/// [`Symbol`] itself.
///
/// ```no_run
/// # use galileo::layer::feature_layer::symbol::ArbitraryGeometrySymbol;
/// # use galileo_iced::{HitArea, WithHitArea};
/// let symbol = WithHitArea(ArbitraryGeometrySymbol::default(), HitArea::Point { radius: 2.5 });
/// ```
#[derive(Debug, Clone)]
pub struct WithHitArea<S>(
    /// The galileo symbol that draws.
    pub S,
    /// What every feature covers on screen.
    pub HitArea,
);

impl<T, S> Symbol<T> for WithHitArea<S>
where
    S: GalileoSymbol<T> + Send + Sync,
{
    fn render(
        &self,
        data: &T,
        geometry: &Geom<Point3>,
        min_resolution: f64,
        bundle: &mut RenderBundle,
    ) {
        self.0.render(data, geometry, min_resolution, bundle);
    }

    fn hit_area(&self, _data: &T) -> HitArea {
        self.1
    }
}

/// An icon symbol, whose hit area is the icon's own rectangle.
///
/// ```no_run
/// # use galileo::galileo_types::cartesian::Vector2;
/// # use galileo_iced::{ImageSymbol, MapFeature, MapState};
/// # fn f(state: &MapState, pins: Vec<MapFeature<()>>) -> Result<(), galileo::error::GalileoError> {
/// # let bytes: &[u8] = &[];
/// // anchored at the bottom centre, as a map pin usually is
/// let icon = ImageSymbol::from_bytes(bytes, Vector2::new(0.5, 1.0))?;
/// let layer = state.add_feature_layer(pins, icon);
/// # Ok(()) }
/// ```
#[derive(Debug, Clone)]
pub struct ImageSymbol {
    image: Arc<DecodedImage>,
    /// Position of the anchor within the image, as a fraction of its size.
    anchor: Vector2<f32>,
    size: MapSize<f32>,
}

impl ImageSymbol {
    /// Decodes an image. `anchor` is the point of the image that sits on the
    /// feature's position, as a fraction of the image size: `(0.5, 0.5)` is
    /// its centre and `(0.5, 1.0)` the middle of its bottom edge.
    pub fn from_bytes(bytes: &[u8], anchor: Vector2<f32>) -> Result<Self, GalileoError> {
        Ok(Self::new(DecodedImage::decode(bytes)?, anchor))
    }

    /// Builds the symbol from an already decoded image.
    pub fn new(image: DecodedImage, anchor: Vector2<f32>) -> Self {
        let size = image.size().cast::<f32>();

        Self {
            image: Arc::new(image),
            anchor,
            size,
        }
    }

    /// Draws the icon at `scale` times its pixel size.
    pub fn with_scale(mut self, scale: f32) -> Self {
        self.size = self.image.size().cast::<f32>() * scale;
        self
    }

    /// The rectangle the icon covers, relative to the feature's position.
    pub fn rect(&self) -> Rectangle {
        // galileo places the marker with its `anchor` fraction of the image
        // over the position (`render_bundle::screen_set::new_from_marker`).
        Rectangle {
            x: -self.anchor.dx() * self.size.width(),
            y: -self.anchor.dy() * self.size.height(),
            width: self.size.width(),
            height: self.size.height(),
        }
    }

    fn style(&self) -> MarkerStyle {
        MarkerStyle::Image {
            image: self.image.clone(),
            anchor: self.anchor,
            size: Some(self.size.cast()),
        }
    }
}

impl<T> Symbol<T> for ImageSymbol {
    fn render(
        &self,
        _feature: &T,
        geometry: &Geom<Point3>,
        _min_resolution: f64,
        bundle: &mut RenderBundle,
    ) {
        let style = self.style();

        match geometry {
            Geom::Point(point) => bundle.add_marker(point, &style),
            Geom::MultiPoint(points) => {
                use galileo::galileo_types::MultiPoint;

                points.iter_points().for_each(|point| {
                    bundle.add_marker(&point, &style);
                });
            }
            _ => {}
        }
    }

    fn hit_area(&self, _data: &T) -> HitArea {
        HitArea::Rect(self.rect())
    }
}
