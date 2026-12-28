//! The two ways the addresses come, the limits, and one against the other.

mod common;

use common::{address, hex, limits, limits_csv, polygon, ring};
use place_pack_pt::compare::Comparer;
use place_pack_pt::inspire;
use place_pack_pt::limits::{Limits, LimitsError};
use place_pack_pt::plane::{Point, Zone};
use place_pack_pt::source::{read_copy, Address, SourceError};

const HEAD: &str = "id,street,house,unit,floor,postcode,city,lon,lat\n";

fn copy(text: &str) -> Result<Vec<Address>, SourceError> {
    let mut all = Vec::new();
    read_copy(text.as_bytes(), &mut |address| all.push(address))?;
    Ok(all)
}

fn gml(text: &str) -> Result<Vec<Address>, SourceError> {
    let mut all = Vec::new();
    inspire::read(text.as_bytes(), &mut |address| all.push(address))?;
    Ok(all)
}

#[test]
fn the_copy_is_read_by_its_columns() {
    let row =
        "x.1,R FLORES,12,ESQ,2,9900-001,\"OLMEDA, NORTE\",-8.13310833333333,39.6682583333333\n";
    let read = copy(&format!("{HEAD}{row}")).expect("read");
    let [one] = read.as_slice() else {
        panic!("{read:?}");
    };
    assert_eq!(
        (one.street.as_str(), one.house.as_str()),
        ("R FLORES", "12")
    );
    assert_eq!((one.unit.as_str(), one.floor.as_str()), ("ESQ", "2"));
    assert_eq!(
        (one.postcode, one.locality.as_str()),
        (Some(9_900_001), "OLMEDA, NORTE")
    );
    let point = one.point.expect("a point");
    assert!(point.zone == Zone::Mainland && point.x.hypot(point.y) < 0.001);

    for (text, line) in [
        (String::new(), 1),
        ("id,street\n".to_owned(), 1),
        (format!("{HEAD}{row}x,y\n"), 3),
        (format!("{HEAD}a,b,c,d,e,f,g,h,i\n"), 2),
        (format!("{HEAD}\"a,b,c,d,e,f,g,1,2\n"), 2),
    ] {
        let refused = copy(&text).err();
        assert!(
            matches!(refused, Some(SourceError::Line(n, _)) if n == line),
            "{text:?}: {refused:?}"
        );
    }
    let odd = copy(&format!("{HEAD}a,R B,1,,,990-0001,C,0,0\n")).expect("read");
    assert_eq!((odd[0].postcode, odd[0].point), (None, None));
}

fn designator(kind: &str, value: &str) -> String {
    format!(
        "<ad:designator><ad:LocatorDesignator><ad:designator>{value}</ad:designator>\
         <ad:type xlink:href=\"http://inspire.ec.europa.eu/codelist/LocatorDesignatorTypeValue/{kind}\"/>\
         </ad:LocatorDesignator></ad:designator>"
    )
}

fn feature(id: &str, epsg: &str, position: &str, designators: &str, parts: &[&str]) -> String {
    let parts: String = parts
        .iter()
        .map(|part| format!("<ad:component xlink:href=\"#{part}\"/>"))
        .collect();
    format!(
        "<gml:featureMember><ad:Address gml:id=\"{id}\"><ad:position><ad:GeographicPosition>\
         <ad:geometry><gml:Point gml:id=\"p{id}\" srsName=\"{epsg}\"><gml:pos>{position}</gml:pos>\
         </gml:Point></ad:geometry></ad:GeographicPosition></ad:position>\
         <ad:locator><ad:AddressLocator>{designators}</ad:AddressLocator></ad:locator>{parts}\
         </ad:Address></gml:featureMember>\n"
    )
}

fn spelled(element: &str, name: &str) -> String {
    format!(
        "<ad:{element}><gn:GeographicalName><gn:spelling><gn:SpellingOfName><gn:text>{name}</gn:text>\
         </gn:SpellingOfName></gn:spelling></gn:GeographicalName></ad:{element}>"
    )
}

