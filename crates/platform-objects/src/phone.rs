//! Phone numbers: checked against their country's numbering plan with
//! libphonenumber's data, which is built into the app, so the check works
//! offline on a device; stored in international format
//! (`+351 912 345 678`).
//!
//! A number typed without its `+` country code is read as the workspace's
//! country: the country of the workspace's time zone (ADR 0045 E2), so a
//! workspace in `Europe/Lisbon` reads `912 345 678` as Portuguese. A time
//! zone of no single country, such as UTC, gives none, and a number then
//! needs its `+` code.

use phonenumber::{country, Mode, PhoneNumber};

/// What is wrong with a phone number.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PhoneProblem {
    /// Not a number of its country's numbering plan.
    Invalid,
    /// No `+` country code, and the workspace has no country to read it in.
    CountryCodeNeeded,
}

/// The most characters a typed phone number may have, extension and
/// spacing included: the limit numbers had before the country check, so the
/// parser never reads more than a person would type.
pub const MAX_TYPED: usize = 40;

/// `text` as a phone number in international format, reading a number
/// without a `+` country code in `country` (an ISO 3166-1 alpha-2 code).
pub fn international(text: &str, country: Option<&str>) -> Result<String, PhoneProblem> {
    let text = text.trim();
    if text.chars().count() > MAX_TYPED {
        return Err(PhoneProblem::Invalid);
    }
    let region = country.and_then(|code| code.parse::<country::Id>().ok());
    let coded = text.starts_with('+') || text.starts_with("00");
    if region.is_none() && !coded {
        return Err(PhoneProblem::CountryCodeNeeded);
    }
    let number = parse(text, region).ok_or(PhoneProblem::Invalid)?;
    if !phonenumber::is_valid(&number) {
        return Err(PhoneProblem::Invalid);
    }
    Ok(number.format().mode(Mode::International).to_string())
}

fn parse(text: &str, region: Option<country::Id>) -> Option<PhoneNumber> {
    // `00` is the international prefix in most of the world, so it is read
    // as one where the workspace has no country to say otherwise.
    match text.strip_prefix("00") {
        Some(rest) if region.is_none() => phonenumber::parse(None, format!("+{rest}")).ok(),
        _ => phonenumber::parse(region, text).ok(),
    }
}

/// What kind of line a valid number is, as its country's numbering plan
/// tells it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PhoneKind {
    Mobile,
    /// A fixed line.
    Landline,
    /// Anything else: a number the plan cannot place as either (in some
    /// countries, such as the United States, fixed and mobile numbers share
    /// their ranges), toll-free, premium-rate, shared-cost, VoIP, pager and
    /// other service numbers.
    Other,
}

impl PhoneKind {
    /// The kind's stable name: `mobile`, `landline` or `other`.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Mobile => "mobile",
            Self::Landline => "landline",
            Self::Other => "other",
        }
    }
}

/// A valid number in international format, with its kind and the
/// country (ISO 3166-1 alpha-2) its numbering plan belongs to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PhoneDetails {
    pub international: String,
    pub kind: PhoneKind,
    /// `None` for the few codes of no single country, such as `+800`.
    pub country: Option<String>,
}

/// [`international`] with the number's kind and country: read the same way
/// and refused for the same reasons.
pub fn details(text: &str, country: Option<&str>) -> Result<PhoneDetails, PhoneProblem> {
    let international = international(text, country)?;
    // The international form always carries its `+` code.
    let number = parse(&international, None).ok_or(PhoneProblem::Invalid)?;
    let kind = match number.number_type(&phonenumber::metadata::DATABASE) {
        phonenumber::Type::Mobile => PhoneKind::Mobile,
        phonenumber::Type::FixedLine => PhoneKind::Landline,
        _ => PhoneKind::Other,
    };
    let country = number.country().id().map(|id| id.as_ref().to_owned());
    Ok(PhoneDetails {
        international,
        kind,
        country,
    })
}

/// The country of an IANA time zone, for the zones `zone.tab` lists.
pub fn country_of_zone(zone: &str) -> Option<&'static str> {
    ZONE_COUNTRIES
        .binary_search_by(|(name, _)| name.cmp(&zone))
        .ok()
        .and_then(|index| ZONE_COUNTRIES.get(index))
        .map(|(_, country)| *country)
}

