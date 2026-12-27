//! What is particular to Great Britain and not said by the source.

/// The source, in a few words, beside every list.
pub const CREDIT: &str = "Ordnance Survey";
pub const LICENCE: &str = "Open Government Licence v3.0";
/// OS Open Names covers Great Britain, and a member may well be asked for
/// an address in the rest of these islands.
pub const LEFT_OUT: &str = "Northern Ireland\nIsle of Man\nChannel Islands";

/// The three statements the source's licence.txt asks for, for a year.
pub fn notice(year: &str) -> String {
    format!(
        "Contains OS data © Crown copyright and database rights {year}.\n\
         Contains Royal Mail data © Royal Mail copyright and database right {year}.\n\
         Contains National Statistics data © Crown copyright and database right {year}."
    )
}

/// The metropolitan counties and their boroughs. The counties have no
/// council since 1986, so the source leaves them out, but people still say
/// "Greater Manchester".
const METROPOLITAN: [(&str, &[&str]); 6] = [
    (
        "Greater Manchester",
        &[
            "Bolton",
            "Bury",
            "Manchester",
            "Oldham",
            "Rochdale",
            "Salford",
            "Stockport",
            "Tameside",
            "Trafford",
            "Wigan",
        ],
    ),
    (
        "Merseyside",
        &["Knowsley", "Liverpool", "Sefton", "St. Helens", "Wirral"],
    ),
    (
        "South Yorkshire",
        &["Barnsley", "Doncaster", "Rotherham", "Sheffield"],
    ),
    (
        "Tyne and Wear",
        &[
            "Gateshead",
            "Newcastle upon Tyne",
            "North Tyneside",
            "South Tyneside",
            "Sunderland",
        ],
    ),
    (
        "West Midlands",
        &[
            "Birmingham",
            "City of Wolverhampton",
            "Coventry",
            "Dudley",
            "Sandwell",
            "Solihull",
            "Walsall",
        ],
    ),
    (
        "West Yorkshire",
        &["Bradford", "Calderdale", "Kirklees", "Leeds", "Wakefield"],
    ),
];

/// The metropolitan county a borough is in.
pub fn metropolitan_county(borough: &str) -> Option<&'static str> {
    METROPOLITAN
        .iter()
        .find(|(_, boroughs)| boroughs.contains(&borough))
        .map(|(county, _)| *county)
}

/// A council's name as its town's is written: "City of Derby", "Glasgow
/// City" and "The City of Brighton and Hove" are towns in all but name.
/// Folded, to compare.
pub fn plain(name: &str) -> String {
    let name = place_pack::fold(name);
    let name = [
        "city and county of the city of ",
        "the city of ",
        "city of ",
    ]
    .iter()
    .find_map(|start| name.strip_prefix(start))
    .unwrap_or(&name);
    name.strip_suffix(" city").unwrap_or(name).to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn councils_are_named_as_their_towns() {
        for (council, town) in [
            ("City and County of the City of London", "City of London"),
            ("City of Wolverhampton", "Wolverhampton"),
            ("Glasgow City", "Glasgow"),
            ("St. Helens", "St Helens"),
        ] {
            assert_eq!(plain(council), plain(town));
        }
        assert_ne!(plain("Trafford"), plain("Stretford"));
    }

    #[test]
    fn every_metropolitan_borough_has_its_county() {
        assert_eq!(
            METROPOLITAN.iter().map(|(_, own)| own.len()).sum::<usize>(),
            36
        );
        assert_eq!(metropolitan_county("Stockport"), Some("Greater Manchester"));
        assert_eq!(metropolitan_county("Shropshire"), None);
    }
}
