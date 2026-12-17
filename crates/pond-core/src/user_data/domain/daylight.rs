//! Whether it is daylight at the house, worked out on the device from the home's latitude and
//! longitude: no weather service is asked. Parcel sightings are announced only in daylight, since
//! parcels are not delivered in the dark and a camera's night picture throws up shapes that are
//! not there (the picture check called one "completely black" on 2026-12-17).

use chrono::{DateTime, Timelike, Utc};
use chrono_tz::Tz;

/// The sun's elevation below which it counts as dark: the end of civil twilight, when there is
/// still enough light outdoors to see a parcel without lamps.
pub const CIVIL_TWILIGHT_DEGREES: f64 = -6.0;

/// Daylight by the clock when the home's location is not set: from this hour...
pub const FALLBACK_DAY_STARTS: u32 = 6;
/// ...until this one, local time.
pub const FALLBACK_DAY_ENDS: u32 = 19;

/// The sun's elevation above the horizon in degrees at `lat`, `lon` (degrees, north and east
/// positive) and `at`. The usual low-precision solar position, good to well under a degree, which
/// is far finer than daylight needs.
pub fn sun_elevation_degrees(lat: f64, lon: f64, at: DateTime<Utc>) -> f64 {
    let julian_day = at.timestamp() as f64 / 86_400.0 + 2_440_587.5;
    let n = julian_day - 2_451_545.0;
    let mean_longitude = (280.460 + 0.985_647_4 * n).rem_euclid(360.0);
    let mean_anomaly = (357.528 + 0.985_600_3 * n).rem_euclid(360.0).to_radians();
    let ecliptic_longitude =
        (mean_longitude + 1.915 * mean_anomaly.sin() + 0.020 * (2.0 * mean_anomaly).sin())
            .to_radians();
    let obliquity = (23.439 - 0.000_000_4 * n).to_radians();
    let declination = (obliquity.sin() * ecliptic_longitude.sin()).asin();
    let right_ascension =
        (obliquity.cos() * ecliptic_longitude.sin()).atan2(ecliptic_longitude.cos());
    let sidereal_hours = (18.697_374_558 + 24.065_709_824_419_08 * n).rem_euclid(24.0);
    let hour_angle = (sidereal_hours * 15.0 + lon).to_radians() - right_ascension;
    let lat = lat.to_radians();
    (lat.sin() * declination.sin() + lat.cos() * declination.cos() * hour_angle.cos())
        .asin()
        .to_degrees()
}

/// What decides daylight at this house.
#[derive(Debug, Clone, PartialEq)]
pub enum Daylight {
    /// By the sun at the home's location.
    AtHome { lat: f64, lon: f64 },
    /// By the household's clock, when the location is not set.
    ByClock(Tz),
}

impl Daylight {
    /// From the settings' home location and timezone. (0, 0), the settings' default, means the
    /// location was never set; an unreadable timezone reads as UTC.
    pub fn from_home(lat: f64, lon: f64, timezone: &str) -> Self {
        let set = lat.is_finite() && lon.is_finite() && (lat != 0.0 || lon != 0.0);
        if set && (-90.0..=90.0).contains(&lat) && (-180.0..=180.0).contains(&lon) {
            Daylight::AtHome { lat, lon }
        } else {
            Daylight::ByClock(timezone.parse().unwrap_or(Tz::UTC))
        }
    }

    pub fn is_daylight(&self, at: DateTime<Utc>) -> bool {
        match self {
            Daylight::AtHome { lat, lon } => {
                sun_elevation_degrees(*lat, *lon, at) > CIVIL_TWILIGHT_DEGREES
            }
            Daylight::ByClock(tz) => {
                let hour = at.with_timezone(tz).hour();
                (FALLBACK_DAY_STARTS..FALLBACK_DAY_ENDS).contains(&hour)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(rfc3339: &str) -> DateTime<Utc> {
        DateTime::parse_from_rfc3339(rfc3339)
            .unwrap()
            .with_timezone(&Utc)
    }

    // Nairobi, the house these were measured for: sunrise about 06:20 and sunset about 18:45 EAT
    // in December, EAT being UTC+3.
    const NAIROBI: (f64, f64) = (-1.2921, 36.8219);

    #[test]
    fn the_sun_is_high_at_noon_and_below_the_horizon_at_midnight() {
        let noon = sun_elevation_degrees(NAIROBI.0, NAIROBI.1, at("2026-12-17T09:30:00Z"));
        assert!(noon > 60.0, "{noon}");
        let midnight = sun_elevation_degrees(NAIROBI.0, NAIROBI.1, at("2026-12-17T21:30:00Z"));
        assert!(midnight < -60.0, "{midnight}");
    }

    #[test]
    fn daylight_at_nairobi_runs_from_dawn_to_dusk() {
        let home = Daylight::from_home(NAIROBI.0, NAIROBI.1, "Africa/Nairobi");
        assert!(matches!(home, Daylight::AtHome { .. }));
        assert!(
            !home.is_daylight(at("2026-12-17T02:30:00Z")),
            "05:30 EAT is still dark"
        );
        assert!(
            home.is_daylight(at("2026-12-17T03:15:00Z")),
            "06:15 EAT: dawn"
        );
        assert!(
            home.is_daylight(at("2026-12-17T15:45:00Z")),
            "18:45 EAT: sunset"
        );
        assert!(
            !home.is_daylight(at("2026-12-17T16:30:00Z")),
            "19:30 EAT: dark"
        );
        assert!(
            !home.is_daylight(at("2026-12-16T21:44:00Z")),
            "00:44 EAT, the black picture"
        );
    }

    #[test]
    fn the_seasons_move_daylight_far_from_the_equator() {
        let london = Daylight::from_home(51.5, -0.12, "Europe/London");
        assert!(
            london.is_daylight(at("2026-06-21T20:30:00Z")),
            "a June evening is light"
        );
        assert!(
            !london.is_daylight(at("2026-12-21T17:30:00Z")),
            "a December evening is not"
        );
    }

    #[test]
    fn without_a_home_location_the_clock_decides() {
        let unset = Daylight::from_home(0.0, 0.0, "Africa/Nairobi");
        assert_eq!(unset, Daylight::ByClock(chrono_tz::Africa::Nairobi));
        assert!(unset.is_daylight(at("2026-12-17T03:00:00Z")), "06:00 EAT");
        assert!(!unset.is_daylight(at("2026-12-17T16:00:00Z")), "19:00 EAT");
        assert_eq!(
            Daylight::from_home(f64::NAN, 1.0, "not a zone"),
            Daylight::ByClock(Tz::UTC),
            "an unreadable location and timezone read as UTC by the clock"
        );
    }
}
