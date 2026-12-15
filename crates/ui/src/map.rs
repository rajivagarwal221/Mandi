//! A small SVG map: zone outlines, a route and labelled pins (design §8, no
//! tiled maps). Tapping it can pick a point.

use leptos::{ev::MouseEvent, prelude::*, svg};
use serde::{Deserialize, Serialize};
use wasm_bindgen::{JsCast, prelude::Closure};

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Point {
    pub lat: f64,
    pub lon: f64,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Pin {
    Shop,
    Home,
    /// The same place, seen by the rider.
    Customer,
    Rider,
}

impl Pin {
    fn label(self) -> &'static str {
        match self {
            Pin::Shop => "Shop",
            Pin::Home => "You",
            Pin::Customer => "Customer",
            Pin::Rider => "Rider",
        }
    }

    fn class(self) -> &'static str {
        match self {
            Pin::Shop => "pin shop",
            Pin::Home | Pin::Customer => "pin home",
            Pin::Rider => "pin rider",
        }
    }
}

/// A delivery zone: its name (may be empty) and corners.
#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct Area {
    pub name: String,
    pub ring: Vec<Point>,
}

/// Everything drawn on a map.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Scene {
    pub zones: Vec<Area>,
    pub route: Vec<Point>,
    pub pins: Vec<(Pin, Point)>,
}

/// Width of the drawing in SVG units; the height follows the area's shape.
const WIDTH: f64 = 320.0;
/// Room for a pin's label at the edge.
const PAD: f64 = 34.0;

/// Turns map positions into SVG positions and back. Over a few kilometres a
/// flat map is accurate enough once longitude is squeezed by the latitude.
#[derive(Clone, Copy, Debug, PartialEq)]
struct View {
    west: f64,
    north: f64,
    /// SVG units per degree of latitude.
    scale: f64,
    squeeze: f64,
    height: f64,
    /// Where the west edge is drawn, so a tall area sits in the middle.
    left: f64,
}

impl View {
    fn fit(scene: &Scene) -> Option<View> {
        let all = || {
            scene
                .zones
                .iter()
                .flat_map(|z| &z.ring)
                .chain(&scene.route)
                .chain(scene.pins.iter().map(|(_, p)| p))
        };
        let first = all().next()?;
        let (mut south, mut north) = (first.lat, first.lat);
        let (mut west, mut east) = (first.lon, first.lon);
        for p in all() {
            south = south.min(p.lat);
            north = north.max(p.lat);
            west = west.min(p.lon);
            east = east.max(p.lon);
        }
        let squeeze = ((south + north) / 2.0).to_radians().cos();
        // At least about 500 m across, so a single pin still makes a map.
        let wide = ((east - west) * squeeze).max(0.005);
        let scale = (WIDTH - 2.0 * PAD) / wide;
        let height = ((north - south) * scale).clamp(160.0, 420.0);
        let scale = scale.min(height / (north - south).max(1e-9));
        Some(View {
            west,
            north,
            scale,
            squeeze,
            height: height + 2.0 * PAD,
            left: (WIDTH - (east - west) * squeeze * scale) / 2.0,
        })
    }

    fn place(&self, p: Point) -> (f64, f64) {
        (
            self.left + (p.lon - self.west) * self.squeeze * self.scale,
            PAD + (self.north - p.lat) * self.scale,
        )
    }

    fn point_at(&self, x: f64, y: f64) -> Point {
        Point {
            lat: self.north - (y - PAD) / self.scale,
            lon: self.west + (x - self.left) / (self.squeeze * self.scale),
        }
    }

    /// Where to write a zone's name: the middle of its corners.
    fn middle(&self, ring: &[Point]) -> (f64, f64) {
        let n = ring.len().max(1) as f64;
        self.place(Point {
            lat: ring.iter().map(|p| p.lat).sum::<f64>() / n,
            lon: ring.iter().map(|p| p.lon).sum::<f64>() / n,
        })
    }

    fn path(&self, points: &[Point]) -> String {
        points
            .iter()
            .map(|p| {
                let (x, y) = self.place(*p);
                format!("{x:.1},{y:.1}")
            })
            .collect::<Vec<_>>()
            .join(" ")
    }
}

