//! A made-up corner of the country. No parish, street, person or postcode
//! here is from the sources; only "Rua 1º de Maio" and the like, which are
//! everywhere.

use place_pack_pt::limits::Limits;
use place_pack_pt::plane::{Point, Zone};
use place_pack_pt::source::Address;

/// A square with its lower left corner at `x`, `y`, as a GeoPackage outline
/// in hex, on the mainland's map.
pub fn outline(x: f64, y: f64, side: f64) -> String {
    let mut bytes = b"GP\0\x01".to_vec();
    bytes.extend(3763u32.to_le_bytes());
    // Several polygons, with one in it.
    bytes.push(1);
    bytes.extend(6u32.to_le_bytes());
    bytes.extend(1u32.to_le_bytes());
    bytes.extend(polygon(&[ring(x, y, side)]));
    hex(&bytes)
}

pub fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02X}")).collect()
}

pub fn ring(x: f64, y: f64, side: f64) -> Vec<[f64; 2]> {
    let (to_x, to_y) = (x + side, y + side);
    vec![[x, y], [to_x, y], [to_x, to_y], [x, to_y], [x, y]]
}

pub fn polygon(rings: &[Vec<[f64; 2]>]) -> Vec<u8> {
    let mut bytes = vec![1];
    bytes.extend(3u32.to_le_bytes());
    bytes.extend((rings.len() as u32).to_le_bytes());
    for ring in rings {
        bytes.extend((ring.len() as u32).to_le_bytes());
        for n in ring.iter().flatten() {
            bytes.extend(n.to_le_bytes());
        }
    }
    bytes
}

pub const ROWS: [(&str, &str, &str, &str, &str, f64); 5] = [
    ("990101", "Olmeda", "Olmeda", "Olmeda", "Distrito Um", 0.0),
    (
        "990102",
        "União das freguesias de Praial e Santa Olaia",
        "Praial e Santa Olaia",
        "Olmeda",
        "Distrito Um",
        2000.0,
    ),
    (
        "9901FA",
        "União das freguesias de Vale Fundo, Pinhal Novo de Cima e Serro",
        "Vale Fundo, Pinhal Novo de Cima e Serro",
        "Olmeda",
        "Distrito Um",
        4000.0,
    ),
    (
        "990201",
        "Vila Alva (São Brás)",
        "Vila Alva (São Brás)",
        "Vila Alva",
        "Distrito Um",
        6000.0,
    ),
    // The same name as another municipality, elsewhere.
    ("980101", "Çarola", "Çarola", "Olmeda", "Ilha Dois", 8000.0),
];

pub fn limits_csv() -> String {
    let line = |row: &(&str, &str, &str, &str, &str, f64)| {
        let (code, name, short, municipality, district, x) = row;
        let outline = outline(*x, 0.0, 1500.0);
        format!("{code},\"{name}\",\"{short}\",{municipality},{district},{outline}\n")
    };
    ROWS.iter().map(line).collect()
}

pub fn limits() -> Limits {
    Limits::read(limits_csv().as_bytes()).expect("limits")
}

pub fn at(x: f64) -> Option<Point> {
    Some(Point {
        zone: Zone::Mainland,
        x: x + 100.0,
        y: 700.0,
    })
}

pub fn address(x: f64, street: &str, house: &str, postcode: u32, locality: &str) -> Address {
    Address {
        street: street.into(),
        house: house.into(),
        unit: String::new(),
        floor: String::new(),
        postcode: Some(postcode),
        locality: locality.into(),
        point: at(x),
    }
}