fn collection(features: &str) -> String {
    let street = |id: &str, name: &str| {
        let name = spelled("name", name);
        format!(
            "<gml:featureMember><ad:ThoroughfareName gml:id=\"{id}\"><ad:name>\
             <ad:ThoroughfareNameValue>{name}</ad:ThoroughfareNameValue></ad:name>\
             </ad:ThoroughfareName></gml:featureMember>\n"
        )
    };
    format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<gml:FeatureCollection \
         xmlns:gml=\"http://www.opengis.net/gml/3.2\" xmlns:xlink=\"http://www.w3.org/1999/xlink\" \
         xmlns:ad=\"http://inspire.ec.europa.eu/schemas/ad/4.0\" \
         xmlns:gn=\"http://inspire.ec.europa.eu/schemas/gn/4.0\">\n{features}{}{}\
         <gml:featureMember><ad:PostalDescriptor gml:id=\"c1\">{}<ad:postCode>9900-001</ad:postCode>\
         </ad:PostalDescriptor></gml:featureMember>\n\
         <gml:featureMember><ad:AdminUnitName gml:id=\"m1\">{}<ad:level>4</ad:level>\
         </ad:AdminUnitName></gml:featureMember>\n</gml:FeatureCollection>\n",
        street("s1", "R FLORES &amp; C&#205;A"),
        street("s2", "R MAR"),
        spelled("postName", "OLMEDA"),
        spelled("name", "Olmeda"),
    )
}

const PLANE: &str = "http://www.opengis.net/def/crs/EPSG/0/3763";

fn whole() -> String {
    let first = [
        designator("addressNumber", "12"),
        designator("addressNumberExtension", "A"),
        designator("floorIdentifier", "2"),
        designator("unitIdentifier", "ESQ"),
        designator("staircaseIdentifier", "3"),
    ];
    let first = feature("a1", PLANE, "100 700", &first.concat(), &["s1", "c1", "m1"]);
    let second = designator("addressNumber", "7");
    let second = feature(
        "a2",
        "urn:ogc:def:crs:EPSG::4258",
        "39.66 -8.13",
        &second,
        &["s2", "c1"],
    );
    collection(&(first + &second))
}

#[test]
fn the_offices_files_are_read_by_the_schema() {
    let read = gml(&whole()).expect("read");
    assert_eq!(
        read[0],
        Address {
            street: "R FLORES & CÍA".into(),
            house: "12 A".into(),
            unit: "ESQ".into(),
            floor: "2".into(),
            postcode: Some(9_900_001),
            locality: "OLMEDA".into(),
            point: Some(Point {
                zone: Zone::Mainland,
                x: 100.0,
                y: 700.0
            }),
        }
    );
    // Degrees with the latitude first, and features in any order.
    assert_eq!(
        (read[1].street.as_str(), read[1].house.as_str()),
        ("R MAR", "7")
    );
    assert_eq!(read[1].point, Point::of_degrees(-8.13, 39.66));
    assert_eq!(read.len(), 2);
}

#[test]
fn a_file_that_is_not_as_the_schema_says_is_refused() {
    let good = whole();
    let schema = |text: &str| matches!(gml(text), Err(SourceError::Schema(_)));
    let xml = |text: &str| matches!(gml(text), Err(SourceError::Xml(..)));
    assert!(
        schema(&good.replace("\"#s1\"", "\"#s9\"")),
        "a street it does not have"
    );
    assert!(
        schema(&good.replace("gml:id=\"s2\"", "gml:id=\"s1\"")),
        "two of one id"
    );
    assert!(
        schema(&good.replace("EPSG/0/3763", "EPSG/0/27700")),
        "another map"
    );
    assert!(schema(&good.replace("100 700", "100")), "half a position");
    assert!(schema(
        &good
            .replace("<ad:Address ", "<ad:Adress ")
            .replace("</ad:Address>", "</ad:Adress>")
    ));
    assert!(
        schema(&good.replace("R MAR", &"R".repeat(1001))),
        "too long a text"
    );
    assert!(schema(&"<a>".repeat(100)), "too deep");
    assert!(xml(&good.replace("</ad:postCode>", "")), "not closed");
    assert!(xml(&good[..good.len() - 30]), "cut");
    assert!(
        xml(&good.replace("&amp;", "&other;")),
        "an entity of its own"
    );
    let defined = good.replacen("<gml:F", "<!DOCTYPE x [<!ENTITY a \"b\">]><gml:F", 1);
    assert!(xml(&defined), "a document type");
    // Every place it may be cut: an error, never a panic or half a file.
    let end = good.rfind("</gml:FeatureCollection>").expect("an end");
    for cut in (0..end).filter(|cut| good.is_char_boundary(*cut)) {
        assert!(gml(&good[..cut]).is_err(), "{cut}");
    }
}