/// Draws the scene. With `on_pick`, tapping the map reports that point.
#[component]
pub fn Map(
    #[prop(into)] scene: Signal<Scene>,
    /// Says what the map shows, for screen readers.
    label: &'static str,
    #[prop(optional)] on_pick: Option<Callback<Point>>,
) -> impl IntoView {
    let node = NodeRef::<svg::Svg>::new();
    let pick = move |ev: MouseEvent| {
        let (Some(cb), Some(svg), Some(v)) = (
            on_pick,
            node.get_untracked(),
            View::fit(&scene.get_untracked()),
        ) else {
            return;
        };
        let shown = svg.get_bounding_client_rect();
        if shown.width() > 0.0 {
            let unit = WIDTH / shown.width();
            let x = (f64::from(ev.client_x()) - shown.left()) * unit;
            let y = (f64::from(ev.client_y()) - shown.top()) * unit;
            cb.run(v.point_at(x, y));
        }
    };

    // Depend on the scene alone: going through a memo of the view as well made
    // Leptos skip redraws when a pin moved without changing the map's edges.
    move || {
        let s = scene.get();
        View::fit(&s).map(|v| {
            view! {
                <svg node_ref=node class="map" class:pick=on_pick.is_some() role="img" aria-label=label
                    viewBox=format!("0 0 {WIDTH} {:.0}", v.height) on:click=pick>
                    {s.zones.iter().map(|z| {
                        let (x, y) = v.middle(&z.ring);
                        view! {
                            <polygon class="zone" points=v.path(&z.ring)/>
                            <text class="zone-name" x=x y=y text-anchor="middle">{z.name.clone()}</text>
                        }
                    }).collect_view()}
                    <polyline class="route" points=v.path(&s.route)/>
                    {s.pins.iter().map(|(pin, p)| {
                        let (x, y) = v.place(*p);
                        view! {
                            <g class=pin.class() transform=format!("translate({x:.1} {y:.1})")>
                                <circle r="7"/>
                                <text y="-11" text-anchor="middle">{pin.label()}</text>
                            </g>
                        }
                    }).collect_view()}
                </svg>
            }
        })
    }
}

/// Asks the browser where the person is (it asks them first).
pub fn locate(found: Callback<Result<Point, &'static str>>) {
    const BLOCKED: &str = "Couldn't get your location. Tap the map instead.";
    let Ok(geo) = window().navigator().geolocation() else {
        found.run(Err(BLOCKED));
        return;
    };
    let ok = Closure::once_into_js(move |pos: web_sys::Position| {
        let c = pos.coords();
        found.run(Ok(Point {
            lat: c.latitude(),
            lon: c.longitude(),
        }));
    });
    let failed = Closure::once_into_js(move |_: web_sys::PositionError| found.run(Err(BLOCKED)));
    if geo
        .get_current_position_with_error_callback(ok.unchecked_ref(), Some(failed.unchecked_ref()))
        .is_err()
    {
        found.run(Err(BLOCKED));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(lat: f64, lon: f64) -> Point {
        Point { lat, lon }
    }

    fn bandra() -> Scene {
        Scene {
            zones: vec![Area {
                name: "Bandra".into(),
                ring: vec![
                    p(19.04, 72.82),
                    p(19.04, 72.86),
                    p(19.08, 72.86),
                    p(19.08, 72.82),
                ],
            }],
            ..Default::default()
        }
    }

    #[test]
    fn the_zone_fits_inside_the_drawing() {
        let s = bandra();
        let v = View::fit(&s).unwrap();
        for c in &s.zones[0].ring {
            let (x, y) = v.place(*c);
            assert!((PAD - 0.1..=WIDTH - PAD + 0.1).contains(&x), "{x}");
            assert!((PAD - 0.1..=v.height - PAD + 0.1).contains(&y), "{y}");
        }
        // Centred: as much space on the left as on the right.
        let (west, east) = (v.place(p(19.06, 72.82)).0, v.place(p(19.06, 72.86)).0);
        assert!((west - (WIDTH - east)).abs() < 0.1, "{west} {east}");
        // North is up.
        assert!(v.place(p(19.08, 72.84)).1 < v.place(p(19.04, 72.84)).1);
    }

    #[test]
    fn a_tap_comes_back_as_the_same_place() {
        let v = View::fit(&bandra()).unwrap();
        let home = p(19.07, 72.85);
        let (x, y) = v.place(home);
        let back = v.point_at(x, y);
        assert!((back.lat - home.lat).abs() < 1e-9 && (back.lon - home.lon).abs() < 1e-9);
    }

    #[test]
    fn empty_and_single_point_scenes() {
        assert_eq!(View::fit(&Scene::default()), None);
        let one = Scene {
            pins: vec![(Pin::Shop, p(19.06, 72.83))],
            ..Default::default()
        };
        let v = View::fit(&one).unwrap();
        assert!(v.scale.is_finite() && v.height.is_finite());
    }
}
