//! Geometry and symbols on the map, with handlers attached to the features.
//!
//! Two thousand clickable points and one polygon, all drawn by galileo rather
//! than by iced widgets. Click a point to toggle it, drag it to move it, and
//! Shift + drag a box to select every point inside it.

use galileo::galileo_types::cartesian::Point3;
use galileo::galileo_types::geo::GeoPoint;
use galileo::galileo_types::geo::impls::GeoPoint2d;
use galileo::galileo_types::geometry::Geom;
use galileo::galileo_types::impls::{ClosedContour, Polygon};
use galileo::galileo_types::latlon;
use galileo::layer::feature_layer::symbol::SimplePolygonSymbol;
use galileo::layer::feature_layer::{FeatureId, FeatureLayerOptions};
use galileo::layer::raster_tile_layer::RasterTileLayerBuilder;
use galileo::render::point_paint::PointPaint;
use galileo::render::render_bundle::RenderBundle;
use galileo::{Color, Map, MapBuilder};
use galileo_iced::input::drag;
use galileo_iced::{
    FeatureEvent, FeatureLayerKey, Features, HitArea, MapFeature, MapState, MapWidget, Select,
    Selection, Symbol,
};
use iced::keyboard::Modifiers;
use iced::widget::{column, container, row, space, stack, text};
use iced::{Element, Length, Subscription, Widget, mouse};

/// Box the random points fall in.
const BOX: (f64, f64, f64, f64) = (33.0, 39.5, 124.5, 131.5);

const COUNT: usize = 2000;

fn main() -> iced::Result {
    iced::application(App::new, App::update, App::view)
        .title("galileo_iced — features")
        .subscription(App::subscription)
        .window_size((1024.0, 768.0))
        .run()
}

#[derive(Clone)]
struct Place {
    name: String,
    selected: bool,
}

struct App {
    map: MapState,
    places: FeatureLayerKey<Place>,
    #[allow(dead_code)]
    region: FeatureLayerKey<()>,
    hovered: Option<String>,
    clicked: Option<String>,
    /// The place being dragged, and where it was when the drag began.
    dragging: Option<(FeatureId, GeoPoint2d)>,
}

#[derive(Debug, Clone)]
enum Message {
    Redraw,
    Clicked(FeatureId),
    DoubleClicked(String),
    Hovered(Option<String>),
    Selected(Selection),
    Grabbed(FeatureId),
    /// A place dragged from under the pointer at `start` to under `now`.
    Dragged {
        start: GeoPoint2d,
        now: GeoPoint2d,
    },
    Dropped,
}

impl App {
    fn new() -> Self {
        let map = MapState::new(create_map());

        // A polygon, under the points: galileo draws layers in the order they
        // were added, so this one goes in first.
        let region = map.add_feature_layer(
            [MapFeature::new(
                (),
                Geom::Polygon(Polygon::from(ClosedContour::new(vec![
                    latlon!(35.0, 126.0),
                    latlon!(35.0, 128.0),
                    latlon!(37.0, 128.0),
                    latlon!(37.0, 126.0),
                ]))),
            )],
            SimplePolygonSymbol::new(Color::from_hex("#2a6ff055")),
        );

        // Points
        let places = map.add_feature_layer_with_options(
            random_places(COUNT)
                .into_iter()
                .map(|(position, place)| MapFeature::point(position, place)),
            PlaceSymbol,
            FeatureLayerOptions {
                // One big buffer draws faster; a smaller one makes a single
                // feature cheaper to re-render after `modify`.
                buffer_size_limit: 100_000,
                ..Default::default()
            },
        );

        Self {
            map,
            places,
            region,
            hovered: None,
            clicked: None,
            dragging: None,
        }
    }