/// Each time zone of the tz database's `zone.tab` (public domain), and each
/// older name its `backward` links give one of them (`Asia/Calcutta`,
/// `Europe/Kiev`, `US/Eastern`), with the country it is in, sorted by zone.
static ZONE_COUNTRIES: [(&str, &str); 542] = [
    ("Africa/Abidjan", "CI"),
    ("Africa/Accra", "GH"),
    ("Africa/Addis_Ababa", "ET"),
    ("Africa/Algiers", "DZ"),
    ("Africa/Asmara", "ER"),
    ("Africa/Asmera", "ER"),
    ("Africa/Bamako", "ML"),
    ("Africa/Bangui", "CF"),
    ("Africa/Banjul", "GM"),
    ("Africa/Bissau", "GW"),
    ("Africa/Blantyre", "MW"),
    ("Africa/Brazzaville", "CG"),
    ("Africa/Bujumbura", "BI"),
    ("Africa/Cairo", "EG"),
    ("Africa/Casablanca", "MA"),
    ("Africa/Ceuta", "ES"),
    ("Africa/Conakry", "GN"),
    ("Africa/Dakar", "SN"),
    ("Africa/Dar_es_Salaam", "TZ"),
    ("Africa/Djibouti", "DJ"),
    ("Africa/Douala", "CM"),
    ("Africa/El_Aaiun", "EH"),
    ("Africa/Freetown", "SL"),
    ("Africa/Gaborone", "BW"),
    ("Africa/Harare", "ZW"),
    ("Africa/Johannesburg", "ZA"),
    ("Africa/Juba", "SS"),
    ("Africa/Kampala", "UG"),
    ("Africa/Khartoum", "SD"),
    ("Africa/Kigali", "RW"),
    ("Africa/Kinshasa", "CD"),
    ("Africa/Lagos", "NG"),
    ("Africa/Libreville", "GA"),
    ("Africa/Lome", "TG"),
    ("Africa/Luanda", "AO"),
    ("Africa/Lubumbashi", "CD"),
    ("Africa/Lusaka", "ZM"),
    ("Africa/Malabo", "GQ"),
    ("Africa/Maputo", "MZ"),
    ("Africa/Maseru", "LS"),
    ("Africa/Mbabane", "SZ"),
    ("Africa/Mogadishu", "SO"),
    ("Africa/Monrovia", "LR"),
    ("Africa/Nairobi", "KE"),
    ("Africa/Ndjamena", "TD"),
    ("Africa/Niamey", "NE"),
    ("Africa/Nouakchott", "MR"),
    ("Africa/Ouagadougou", "BF"),
    ("Africa/Porto-Novo", "BJ"),
    ("Africa/Sao_Tome", "ST"),
    ("Africa/Timbuktu", "ML"),
    ("Africa/Tripoli", "LY"),
    ("Africa/Tunis", "TN"),
    ("Africa/Windhoek", "NA"),
    ("America/Adak", "US"),
    ("America/Anchorage", "US"),
    ("America/Anguilla", "AI"),
    ("America/Antigua", "AG"),
    ("America/Araguaina", "BR"),
    ("America/Argentina/Buenos_Aires", "AR"),
    ("America/Argentina/Catamarca", "AR"),
    ("America/Argentina/ComodRivadavia", "AR"),
    ("America/Argentina/Cordoba", "AR"),
    ("America/Argentina/Jujuy", "AR"),
    ("America/Argentina/La_Rioja", "AR"),
    ("America/Argentina/Mendoza", "AR"),
    ("America/Argentina/Rio_Gallegos", "AR"),
    ("America/Argentina/Salta", "AR"),
    ("America/Argentina/San_Juan", "AR"),
    ("America/Argentina/San_Luis", "AR"),
    ("America/Argentina/Tucuman", "AR"),
    ("America/Argentina/Ushuaia", "AR"),
    ("America/Aruba", "AW"),
    ("America/Asuncion", "PY"),
    ("America/Atikokan", "CA"),
    ("America/Atka", "US"),
    ("America/Bahia", "BR"),
    ("America/Bahia_Banderas", "MX"),
    ("America/Barbados", "BB"),
    ("America/Belem", "BR"),
    ("America/Belize", "BZ"),
    ("America/Blanc-Sablon", "CA"),
    ("America/Boa_Vista", "BR"),
    ("America/Bogota", "CO"),
    ("America/Boise", "US"),
    ("America/Buenos_Aires", "AR"),
    ("America/Cambridge_Bay", "CA"),
    ("America/Campo_Grande", "BR"),
    ("America/Cancun", "MX"),
    ("America/Caracas", "VE"),
    ("America/Catamarca", "AR"),
    ("America/Cayenne", "GF"),
    ("America/Cayman", "KY"),
    ("America/Chicago", "US"),
    ("America/Chihuahua", "MX"),
    ("America/Ciudad_Juarez", "MX"),
    ("America/Coral_Harbour", "CA"),
    ("America/Cordoba", "AR"),
    ("America/Costa_Rica", "CR"),
    ("America/Coyhaique", "CL"),
    ("America/Creston", "CA"),
    ("America/Cuiaba", "BR"),
    ("America/Curacao", "CW"),
    ("America/Danmarkshavn", "GL"),
    ("America/Dawson", "CA"),
    ("America/Dawson_Creek", "CA"),
    ("America/Denver", "US"),
    ("America/Detroit", "US"),
    ("America/Dominica", "DM"),
    ("America/Edmonton", "CA"),
    ("America/Eirunepe", "BR"),
    ("America/El_Salvador", "SV"),
    ("America/Ensenada", "MX"),
    ("America/Fort_Nelson", "CA"),
    ("America/Fort_Wayne", "US"),
    ("America/Fortaleza", "BR"),
    ("America/Glace_Bay", "CA"),
    ("America/Godthab", "GL"),
    ("America/Goose_Bay", "CA"),
    ("America/Grand_Turk", "TC"),
    ("America/Grenada", "GD"),
    ("America/Guadeloupe", "GP"),
    ("America/Guatemala", "GT"),
    ("America/Guayaquil", "EC"),
    ("America/Guyana", "GY"),
    ("America/Halifax", "CA"),
    ("America/Havana", "CU"),
    ("America/Hermosillo", "MX"),
    ("America/Indiana/Indianapolis", "US"),
    ("America/Indiana/Knox", "US"),
    ("America/Indiana/Marengo", "US"),
    ("America/Indiana/Petersburg", "US"),
    ("America/Indiana/Tell_City", "US"),
    ("America/Indiana/Vevay", "US"),
    ("America/Indiana/Vincennes", "US"),
    ("America/Indiana/Winamac", "US"),
    ("America/Indianapolis", "US"),
    ("America/Inuvik", "CA"),
    ("America/Iqaluit", "CA"),
    ("America/Jamaica", "JM"),
    ("America/Jujuy", "AR"),
    ("America/Juneau", "US"),
    ("America/Kentucky/Louisville", "US"),
    ("America/Kentucky/Monticello", "US"),
    ("America/Knox_IN", "US"),
    ("America/Kralendijk", "BQ"),
    ("America/La_Paz", "BO"),
    ("America/Lima", "PE"),
    ("America/Los_Angeles", "US"),
    ("America/Louisville", "US"),
    ("America/Lower_Princes", "SX"),
    ("America/Maceio", "BR"),
    ("America/Managua", "NI"),
    ("America/Manaus", "BR"),
    ("America/Marigot", "MF"),
    ("America/Martinique", "MQ"),
    ("America/Matamoros", "MX"),
    ("America/Mazatlan", "MX"),
    ("America/Mendoza", "AR"),
    ("America/Menominee", "US"),
    ("America/Merida", "MX"),
    ("America/Metlakatla", "US"),
    ("America/Mexico_City", "MX"),
    ("America/Miquelon", "PM"),
    ("America/Moncton", "CA"),
    ("America/Monterrey", "MX"),
    ("America/Montevideo", "UY"),
    ("America/Montreal", "CA"),
    ("America/Montserrat", "MS"),
    ("America/Nassau", "BS"),
    ("America/New_York", "US"),
    ("America/Nipigon", "CA"),
    ("America/Nome", "US"),
    ("America/Noronha", "BR"),
    ("America/North_Dakota/Beulah", "US"),
    ("America/North_Dakota/Center", "US"),
    ("America/North_Dakota/New_Salem", "US"),
    ("America/Nuuk", "GL"),
    ("America/Ojinaga", "MX"),
    ("America/Panama", "PA"),
    ("America/Pangnirtung", "CA"),
    ("America/Paramaribo", "SR"),
    ("America/Phoenix", "US"),
    ("America/Port-au-Prince", "HT"),
    ("America/Port_of_Spain", "TT"),
    ("America/Porto_Acre", "BR"),
    ("America/Porto_Velho", "BR"),
    ("America/Puerto_Rico", "PR"),
    ("America/Punta_Arenas", "CL"),
    ("America/Rainy_River", "CA"),
    ("America/Rankin_Inlet", "CA"),
    ("America/Recife", "BR"),
    ("America/Regina", "CA"),
    ("America/Resolute", "CA"),
    ("America/Rio_Branco", "BR"),
    ("America/Rosario", "AR"),
    ("America/Santa_Isabel", "MX"),
    ("America/Santarem", "BR"),
    ("America/Santiago", "CL"),
    ("America/Santo_Domingo", "DO"),
    ("America/Sao_Paulo", "BR"),
    ("America/Scoresbysund", "GL"),
    ("America/Shiprock", "US"),
    ("America/Sitka", "US"),
    ("America/St_Barthelemy", "BL"),
    ("America/St_Johns", "CA"),
    ("America/St_Kitts", "KN"),
    ("America/St_Lucia", "LC"),
    ("America/St_Thomas", "VI"),
    ("America/St_Vincent", "VC"),
    ("America/Swift_Current", "CA"),
    ("America/Tegucigalpa", "HN"),
    ("America/Thule", "GL"),
    ("America/Thunder_Bay", "CA"),
    ("America/Tijuana", "MX"),
    ("America/Toronto", "CA"),
    ("America/Tortola", "VG"),
    ("America/Vancouver", "CA"),
    ("America/Virgin", "VI"),
    ("America/Whitehorse", "CA"),
    ("America/Winnipeg", "CA"),
    ("America/Yakutat", "US"),
    ("America/Yellowknife", "CA"),
    ("Antarctica/Casey", "AQ"),
    ("Antarctica/Davis", "AQ"),
    ("Antarctica/DumontDUrville", "AQ"),
    ("Antarctica/Macquarie", "AU"),
    ("Antarctica/Mawson", "AQ"),
    ("Antarctica/McMurdo", "AQ"),
    ("Antarctica/Palmer", "AQ"),
    ("Antarctica/Rothera", "AQ"),
    ("Antarctica/South_Pole", "AQ"),
    ("Antarctica/Syowa", "AQ"),
    ("Antarctica/Troll", "AQ"),
    ("Antarctica/Vostok", "AQ"),
    ("Arctic/Longyearbyen", "SJ"),
    ("Asia/Aden", "YE"),
    ("Asia/Almaty", "KZ"),
    ("Asia/Amman", "JO"),
    ("Asia/Anadyr", "RU"),
    ("Asia/Aqtau", "KZ"),
    ("Asia/Aqtobe", "KZ"),
    ("Asia/Ashgabat", "TM"),
    ("Asia/Ashkhabad", "TM"),
    ("Asia/Atyrau", "KZ"),
    ("Asia/Baghdad", "IQ"),
    ("Asia/Bahrain", "BH"),
    ("Asia/Baku", "AZ"),
    ("Asia/Bangkok", "TH"),
    ("Asia/Barnaul", "RU"),
    ("Asia/Beirut", "LB"),
    ("Asia/Bishkek", "KG"),
    ("Asia/Brunei", "BN"),
    ("Asia/Calcutta", "IN"),
    ("Asia/Chita", "RU"),
    ("Asia/Choibalsan", "MN"),
    ("Asia/Chongqing", "CN"),
    ("Asia/Chungking", "CN"),
    ("Asia/Colombo", "LK"),
    ("Asia/Dacca", "BD"),
    ("Asia/Damascus", "SY"),
    ("Asia/Dhaka", "BD"),
    ("Asia/Dili", "TL"),
    ("Asia/Dubai", "AE"),
    ("Asia/Dushanbe", "TJ"),
    ("Asia/Famagusta", "CY"),
    ("Asia/Gaza", "PS"),
    ("Asia/Harbin", "CN"),
    ("Asia/Hebron", "PS"),
    ("Asia/Ho_Chi_Minh", "VN"),
    ("Asia/Hong_Kong", "HK"),
    ("Asia/Hovd", "MN"),
    ("Asia/Irkutsk", "RU"),
    ("Asia/Istanbul", "TR"),
    ("Asia/Jakarta", "ID"),
    ("Asia/Jayapura", "ID"),
    ("Asia/Jerusalem", "IL"),
    ("Asia/Kabul", "AF"),
    ("Asia/Kamchatka", "RU"),
    ("Asia/Karachi", "PK"),
    ("Asia/Kashgar", "CN"),
    ("Asia/Kathmandu", "NP"),
    ("Asia/Katmandu", "NP"),
    ("Asia/Khandyga", "RU"),
    ("Asia/Kolkata", "IN"),
    ("Asia/Krasnoyarsk", "RU"),
    ("Asia/Kuala_Lumpur", "MY"),
    ("Asia/Kuching", "MY"),
    ("Asia/Kuwait", "KW"),
    ("Asia/Macao", "MO"),
    ("Asia/Macau", "MO"),
    ("Asia/Magadan", "RU"),
    ("Asia/Makassar", "ID"),
    ("Asia/Manila", "PH"),
    ("Asia/Muscat", "OM"),
    ("Asia/Nicosia", "CY"),
    ("Asia/Novokuznetsk", "RU"),
    ("Asia/Novosibirsk", "RU"),
    ("Asia/Omsk", "RU"),
    ("Asia/Oral", "KZ"),
    ("Asia/Phnom_Penh", "KH"),
    ("Asia/Pontianak", "ID"),
    ("Asia/Pyongyang", "KP"),
    ("Asia/Qatar", "QA"),
    ("Asia/Qostanay", "KZ"),
    ("Asia/Qyzylorda", "KZ"),
    ("Asia/Rangoon", "MM"),
    ("Asia/Riyadh", "SA"),
    ("Asia/Saigon", "VN"),
    ("Asia/Sakhalin", "RU"),
    ("Asia/Samarkand", "UZ"),
    ("Asia/Seoul", "KR"),
    ("Asia/Shanghai", "CN"),
    ("Asia/Singapore", "SG"),
    ("Asia/Srednekolymsk", "RU"),
    ("Asia/Taipei", "TW"),
    ("Asia/Tashkent", "UZ"),
    ("Asia/Tbilisi", "GE"),
    ("Asia/Tehran", "IR"),
    ("Asia/Tel_Aviv", "IL"),
    ("Asia/Thimbu", "BT"),
    ("Asia/Thimphu", "BT"),
    ("Asia/Tokyo", "JP"),
    ("Asia/Tomsk", "RU"),
    ("Asia/Ujung_Pandang", "ID"),
    ("Asia/Ulaanbaatar", "MN"),
    ("Asia/Ulan_Bator", "MN"),
    ("Asia/Urumqi", "CN"),
    ("Asia/Ust-Nera", "RU"),
    ("Asia/Vientiane", "LA"),
    ("Asia/Vladivostok", "RU"),
    ("Asia/Yakutsk", "RU"),
    ("Asia/Yangon", "MM"),
    ("Asia/Yekaterinburg", "RU"),
    ("Asia/Yerevan", "AM"),
    ("Atlantic/Azores", "PT"),
    ("Atlantic/Bermuda", "BM"),
    ("Atlantic/Canary", "ES"),
    ("Atlantic/Cape_Verde", "CV"),
    ("Atlantic/Faeroe", "FO"),
    ("Atlantic/Faroe", "FO"),
    ("Atlantic/Jan_Mayen", "NO"),
    ("Atlantic/Madeira", "PT"),
    ("Atlantic/Reykjavik", "IS"),
    ("Atlantic/South_Georgia", "GS"),
    ("Atlantic/St_Helena", "SH"),
    ("Atlantic/Stanley", "FK"),
    ("Australia/ACT", "AU"),
    ("Australia/Adelaide", "AU"),
    ("Australia/Brisbane", "AU"),
    ("Australia/Broken_Hill", "AU"),
    ("Australia/Canberra", "AU"),
    ("Australia/Currie", "AU"),
    ("Australia/Darwin", "AU"),
    ("Australia/Eucla", "AU"),
    ("Australia/Hobart", "AU"),
    ("Australia/LHI", "AU"),
    ("Australia/Lindeman", "AU"),
    ("Australia/Lord_Howe", "AU"),
    ("Australia/Melbourne", "AU"),
    ("Australia/NSW", "AU"),
    ("Australia/North", "AU"),
    ("Australia/Perth", "AU"),
    ("Australia/Queensland", "AU"),
    ("Australia/South", "AU"),
    ("Australia/Sydney", "AU"),
    ("Australia/Tasmania", "AU"),
    ("Australia/Victoria", "AU"),
    ("Australia/West", "AU"),
    ("Australia/Yancowinna", "AU"),
    ("Brazil/Acre", "BR"),
    ("Brazil/DeNoronha", "BR"),
    ("Brazil/East", "BR"),
    ("Brazil/West", "BR"),
    ("Canada/Atlantic", "CA"),
    ("Canada/Central", "CA"),
    ("Canada/Eastern", "CA"),
    ("Canada/Mountain", "CA"),
    ("Canada/Newfoundland", "CA"),
    ("Canada/Pacific", "CA"),
    ("Canada/Saskatchewan", "CA"),
    ("Canada/Yukon", "CA"),
    ("Chile/Continental", "CL"),
    ("Chile/EasterIsland", "CL"),
    ("Cuba", "CU"),
    ("Egypt", "EG"),
    ("Eire", "IE"),
    ("Europe/Amsterdam", "NL"),
    ("Europe/Andorra", "AD"),
    ("Europe/Astrakhan", "RU"),
    ("Europe/Athens", "GR"),
    ("Europe/Belfast", "GB"),
    ("Europe/Belgrade", "RS"),
    ("Europe/Berlin", "DE"),
    ("Europe/Bratislava", "SK"),
    ("Europe/Brussels", "BE"),
    ("Europe/Bucharest", "RO"),
    ("Europe/Budapest", "HU"),
    ("Europe/Busingen", "DE"),
    ("Europe/Chisinau", "MD"),
    ("Europe/Copenhagen", "DK"),
    ("Europe/Dublin", "IE"),
    ("Europe/Gibraltar", "GI"),
    ("Europe/Guernsey", "GG"),
    ("Europe/Helsinki", "FI"),
    ("Europe/Isle_of_Man", "IM"),
    ("Europe/Istanbul", "TR"),
    ("Europe/Jersey", "JE"),
    ("Europe/Kaliningrad", "RU"),
    ("Europe/Kiev", "UA"),
    ("Europe/Kirov", "RU"),
    ("Europe/Kyiv", "UA"),
    ("Europe/Lisbon", "PT"),
    ("Europe/Ljubljana", "SI"),
    ("Europe/London", "GB"),
    ("Europe/Luxembourg", "LU"),
    ("Europe/Madrid", "ES"),
    ("Europe/Malta", "MT"),
    ("Europe/Mariehamn", "AX"),
    ("Europe/Minsk", "BY"),
    ("Europe/Monaco", "MC"),
    ("Europe/Moscow", "RU"),
    ("Europe/Nicosia", "CY"),
    ("Europe/Oslo", "NO"),
    ("Europe/Paris", "FR"),
    ("Europe/Podgorica", "ME"),
    ("Europe/Prague", "CZ"),
    ("Europe/Riga", "LV"),
    ("Europe/Rome", "IT"),
    ("Europe/Samara", "RU"),
    ("Europe/San_Marino", "SM"),
    ("Europe/Sarajevo", "BA"),
    ("Europe/Saratov", "RU"),
    ("Europe/Simferopol", "UA"),
    ("Europe/Skopje", "MK"),
    ("Europe/Sofia", "BG"),
    ("Europe/Stockholm", "SE"),
    ("Europe/Tallinn", "EE"),
    ("Europe/Tirane", "AL"),
    ("Europe/Tiraspol", "MD"),
    ("Europe/Ulyanovsk", "RU"),
    ("Europe/Uzhgorod", "UA"),
    ("Europe/Vaduz", "LI"),
    ("Europe/Vatican", "VA"),
    ("Europe/Vienna", "AT"),
    ("Europe/Vilnius", "LT"),
    ("Europe/Volgograd", "RU"),
    ("Europe/Warsaw", "PL"),
    ("Europe/Zagreb", "HR"),
    ("Europe/Zaporozhye", "UA"),
    ("Europe/Zurich", "CH"),
    ("GB", "GB"),
    ("GB-Eire", "GB"),
    ("Hongkong", "HK"),
    ("Iceland", "IS"),
    ("Indian/Antananarivo", "MG"),
    ("Indian/Chagos", "IO"),
    ("Indian/Christmas", "CX"),
    ("Indian/Cocos", "CC"),
    ("Indian/Comoro", "KM"),
    ("Indian/Kerguelen", "TF"),
    ("Indian/Mahe", "SC"),
    ("Indian/Maldives", "MV"),
    ("Indian/Mauritius", "MU"),
    ("Indian/Mayotte", "YT"),
    ("Indian/Reunion", "RE"),
    ("Iran", "IR"),
    ("Israel", "IL"),
    ("Jamaica", "JM"),
    ("Japan", "JP"),
    ("Kwajalein", "MH"),
    ("Libya", "LY"),
    ("Mexico/BajaNorte", "MX"),
    ("Mexico/BajaSur", "MX"),
    ("Mexico/General", "MX"),
    ("NZ", "NZ"),
    ("NZ-CHAT", "NZ"),
    ("Navajo", "US"),
    ("PRC", "CN"),
    ("Pacific/Apia", "WS"),
    ("Pacific/Auckland", "NZ"),
    ("Pacific/Bougainville", "PG"),
    ("Pacific/Chatham", "NZ"),
    ("Pacific/Chuuk", "FM"),
    ("Pacific/Easter", "CL"),
    ("Pacific/Efate", "VU"),
    ("Pacific/Enderbury", "KI"),
    ("Pacific/Fakaofo", "TK"),
    ("Pacific/Fiji", "FJ"),
    ("Pacific/Funafuti", "TV"),
    ("Pacific/Galapagos", "EC"),
    ("Pacific/Gambier", "PF"),
    ("Pacific/Guadalcanal", "SB"),
    ("Pacific/Guam", "GU"),
    ("Pacific/Honolulu", "US"),
    ("Pacific/Johnston", "US"),
    ("Pacific/Kanton", "KI"),
    ("Pacific/Kiritimati", "KI"),
    ("Pacific/Kosrae", "FM"),
    ("Pacific/Kwajalein", "MH"),
    ("Pacific/Majuro", "MH"),
    ("Pacific/Marquesas", "PF"),
    ("Pacific/Midway", "UM"),
    ("Pacific/Nauru", "NR"),
    ("Pacific/Niue", "NU"),
    ("Pacific/Norfolk", "NF"),
    ("Pacific/Noumea", "NC"),
    ("Pacific/Pago_Pago", "AS"),
    ("Pacific/Palau", "PW"),
    ("Pacific/Pitcairn", "PN"),
    ("Pacific/Pohnpei", "FM"),
    ("Pacific/Ponape", "FM"),
    ("Pacific/Port_Moresby", "PG"),
    ("Pacific/Rarotonga", "CK"),
    ("Pacific/Saipan", "MP"),
    ("Pacific/Samoa", "AS"),
    ("Pacific/Tahiti", "PF"),
    ("Pacific/Tarawa", "KI"),
    ("Pacific/Tongatapu", "TO"),
    ("Pacific/Truk", "FM"),
    ("Pacific/Wake", "UM"),
    ("Pacific/Wallis", "WF"),
    ("Pacific/Yap", "FM"),
    ("Poland", "PL"),
    ("Portugal", "PT"),
    ("ROC", "TW"),
    ("ROK", "KR"),
    ("Singapore", "SG"),
    ("Turkey", "TR"),
    ("US/Alaska", "US"),
    ("US/Aleutian", "US"),
    ("US/Arizona", "US"),
    ("US/Central", "US"),
    ("US/East-Indiana", "US"),
    ("US/Eastern", "US"),
    ("US/Hawaii", "US"),
    ("US/Indiana-Starke", "US"),
    ("US/Michigan", "US"),
    ("US/Mountain", "US"),
    ("US/Pacific", "US"),
    ("US/Samoa", "AS"),
    ("W-SU", "RU"),
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn long_or_odd_text_is_refused_before_it_is_parsed() {
        // A number padded past what anyone types is refused unread.
        let padded = format!("+351{}912 345 678", " ".repeat(30));
        assert_eq!(
            international(&padded, Some("PT")),
            Err(PhoneProblem::Invalid)
        );
        for text in ["+", "00", "+++", "+351", "ext. 12"] {
            assert_eq!(
                international(text, Some("PT")),
                Err(PhoneProblem::Invalid),
                "{text}"
            );
        }
        // Odd characters are an answer, never a crash.
        for text in [
            "\u{0}912345678",
            "９１２３４５６７８",
            "+351 912 345 678 ext. 99999999",
        ] {
            let _ = international(text, Some("PT"));
            let _ = international(text, None);
        }
    }

    #[test]
    fn a_number_is_read_in_the_workspace_country() {
        for typed in [
            "912345678",
            "912 345 678",
            "+351 912 345 678",
            "00351 912 345 678",
            "+351912345678",
        ] {
            assert_eq!(
                international(typed, Some("PT")),
                Ok("+351 912 345 678".to_owned()),
                "{typed}"
            );
        }
        // A landline in Lisbon.
        assert_eq!(
            international("213 456 789", Some("PT")),
            Ok("+351 21 345 6789".to_owned())
        );
        // Another country's number, with its code.
        assert_eq!(
            international("+44 20 7946 0958", Some("PT")),
            Ok("+44 20 7946 0958".to_owned())
        );
    }

    #[test]
    fn a_number_its_country_does_not_have_is_refused() {
        for typed in [
            "91234567",
            "9123456789",
            "123",
            "512 345 678",
            "+351 812 345 678",
            "call me",
        ] {
            assert_eq!(
                international(typed, Some("PT")),
                Err(PhoneProblem::Invalid),
                "{typed}"
            );
        }
    }

    #[test]
    fn without_a_country_a_number_needs_its_code() {
        assert_eq!(
            international("912345678", None),
            Err(PhoneProblem::CountryCodeNeeded)
        );
        assert_eq!(
            international("+351 912 345 678", None),
            Ok("+351 912 345 678".to_owned())
        );
        assert_eq!(
            international("00351912345678", None),
            Ok("+351 912 345 678".to_owned())
        );
    }

    #[test]
    fn details_name_the_kind_and_country() {
        let mobile = details("912 345 678", Some("PT")).expect("mobile");
        assert_eq!(mobile.international, "+351 912 345 678");
        assert_eq!(mobile.kind, PhoneKind::Mobile);
        assert_eq!(mobile.country.as_deref(), Some("PT"));
        let landline = details("213 456 789", Some("PT")).expect("landline");
        assert_eq!(landline.kind, PhoneKind::Landline);
        assert_eq!(landline.kind.as_str(), "landline");
        let london = details("+44 20 7946 0958", Some("PT")).expect("london");
        assert_eq!(london.kind, PhoneKind::Landline);
        assert_eq!(london.country.as_deref(), Some("GB"));
        // The United States' plan cannot tell fixed lines from mobiles.
        let us = details("+1 201 555 0123", None).expect("us");
        assert_eq!(us.kind, PhoneKind::Other);
        assert_eq!(us.country.as_deref(), Some("US"));
        // A toll-free number is neither.
        let free = details("800 200 200", Some("PT")).expect("toll free");
        assert_eq!(free.kind, PhoneKind::Other);
        assert_eq!(
            details("912345678", None),
            Err(PhoneProblem::CountryCodeNeeded)
        );
        assert_eq!(details("123", Some("PT")), Err(PhoneProblem::Invalid));
    }

    #[test]
    fn time_zones_name_their_country() {
        // Older names a workspace may have chosen give their country too.
        for (alias, country) in [
            ("Asia/Calcutta", "IN"),
            ("Asia/Katmandu", "NP"),
            ("Europe/Kiev", "UA"),
            ("America/Buenos_Aires", "AR"),
            ("US/Eastern", "US"),
        ] {
            assert_eq!(country_of_zone(alias), Some(country), "{alias}");
        }
        assert!(ZONE_COUNTRIES.windows(2).all(|pair| pair[0].0 < pair[1].0));
        assert_eq!(country_of_zone("Europe/Lisbon"), Some("PT"));
        assert_eq!(country_of_zone("Atlantic/Azores"), Some("PT"));
        assert_eq!(country_of_zone("Atlantic/Madeira"), Some("PT"));
        assert_eq!(country_of_zone("Europe/London"), Some("GB"));
        assert_eq!(country_of_zone("UTC"), None);
        assert!(ZONE_COUNTRIES.windows(2).all(|pair| pair[0].0 < pair[1].0));
    }
}