#[test]
fn a_point_is_in_the_parish_around_it() {
    let limits = limits();
    let parish = |x: f64, y: f64| {
        let point = Point {
            zone: Zone::Mainland,
            x,
            y,
        };
        limits
            .parish(point)
            .map(|n| limits.parishes[n].name.as_str())
    };
    assert_eq!(parish(10.0, 10.0), Some("Olmeda"));
    assert_eq!(parish(6000.5, 1499.5), Some("Vila Alva (São Brás)"));
    for (x, y) in [
        (-1.0, 10.0),
        (1600.0, 10.0),
        (10.0, 1501.0),
        (1e9, 0.0),
        (f64::NAN, 1.0),
    ] {
        assert_eq!(parish(x, y), None, "{x} {y}");
    }
    let elsewhere = Point {
        zone: Zone::Madeira,
        x: 10.0,
        y: 10.0,
    };
    assert_eq!(limits.parish(elsewhere), None);
    // One with a hole, and another parish in it.
    let header = |bytes: Vec<u8>| {
        let mut all = b"GP\0\x01".to_vec();
        all.extend(3763u32.to_le_bytes());
        all.extend(bytes);
        hex(&all)
    };
    let outer = header(polygon(&[ring(0.0, 0.0, 900.0), ring(300.0, 300.0, 300.0)]));
    let inner = header(polygon(&[ring(300.0, 300.0, 300.0)]));
    let rows = format!("990101,Fora,,M,D,{outer}\n990102,Dentro,,M,D,{inner}\n");
    let limits = Limits::read(rows.as_bytes()).expect("limits");
    let parish = |n: f64| {
        limits.parish(Point {
            zone: Zone::Mainland,
            x: n,
            y: n,
        })
    };
    assert_eq!(
        (parish(100.0), parish(450.0), parish(700.0)),
        (Some(0), Some(1), Some(0))
    );
    assert_eq!(limits.parishes[0].short_name, "Fora");
}

#[test]
fn damaged_limits_are_refused() {
    let good = limits_csv();
    let line = |text: String| matches!(Limits::read(text.as_bytes()), Err(LimitsError::Line(..)));
    let first = good.lines().next().expect("a line").to_owned();
    for code in ["9901", "99AA01", "9901f1", "9901-1"] {
        assert!(line(first.replace("990101", code)), "{code}");
    }
    assert!(line(first.replace("4750", "4751")), "another file");
    assert!(line(first.replacen(",Olmeda,", ",,", 1)));
    assert!(line(format!("{first}00")), "more after it");
    assert!(line(format!("{},x", first)));
    // Every byte of the outline cut, and changed: an error or an outline.
    let (head, outline) = first.rsplit_once(',').expect("an outline");
    for cut in 0..outline.len() {
        assert!(line(format!("{head},{}", &outline[..cut])), "{cut}");
    }
    for at in (0..outline.len()).step_by(2) {
        for value in ["00", "01", "7F", "FF"] {
            let mut damaged = outline.to_owned();
            damaged.replace_range(at..at + 2, value);
            if let Ok(limits) = Limits::read(format!("{head},{damaged}").as_bytes()) {
                let _ = limits.parish(Point {
                    zone: Zone::Mainland,
                    x: 5.0,
                    y: 5.0,
                });
            }
        }
    }
    let twice = format!("{first}\n{first}\n");
    assert!(matches!(
        Limits::read(twice.as_bytes()),
        Err(LimitsError::Twice(_))
    ));
    assert!(matches!(Limits::read(&b""[..]), Err(LimitsError::Empty)));
}

