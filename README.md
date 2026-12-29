# galileo-iced

A map widget for `iced` backed by `galileo` renderer

## Usage

Keep a `MapState` in application state, build a `MapWidget` from
it in `view`, and return `MapState::redraw_subscription` from
`subscription`:

```
use galileo::MapBuilder;
use galileo::layer::raster_tile_layer::RasterTileLayerBuilder;
use galileo_iced::{MapState, MapWidget};
use iced::{Element, Subscription};

#[derive(Debug, Clone)]
enum Message {
    MapRedraw,
}

struct App {
    map: MapState,
}

impl App {
    fn new() -> Self {
        let layer = RasterTileLayerBuilder::new_osm()
            .build()
            .expect("failed to build the OSM layer");

        Self {
            map: MapState::new(MapBuilder::default().with_layer(layer).build()),
        }
    }

    fn update(&mut self, _message: Message) {}

    fn view(&self) -> Element<'_, Message> {
        MapWidget::new(&self.map).default_controls().into()
    }

    fn subscription(&self) -> Subscription<Message> {
        self.map.redraw_subscription(|| Message::MapRedraw)
    }
}
```

The subscription is not optional: tiles load in the background, and without
it iced has no reason to repaint when they arrive.

A new `MapWidget` is static. `.default_controls()` gives it drag to pan,
right drag to rotate and tilt, wheel and pinch to zoom.

## Controls

Actions that can be performed on the map can be bound to inputs registered by `iced`. You can do this by using the `MapWidget::bind()` method passing inside an action connected to the input.

```
use galileo_iced::input::*;

fn view(state: &MapState) -> Element<'_, Message> {
  MapWidget::new(state)
    // Bindings before the defaults win over them.
    .bind(Zoom::with(wheel_with(Modifiers::CTRL).scale(Zoom::PER_WHEEL_LINE))
        .on_end(|view| Message::Zoomed(view.clone())))
    .bind(Zoom::with(double_click(mouse::Button::Left).amount(1.0)))
    .bind(Rotate::with(key(Key::Character("q".into())).amount(15f64.to_radians())))
    .default_controls()
    .unbind(MapAction::Rotate)
    .view_limits(ViewLimits::default().no_tilt())
    .into()
}
```

`Pan::with(key(..))` does not compile: a key measures nothing until it is given
`.pixels(x, y)`.

`Select` draws a selection box with a drag and reports it when the drag ends. You can use `MapState::features_in` or `LayerState::features_in` to retrieve features inside.
Selection is not a part of `default_controls()`.

## Overlays

`MapWidget::push` puts an ordinary iced widget to a geographic position.
It keeps its place as the map moves, and behaves like any other child in any other container.

```
fn view(state: &MapState) -> Element<'_, Message> {
  MapWidget::new(state)
    .push(button(text("Seoul")).on_press(Message::Selected), latlon!(37.566, 126.978))
    .into()
}
```

`MapState::project` exposes the same geographic-to-screen conversion for
cases that need the coordinates directly.

## Clicks

`MapWidget::on_click` reports a button pressed and released on the map
without dragging it.

```
fn view(state: &MapState) -> Element<'_, Message> {
  MapWidget::new(state)
    .on_click(|click| match click.button {
        mouse::Button::Right => Message::Menu(click),
        _ => Message::Inspect(click),
    })
    .into()
}
```

## Showing where the pointer is

`MapWidget::on_cursor_move` reports the position under the pointer, as a
`GeoPoint2d`, and `None` once it leaves the map:

```
fn view(state: &MapState) -> Element<'_, Message> {
  MapWidget::new(state)
    .on_cursor_move(Message::CursorMoved)
    .into()
}
```
