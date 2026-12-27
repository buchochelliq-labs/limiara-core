//! Where a country is, as four numbers: the broad region a maps provider is
//! told to look in first for a workspace's country (ADR 0046 §4.3).
//!
//! It is never narrower than the country's main part, so it says which
//! country and nothing else: no town, and never where a member is.
//!
//! The table covers the countries the address form has a format for
//! (`addressFormats` in `apps/web/src/objects/address.ts`). Any other
//! country has no region, and nothing is sent for it.
//!
//! Source: Natural Earth 5.2, "Admin 0 – Countries", 1:50 million, read on
//! 2026-12-27, which is in the public domain (naturalearthdata.com, terms
//! of use). Each box is the smallest one around the country's main part,
//! rounded outwards to a whole degree, and one degree further where the
//! simplified coast stops short of the real one (the south of Spain,
//! Britain, Italy and Portugal, the east of Ireland). "Main part" leaves
//! out what would stretch the box over other countries or an ocean: the
//! Azores and Madeira, the Canary Islands, overseas France, the Caribbean
//! Netherlands, Alaska and Hawaii, Canada's Arctic islands, and New
//! Zealand's outer islands. The region is a hint of what to suggest first,
//! not a filter.

use device_places::Region;

/// Country, then its southern, northern, western and eastern edges, in
/// whole degrees. Sorted by country.
const BOXES: [(&str, [i16; 4]); 12] = [
    ("AU", [-44, -10, 113, 154]),
    ("CA", [41, 72, -141, -52]),
    ("DE", [47, 56, 5, 16]),
    ("ES", [35, 44, -10, 5]),
    ("FR", [41, 52, -5, 10]),
    ("GB", [49, 61, -9, 2]),
    ("IE", [51, 56, -11, -5]),
    ("IT", [35, 48, 6, 19]),
    ("NL", [50, 54, 3, 8]),
    ("NZ", [-48, -34, 166, 179]),
    ("PT", [36, 43, -10, -6]),
    ("US", [24, 50, -125, -66]),
];

/// The region of `country` (ISO 3166-1 alpha-2), or `None` for one the
/// table does not have.
pub fn region(country: &str) -> Option<Region> {
    let (_, [south, north, west, east]) = BOXES.iter().find(|(code, _)| *code == country)?;
    let [south, north, west, east] = [south, north, west, east].map(|edge| f64::from(*edge));
    Some(Region {
        latitude: (south + north) / 2.0,
        longitude: (west + east) / 2.0,
        latitude_span: north - south,
        longitude_span: east - west,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn holds(country: &str, latitude: f64, longitude: f64) -> bool {
        let near = region(country).expect(country);
        (latitude - near.latitude).abs() <= near.latitude_span / 2.0
            && (longitude - near.longitude).abs() <= near.longitude_span / 2.0
    }

    /// The settings page says which countries can be sent, from a list of
    /// its own, since an administrator may be on another device.
    #[test]
    fn the_settings_page_lists_the_same_countries() {
        let source = include_str!("../../../web/src/workspace/addressLookup.ts");
        let codes: Vec<_> = BOXES.iter().map(|(code, _)| format!("'{code}'")).collect();
        let entry = format!("ios: [{}],", codes.join(", "));
        assert!(source.contains(&entry), "{entry}");
    }

    /// Towns near each country's edges, and one that is not in it.
    #[test]
    fn a_region_holds_the_countrys_towns() {
        for (country, towns, elsewhere) in [
            (
                "AU",
                vec![
                    (-42.88, 147.33),
                    (-12.46, 130.84),
                    (-31.95, 115.86),
                    (-27.47, 153.03),
                ],
                (-36.85, 174.76),
            ),
            (
                "CA",
                vec![(43.65, -79.38), (47.56, -52.71), (48.43, -123.37)],
                (25.76, -80.19),
            ),
            (
                "DE",
                vec![(47.99, 7.85), (54.78, 9.44), (51.15, 14.97)],
                (48.86, 2.35),
            ),
            (
                "ES",
                vec![(36.01, -5.61), (43.36, -8.41), (39.57, 2.65)],
                (52.52, 13.4),
            ),
            (
                "FR",
                vec![(48.39, -4.49), (51.03, 2.38), (41.92, 8.74)],
                (40.42, -3.7),
            ),
            (
                "GB",
                vec![(50.07, -5.71), (60.15, -1.15), (54.6, -5.93), (52.48, 1.75)],
                (48.86, 2.35),
            ),
            (
                "IE",
                vec![
                    (51.85, -8.29),
                    (55.25, -7.26),
                    (53.35, -6.26),
                    (52.14, -10.27),
                ],
                (51.51, -0.13),
            ),
            (
                "IT",
                vec![(45.07, 7.69), (40.15, 18.49), (35.5, 12.61), (39.22, 9.12)],
                (48.86, 2.35),
            ),
            (
                "NL",
                vec![(50.85, 5.69), (53.22, 6.57), (52.08, 4.3)],
                (48.14, 11.58),
            ),
            (
                "NZ",
                vec![(-46.41, 168.35), (-36.85, 174.76), (-38.66, 178.02)],
                (-33.87, 151.21),
            ),
            (
                "PT",
                vec![
                    (38.71, -9.14),
                    (41.8, -6.76),
                    (37.02, -7.93),
                    (42.03, -8.63),
                    (38.96, -9.42),
                ],
                (40.42, -3.7),
            ),
            (
                "US",
                vec![
                    (25.76, -80.19),
                    (47.61, -122.33),
                    (44.8, -68.77),
                    (32.72, -117.16),
                ],
                (19.43, -99.13),
            ),
        ] {
            for (latitude, longitude) in towns {
                assert!(
                    holds(country, latitude, longitude),
                    "{country} {latitude} {longitude}"
                );
            }
            assert!(!holds(country, elsewhere.0, elsewhere.1), "{country}");
        }
    }

    /// Broad enough to say only the country, and always one a map takes.
    #[test]
    fn every_region_is_as_wide_as_a_country_and_valid() {
        assert!(
            BOXES.windows(2).all(|pair| pair[0].0 < pair[1].0),
            "sorted, no country twice"
        );
        for (country, _) in BOXES {
            assert!(platform_objects::address::is_country(country), "{country}");
            let near = region(country).expect(country);
            assert!(
                near.latitude_span >= 4.0 && near.longitude_span >= 4.0,
                "{country}"
            );
            assert!(
                near.latitude.abs() + near.latitude_span / 2.0 <= 90.0,
                "{country}"
            );
            assert!(
                near.longitude.abs() + near.longitude_span / 2.0 <= 180.0,
                "{country}"
            );
        }
    }

    #[test]
    fn a_country_without_a_region_has_none() {
        for unknown in ["JP", "XX", "", "pt", "Portugal"] {
            assert_eq!(region(unknown), None, "{unknown}");
        }
    }
}
