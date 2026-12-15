//! Points on the map and GPS pings (design §7.3).

use chrono::{DateTime, Duration, Utc};
use serde::{Deserialize, Serialize};

use crate::DomainError;

/// A checked position: latitude −90..=90, longitude −180..=180, in degrees.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(try_from = "RawPoint")]
pub struct LatLon {
    lat: f64,
    lon: f64,
}

#[derive(Deserialize)]
struct RawPoint {
    lat: f64,
    lon: f64,
}

impl TryFrom<RawPoint> for LatLon {
    type Error = DomainError;

    fn try_from(p: RawPoint) -> Result<Self, Self::Error> {
        LatLon::new(p.lat, p.lon)
    }
}

impl LatLon {
    pub fn new(lat: f64, lon: f64) -> Result<LatLon, DomainError> {
        // NaN fails both range checks.
        if (-90.0..=90.0).contains(&lat) && (-180.0..=180.0).contains(&lon) {
            Ok(LatLon { lat, lon })
        } else {
            Err(DomainError::InvalidLocation)
        }
    }

    pub fn lat(self) -> f64 {
        self.lat
    }

    pub fn lon(self) -> f64 {
        self.lon
    }

    /// Straight-line distance over the ground in metres (haversine).
    pub fn distance_m(self, other: LatLon) -> f64 {
        const EARTH_RADIUS_M: f64 = 6_371_000.0;
        let (a, b) = (self.lat.to_radians(), other.lat.to_radians());
        let half_lat = ((b - a) / 2.0).sin();
        let half_lon = ((other.lon - self.lon).to_radians() / 2.0).sin();
        let h = half_lat * half_lat + a.cos() * b.cos() * half_lon * half_lon;
        2.0 * EARTH_RADIUS_M * h.sqrt().min(1.0).asin()
    }
}

/// How far ahead of the server a phone's clock may be.
const CLOCK_SLACK_SECS: i64 = 60;
/// Pings older than this are dropped (a buffer kept offline too long).
const MAX_PING_AGE_HOURS: i64 = 24;

/// One GPS reading as a phone sent it, not yet checked.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Ping {
    pub at: DateTime<Utc>,
    pub lat: f64,
    pub lon: f64,
    #[serde(default)]
    pub accuracy_m: Option<f64>,
}

impl Ping {
    /// The position, if this ping makes sense at time `now`.
    pub fn usable(&self, now: DateTime<Utc>) -> Option<LatLon> {
        if self.at > now + Duration::seconds(CLOCK_SLACK_SECS)
            || self.at < now - Duration::hours(MAX_PING_AGE_HOURS)
        {
            return None;
        }
        LatLon::new(self.lat, self.lon).ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_points_off_the_map() {
        assert!(LatLon::new(19.06, 72.83).is_ok());
        for (lat, lon) in [
            (91.0, 0.0),
            (-90.1, 0.0),
            (0.0, 180.5),
            (f64::NAN, 0.0),
            (0.0, f64::INFINITY),
        ] {
            assert_eq!(
                LatLon::new(lat, lon),
                Err(DomainError::InvalidLocation),
                "{lat},{lon}"
            );
        }
        assert!(serde_json::from_str::<LatLon>(r#"{"lat":200,"lon":0}"#).is_err());
    }

    #[test]
    fn distance_between_bandra_and_dadar_stations() {
        let bandra = LatLon::new(19.0544, 72.8406).unwrap();
        let dadar = LatLon::new(19.0186, 72.8446).unwrap();
        let d = bandra.distance_m(dadar);
        assert!((3_900.0..4_100.0).contains(&d), "{d}");
        assert_eq!(bandra.distance_m(bandra), 0.0);
    }

    #[test]
    fn unusable_pings_are_spotted() {
        let now = Utc::now();
        let ping = |secs: i64, lat: f64| Ping {
            at: now + Duration::seconds(secs),
            lat,
            lon: 72.83,
            accuracy_m: None,
        };
        assert!(ping(0, 19.0).usable(now).is_some());
        assert!(ping(-3_600, 19.0).usable(now).is_some());
        assert!(ping(30, 19.0).usable(now).is_some());
        assert!(ping(61, 19.0).usable(now).is_none());
        assert!(ping(-25 * 3_600, 19.0).usable(now).is_none());
        assert!(ping(0, 95.0).usable(now).is_none());
    }
}
