//! Custom map controls: rebinding actions, keyboard and double-click input, a
//! static mode, and messages attached to bindings.
//!
//! - **Default**: `default_controls()`, plus Shift + click to zoom out, arrow keys, `+` /
//!   `-` and double-click zoom. Click the map once to give it focus for keys.
//! - **Middle + Ctrl**: pan with the middle button, rotate with Shift + Left,
//!   and zoom only with Ctrl held, so a plain wheel would scroll a page.
//! - **Static**: no bindings, which is what a new widget starts with.
//!
//! The status line shows the messages the bindings produce: when a gesture
//! starts, and the view when it ends.

use galileo::layer::raster_tile_layer::RasterTileLayerBuilder;
use galileo::{Map, MapBuilder, MapView};
use galileo_iced::input::*;
use galileo_iced::{Binding, MapAction, MapState, MapWidget, Pan, Rotate, ViewLimits, Zoom};
use iced::keyboard::key::Named;
use iced::keyboard::{Key, Modifiers};
use iced::widget::{button, column, row, text};
use iced::{Element, Length, Subscription, Widget, mouse};

fn main() -> iced::Result {
    iced::application(App::new, App::update, App::view)
        .title("galileo_iced — controls")
        .subscription(App::subscription)
        .window_size((1024.0, 768.0))
        .run()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Mode {
    Default,
    MiddleCtrl,
    Static,
}

struct App {
    map: MapState,
    mode: Mode,
    status: String,
}

#[derive(Debug, Clone)]
enum Message {
    MapRedraw,
    SetMode(Mode),
    Started(MapAction),
    Ended(MapAction, MapView),
}

impl App {
    fn new() -> Self {
        Self {
            map: MapState::new(create_map()),
            mode: Mode::Default,
            status: "Drag, scroll or double-click the map".into(),
        }
    }

    fn update(&mut self, message: Message) {
        match message {
            Message::MapRedraw => {}
            Message::SetMode(mode) => self.mode = mode,
            Message::Started(action) => self.status = format!("{action:?} started"),
            Message::Ended(action, view) => {
                self.status = format!(
                    "{action:?} ended: resolution {:.1}, rotation {:.0}°, tilt {:.0}°",
                    view.resolution(),
                    view.rotation_z().to_degrees(),
                    view.rotation_x().to_degrees(),
                );
            }
        }
    }

    fn view(&self) -> impl Widget<Message> + '_ {
        // A new widget is static; each mode says what moves it.
        let map = MapWidget::<_, Element<'_, Message>>::new(&self.map);

        let map = match self.mode {
            // The defaults, plus keys and double click.
            Mode::Default => map
                .default_controls()
                // Steps move the content: the left arrow moves it right, to
                // reveal what lies to the west.
                .bind(report(Pan::with(key(Named::ArrowLeft).pixels(100.0, 0.0))))
                .bind(report(Pan::with(
                    key(Named::ArrowRight).pixels(-100.0, 0.0),
                )))
                .bind(report(Pan::with(key(Named::ArrowUp).pixels(0.0, 100.0))))
                .bind(report(Pan::with(key(Named::ArrowDown).pixels(0.0, -100.0))))
                // Zoom reads zoom levels: +1 magnifies twice.
                .bind(report(Zoom::with(
                    key(Key::Character("+".into())).amount(1.0),
                )))
                .bind(report(Zoom::with(
                    key(Key::Character("-".into())).amount(-1.0),
                )))
                .bind(report(Zoom::with(
                    double_click(mouse::Button::Left).amount(1.0),
                )))
                .bind(report(Zoom::with(
                    click((Modifiers::SHIFT, mouse::Button::Left)).amount(-1.0),
                ))),
            // Replaces the defaults outright.
            Mode::MiddleCtrl => map
                .controls([
                    report(Pan::with(drag(mouse::Button::Middle))),
                    // A drag measures pixels; Rotate reads radians.
                    report(Rotate::with(
                        drag((Modifiers::SHIFT, mouse::Button::Left))
                            .x()
                            .scale(Rotate::PER_PIXEL),
                    )),
                    // The wheel measures lines; Zoom reads zoom levels.
                    report(Zoom::with(
                        wheel_with(Modifiers::CTRL).scale(Zoom::PER_WHEEL_LINE),
                    )),
                    report(Zoom::with(pinch())),
                ])
                .view_limits(ViewLimits::default().no_tilt()),
            Mode::Static => map,
        };

        let mode = |label, mode| {
            button(text(label))
                .on_press_maybe((self.mode != mode).then_some(Message::SetMode(mode)))
        };

        column![
            row![
                mode("Default", Mode::Default),
                mode("Middle + Ctrl", Mode::MiddleCtrl),
                mode("Static", Mode::Static),
                text(&self.status),
            ]
            .spacing(10)
            .padding(10),
            map.width(Length::Fill).height(Length::Fill),
        ]
    }

    fn subscription(&self) -> Subscription<Message> {
        self.map.redraw_subscription(|| Message::MapRedraw)
    }
}

/// Attaches the status messages to a binding.
fn report(binding: Binding<Message>) -> Binding<Message> {
    let action = binding.action();

    binding
        .on_start(move |_| Message::Started(action))
        .on_end(move |view| Message::Ended(action, view.clone()))
}

fn create_map() -> Map {
    let osm = RasterTileLayerBuilder::new_osm()
        .with_file_cache_checked(".tile_cache")
        .build()
        .expect("failed to create the OSM layer");

    MapBuilder::default()
        .with_latlon(37.566, 126.978)
        .with_z_level(10)
        .with_layer(osm)
        .build()
}