#[test]
fn two_sources_are_compared_field_by_field() {
    let base: Vec<Address> = (0..10)
        .map(|n| {
            let mut one = address(
                f64::from(n) * 20.0,
                "R FLORES",
                &n.to_string(),
                9_900_001,
                "OLMEDA",
            );
            one.floor = "2".into();
            one
        })
        .collect();
    let compared = |second: &[Address]| {
        let mut comparer = Comparer::default();
        base.iter().for_each(|a| comparer.add(false, a));
        second.iter().rev().for_each(|a| comparer.add(true, a));
        comparer.compare(20).expect("counted")
    };
    let same = compared(&base);
    assert!(same.is_same() && same.same == 10, "{same:?}");

    // Rounded a little, it is still the same place.
    let mut second = base.clone();
    for address in &mut second {
        if let Some(point) = &mut address.point {
            point.x += 0.3;
        }
    }
    assert!(compared(&second).is_same());

    second[0].street = "R FLOR".into();
    second[1].postcode = Some(9_900_002);
    second[1].floor.clear();
    if let Some(point) = &mut second[2].point {
        point.y += 50.0;
    }
    second[3].point = None;
    second[4] = address(900.0, "R MAR", "1", 9_900_001, "OLMEDA");
    second.push(address(950.0, "R MAR", "1", 9_990_001, "OUTRA"));
    let result = compared(&second);
    assert!(!result.is_same());
    assert_eq!((result.first, result.second), (10, 11));
    assert_eq!((result.same, result.changed, result.moved), (5, 2, 2));
    // Street, house, unit, floor, postcode, locality.
    assert_eq!(result.changed_fields, [1, 0, 0, 1, 1, 0]);
    assert_eq!((result.only_first, result.only_second), (1, 1));
    assert_eq!(result.second_elsewhere, 1);
    assert_eq!(result.examples.len(), 3);
    // What may name a person is counted and never written out.
    let mut private = base.clone();
    private[0].street = "HERDEIROS LIMA".into();
    private[1].house = "CASA LIMA".into();
    private[2] = address(900.0, "CASAL LIMA", "1", 9_900_001, "OLMEDA");
    let result = compared(&private);
    assert_eq!(result.changed_fields[..2], [1, 1]);
    assert_eq!(result.examples.len(), 3);
    assert!(!result.examples.concat().contains("LIMA"), "{result:?}");

    // Nor in a unit, a floor, or after a number.
    let mut private = base.clone();
    private[0].house = "12 CASA MARIA LIMA".into();
    private[1].unit = "HERDEIROS DE JOSE LIMA".into();
    private[2].floor = "VIVENDA LIMA".into();
    let result = compared(&private);
    assert_eq!(result.changed_fields[1..4], [1, 1, 1]);
    assert!(!result.examples.concat().contains("LIMA"), "{result:?}");
    // What says which door it is, is written out.
    let mut plain = base.clone();
    plain[0].house = "12-A".into();
    plain[1].unit = "ESQ FTE".into();
    plain[2].floor = "R/C".into();
    let said = compared(&plain).examples.concat();
    for text in ["12-A", "ESQ FTE", "R/C"] {
        assert!(said.contains(text), "{text}: {said}");
    }

    // Two initials may be somebody's.
    let mut initials = base.clone();
    initials[1].unit = "J M".into();
    assert!(!compared(&initials).examples.concat().contains("J M"));

    let result = compared(&second);
    assert!(result.examples[0].contains("street \"R FLORES\" is \"R FLOR\""));
}

/// Both sources of the same addresses make the same pack.
#[test]
fn the_offices_file_and_the_copy_compare() {
    let office = gml(&whole()).expect("read");
    let mut comparer = Comparer::default();
    let row = "x.2,R MAR,7,,,9900-001,OLMEDA,-8.13,39.66\n";
    for address in copy(&format!("{HEAD}{row}")).expect("read") {
        comparer.add(false, &address);
    }
    office.iter().for_each(|a| comparer.add(true, a));
    let result = comparer.compare(0).expect("counted");
    assert_eq!((result.same, result.only_second), (1, 1));
}
