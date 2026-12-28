//! From degrees to the metres the parish limits are drawn in.

/// The four flat maps Portugal is drawn on, each with an EPSG code.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Zone {
    /// The mainland: 3763.
    Mainland,
    /// The central and eastern Azores: 5015.
    AzoresEast,
    /// The western Azores: 5014.
    AzoresWest,
    /// Madeira: 5016.
    Madeira,
}

/// A point on one of them, in metres.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Point {
    pub zone: Zone,
    pub x: f64,
    pub y: f64,
}

impl Zone {
    pub fn of_epsg(code: u32) -> Option<Self> {
        Some(match code {
            3763 => Self::Mainland,
            5015 => Self::AzoresEast,
            5014 => Self::AzoresWest,
            5016 => Self::Madeira,
            _ => return None,
        })
    }

    /// Middle longitude and latitude in degrees, scale, and what is added to
    /// the distance east.
    fn projection(self) -> (f64, f64, f64, f64) {
        match self {
            Self::Mainland => (-8.133_108_333_333_33, 39.668_258_333_333_3, 1.0, 0.0),
            Self::AzoresEast => (-27.0, 0.0, 0.9996, 500_000.0),
            Self::AzoresWest => (-33.0, 0.0, 0.9996, 500_000.0),
            Self::Madeira => (-15.0, 0.0, 0.9996, 500_000.0),
        }
    }
}

impl Point {
    /// `None` when the degrees are not near Portugal.
    pub fn of_degrees(longitude: f64, latitude: f64) -> Option<Self> {
        if !(30.0..=43.0).contains(&latitude) || !(-33.0..=-6.0).contains(&longitude) {
            return None;
        }
        let zone = if longitude > -10.0 {
            Zone::Mainland
        } else if longitude > -20.0 {
            Zone::Madeira
        } else if longitude > -29.5 {
            Zone::AzoresEast
        } else {
            Zone::AzoresWest
        };
        let (middle, origin, scale, east) = zone.projection();
        let (x, y) = transverse(longitude - middle, latitude);
        let (_, zero) = transverse(0.0, origin);
        Some(Self {
            zone,
            x: east + scale * x,
            y: scale * (y - zero),
        })
    }
}

/// Transverse Mercator on the GRS80 ellipsoid (Krüger's series to the third
/// order, far below a millimetre here): metres from the middle and from the
/// equator.
fn transverse(from_middle: f64, latitude: f64) -> (f64, f64) {
    const RADIUS: f64 = 6_378_137.0;
    const FLATTENING: f64 = 1.0 / 298.257_222_101;
    let n = FLATTENING / (2.0 - FLATTENING);
    let (n2, n3) = (n * n, n * n * n);
    let mean = RADIUS / (1.0 + n) * (1.0 + n2 / 4.0 + n2 * n2 / 64.0);
    let series = [
        n / 2.0 - 2.0 * n2 / 3.0 + 5.0 * n3 / 16.0,
        13.0 * n2 / 48.0 - 3.0 * n3 / 5.0,
        61.0 * n3 / 240.0,
    ];
    let e = 2.0 * n.sqrt() / (1.0 + n);
    let sin = latitude.to_radians().sin();
    let t = (sin.atanh() - e * (e * sin).atanh()).sinh();
    let angle = from_middle.to_radians();
    let up = t.atan2(angle.cos());
    let across = (angle.sin() / t.hypot(1.0)).atanh();
    let (mut x, mut y) = (across, up);
    for (term, factor) in [2.0, 4.0, 6.0].into_iter().zip(series) {
        x += factor * (term * up).cos() * (term * across).sinh();
        y += factor * (term * up).sin() * (term * across).cosh();
    }
    (mean * x, mean * y)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn near(degrees: (f64, f64), zone: Zone, x: f64, y: f64) {
        let point = Point::of_degrees(degrees.0, degrees.1).expect("in Portugal");
        assert_eq!(point.zone, zone);
        assert!(
            (point.x - x).abs() < 0.01 && (point.y - y).abs() < 0.01,
            "{point:?}"
        );
    }

    /// The origin of each map, and points whose distance on the ellipsoid is
    /// known: along the middle line it is the arc of the meridian.
    #[test]
    fn degrees_become_metres() {
        near(
            (-8.133_108_333_333_33, 39.668_258_333_333_3),
            Zone::Mainland,
            0.0,
            0.0,
        );
        // The meridian's arc from the equator to 38° N is 4,207,498.02 m.
        near((-27.0, 38.0), Zone::AzoresEast, 500_000.0, 4_205_815.02);
        near((-33.0, 38.0), Zone::AzoresWest, 500_000.0, 4_205_815.02);
        assert_eq!(
            Point::of_degrees(-17.0, 32.7).map(|p| p.zone),
            Some(Zone::Madeira)
        );
        // As far west as east.
        let (a, b) = (
            Point::of_degrees(-9.0, 40.0),
            Point::of_degrees(-7.266_216_666_666_66, 40.0),
        );
        let (a, b) = (a.expect("in"), b.expect("in"));
        assert!((a.x + b.x).abs() < 0.001 && (a.y - b.y).abs() < 0.001);
        for (longitude, latitude) in [(0.0, 0.0), (-0.1, 51.5), (f64::NAN, 40.0), (40.0, -8.0)] {
            assert_eq!(Point::of_degrees(longitude, latitude), None);
        }
    }
}