    fn update(&mut self, message: Message) {
        match message {
            Message::Redraw => {}
            Message::Clicked(id) => {
                self.clicked = self
                    .map
                    .feature_layer(self.places, |layer| {
                        layer.modify(id, |feature| {
                            let place = feature.data_mut();
                            place.selected = !place.selected;

                            format!(
                                "{} {}",
                                place.name,
                                if place.selected {
                                    "selected"
                                } else {
                                    "cleared"
                                }
                            )
                        })
                    })
                    .flatten();
            }
            Message::DoubleClicked(name) => self.clicked = Some(format!("{name} double-clicked")),
            Message::Hovered(name) => self.hovered = name,
            Message::Selected(selection) => {
                let ids = self.map.features_in(self.places, selection.rect);

                self.map.feature_layer(self.places, |layer| {
                    let previous: Vec<FeatureId> = layer
                        .iter()
                        .filter(|(_, feature)| feature.data().selected)
                        .map(|(id, _)| id)
                        .collect();

                    layer.modify_many(&previous, |feature| feature.data_mut().selected = false);
                    layer.modify_many(&ids, |feature| feature.data_mut().selected = true);
                });

                self.clicked = Some(format!("{} places selected", ids.len()));
            }
            Message::Grabbed(id) => {
                let grabbed = self.map.feature_layer(self.places, |layer| {
                    let feature = layer.get(id)?;
                    let Geom::Point(origin) = feature.geometry() else {
                        return None;
                    };

                    Some((*origin, feature.data().name.clone()))
                });

                if let Some((origin, name)) = grabbed.flatten() {
                    self.dragging = Some((id, origin));
                    self.clicked = Some(format!("dragging {name}"));
                }
            }
            Message::Dragged { start, now } => {
                let Some((id, origin)) = self.dragging else {
                    return;
                };

                // The pointer's offset since the press, applied to where the
                // place was then: the place keeps its distance from the
                // pointer, and nothing accumulates across steps.
                let moved = latlon!(
                    origin.lat() + (now.lat() - start.lat()),
                    origin.lon() + (now.lon() - start.lon())
                );

                self.map.feature_layer(self.places, |layer| {
                    layer.modify(id, |feature| feature.set_geometry(moved))
                });
            }
            Message::Dropped => {
                if let Some((id, _)) = self.dragging.take() {
                    self.clicked = self
                        .map
                        .feature_layer(self.places, |layer| {
                            layer.get(id).map(|f| format!("{} dropped", f.data().name))
                        })
                        .flatten();
                }
            }
        }
    }

    fn view(&self) -> impl Widget<Message> + '_ {
        let map = MapWidget::new(&self.map)
            .default_controls()
            .bind(Select::with(
                drag((Modifiers::SHIFT, mouse::Button::Left)),
                |selection| Message::Selected(*selection),
            ))
            .features(
                Features::new(self.places)
                    .draggable(mouse::Button::Left)
                    .on_event(|event| match event {
                        FeatureEvent::Clicked(hit) => Some(Message::Clicked(hit.id)),
                        FeatureEvent::DragStarted(drag) => Some(Message::Grabbed(drag.hit.id)),
                        FeatureEvent::Dragged(drag) => Some(Message::Dragged {
                            start: drag.start_position?,
                            now: drag.hit.position?,
                        }),
                        FeatureEvent::DragEnded(_) => Some(Message::Dropped),
                        FeatureEvent::Entered(hit) => {
                            Some(Message::Hovered(Some(hit.data.name.clone())))
                        }
                        FeatureEvent::Exited(_) => Some(Message::Hovered(None)),
                        _ => None,
                    })
                    .on_double_click(|hit| Some(Message::DoubleClicked(hit.data.name.clone())))
                    .interaction(mouse::Interaction::Pointer),
            );

        let status = row![
            text(self.hovered.as_deref().unwrap_or("—")),
            space::horizontal(),
            text(self.clicked.as_deref().unwrap_or_default()),
        ]
        .padding(8);

        // `W` is the type of the pinned children, and this map has none, so
        // it has to be named for inference to settle.
        let map: MapWidget<Message, Element<'_, Message>> = map;

        stack![
            map,
            column![
                space::vertical().height(Length::Fill),
                container(status).width(Length::Fill),
            ],
        ]
    }

    fn subscription(&self) -> Subscription<Message> {
        self.map.redraw_subscription(|| Message::Redraw)
    }
}

/// Draws a place as a dot
struct PlaceSymbol;

impl PlaceSymbol {
    fn diameter(place: &Place) -> f32 {
        if place.selected { 10.0 } else { 4.0 }
    }
}

impl Symbol<Place> for PlaceSymbol {
    fn render(
        &self,
        data: &Place,
        geometry: &Geom<Point3>,
        min_resolution: f64,
        bundle: &mut RenderBundle,
    ) {
        let Geom::Point(point) = geometry else {
            return;
        };

        let color = if data.selected {
            Color::RED
        } else {
            Color::from_hex("#1b1b1b")
        };

        let paint = PointPaint::circle(color, Self::diameter(data));

        bundle.add_point(point, &paint, min_resolution);
    }

    fn hit_area(&self, data: &Place) -> HitArea {
        HitArea::Point {
            radius: Self::diameter(data) / 2.0,
        }
    }
}

fn random_places(count: usize) -> Vec<(GeoPoint2d, Place)> {
    // A cheap deterministic spread
    let mut seed = 0x2545_f491_4f6c_dd1d_u64;
    let mut next = move || {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;

        (seed >> 11) as f64 / (1u64 << 53) as f64
    };

    (0..count)
        .map(|index| {
            let lat = BOX.0 + next() * (BOX.1 - BOX.0);
            let lon = BOX.2 + next() * (BOX.3 - BOX.2);

            (
                latlon!(lat, lon),
                Place {
                    name: format!("place {index}"),
                    selected: false,
                },
            )
        })
        .collect()
}

fn create_map() -> Map {
    let tiles = RasterTileLayerBuilder::new_osm()
        .build()
        .expect("failed to build the tile layer");

    MapBuilder::default()
        .with_layer(tiles)
        .with_latlon(36.2, 128.0)
        .with_z_level(8)
        .build()
}
