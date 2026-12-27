//! Address engines: who finds addresses for [`crate::address`] (ADR 0046
//! §4.3, "The engine contract").
//!
//! An engine is one adapter that implements [`AddressSource`] and one line
//! in [`engine_for`], the only place that chooses one. Nothing else in the
//! shell, and nothing in the page, names an engine or asks which one it
//! is: they follow what [`Engine`] says. A platform without an entry has no
//! suggestions, and addresses are typed there.
//!
//! What every engine must keep to is in this file's `contract` tests, which
//! a new engine is added to.

use crate::address::{Country, Place, PlacesError, Region, Suggestion, Trouble};
use std::sync::Arc;

/// Who an engine is, and what it can do that the address box follows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Engine {
    /// Stable, lower case with dashes. For logs and settings: the page
    /// never decides anything by it.
    pub id: &'static str,
    /// Its name, as the box shows it ("Suggestions from …").
    pub name: &'static str,
    /// The company that receives what is typed.
    pub company: &'static str,
    /// It cannot answer without a connection. One that works from data on
    /// the device can be asked offline.
    pub needs_connection: bool,
    /// Which part of [`Near`] it uses. It is given nothing it does not use.
    pub hint: Hint,
    /// It knows which house numbers a street has, so it can be asked for a
    /// street's addresses before a number is typed. One that only says back
    /// the number it is given does not.
    pub lists_numbers: bool,
}

/// What an engine does with the country to look in first.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Hint {
    /// It takes the country's region, and nothing for a country without one.
    Region,
    /// It takes the country.
    Country,
    /// It takes neither.
    Nothing,
}

impl Engine {
    /// Whether a country is to be read for it at all.
    pub fn wants(&self) -> Country {
        match self.hint {
            Hint::Nothing => Country::NotRead,
            Hint::Region | Hint::Country => Country::Wanted,
        }
    }

    /// What this engine is given of a country: `None` when it would use
    /// none of it, so nothing is sent that does nothing.
    pub fn near(&self, country: Option<&'static str>) -> Option<Near> {
        let country = country?;
        let region = crate::country_region::region(country);
        let used = match self.hint {
            Hint::Region => region.is_some(),
            Hint::Country => true,
            Hint::Nothing => false,
        };
        used.then_some(Near { country, region })
    }
}

/// The country for an engine to suggest addresses in first. It comes from
/// the workspace's settings or the device's own ([`crate::device_region`]),
/// never from where a member is.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Near {
    /// ISO 3166-1 alpha-2, for an engine that takes a country.
    pub country: &'static str,
    /// A box about as wide as the country, for one that takes a region;
    /// `None` for a country the shell has no box for.
    pub region: Option<Region>,
}

/// An address engine. It may run on the device or ask a server, so calls
/// wait: the shell gives up after a while and drops the call, which cancels
/// it. The shell has already checked that lookup is on, paced and capped
/// it; it checks what comes back as untrusted data.
///
/// Errors say what stood in the way ([`Trouble`]): without a connection, or
/// refused for too many requests, is [`Trouble::NotSent`], which does not
/// use up the day's lookups. The message is logged, never answered to the
/// page: it must hold no key and nothing the member typed. An engine that
/// needs a key holds it itself and has no way to hand it out.
#[async_trait::async_trait]
pub trait AddressSource: Send + Sync {
    fn engine(&self) -> Engine;
    /// Suggestions for `text`. `near` is a hint the engine may ignore. An
    /// engine that only finds answers what it finds as one suggestion.
    async fn suggest(&self, text: &str, near: Option<Near>)
        -> Result<Vec<Suggestion>, PlacesError>;
    /// The address `text` names: the words of a suggestion, or an address
    /// saved in a record. `id` is the suggestion's own, for an engine that
    /// gave one; it came back through the page, so it is untrusted.
    ///
    /// It is given no hint, whatever the engine: that is a privacy rule.
    /// An address is sent as it is, without a country Limiara knows from
    /// elsewhere. (With one, some maps also answer a house number that
    /// does not exist as if it did.)
    async fn find(&self, text: &str, id: Option<&str>) -> Result<Option<Place>, PlacesError>;
}

/// What the platform the app runs on offers to build an engine from.
#[derive(Default)]
pub struct Platform {
    /// The system's own maps, where the app has a native half for them.
    pub maps: Option<Arc<dyn DeviceMaps>>,
}

/// The engine for `platform` (`ios`, `android` or `web`, as the workspace's
/// setting names them): the one place that chooses. `None` where there is
/// none yet.
pub fn engine_for(platform: &str, offers: Platform) -> Option<Arc<dyn AddressSource>> {
    match platform {
        "ios" => Some(Arc::new(AppleMaps(offers.maps?))),
        _ => None,
    }
}

/// The system's own maps, as the native half answers them. Calls block.
pub trait DeviceMaps: Send + Sync {
    fn suggest(&self, text: &str, region: Option<Region>) -> Result<Vec<Suggestion>, PlacesError>;
    fn find(&self, text: &str) -> Result<Option<Place>, PlacesError>;
}

/// Apple Maps, through the `device-places` plugin. It takes a region and no
/// country, only says back the number it is given, and knows a suggestion
/// by its words.
struct AppleMaps(Arc<dyn DeviceMaps>);

#[async_trait::async_trait]
impl AddressSource for AppleMaps {
    fn engine(&self) -> Engine {
        Engine {
            id: "apple-maps",
            name: "Apple Maps",
            company: "Apple",
            needs_connection: true,
            hint: Hint::Region,
            lists_numbers: false,
        }
    }

    async fn suggest(
        &self,
        text: &str,
        near: Option<Near>,
    ) -> Result<Vec<Suggestion>, PlacesError> {
        let (maps, text) = (self.0.clone(), text.to_owned());
        let region = near.and_then(|near| near.region);
        blocking(move || maps.suggest(&text, region)).await
    }

    async fn find(&self, text: &str, _id: Option<&str>) -> Result<Option<Place>, PlacesError> {
        let (maps, text) = (self.0.clone(), text.to_owned());
        blocking(move || maps.find(&text)).await
    }
}

/// Runs a call that blocks away from the ones that wait. Dropped, it is no
/// longer waited for, though the call itself runs to its end.
async fn blocking<T: Send + 'static>(
    call: impl FnOnce() -> Result<T, PlacesError> + Send + 'static,
) -> Result<T, PlacesError> {
    tokio::task::spawn_blocking(call)
        .await
        .unwrap_or_else(|error| {
            Err(PlacesError {
                trouble: Trouble::Other,
                message: error.to_string(),
            })
        })
}

/// What any engine must keep to, asked through the shell's own routes. To
/// add one, give [`contract::holds`] a way to build it over canned answers.
#[cfg(test)]
mod contract {
    use super::*;
    use crate::address::{
        Decision, Limits, LookupSwitch, Lookups, Off, LOOKUP_PATH, MOST_ID_CHARS, MOST_SUGGESTIONS,
    };
    use http::{Request, StatusCode};
    use serde_json::{json, Value};
    use std::sync::Mutex;

    /// What the far side of an engine answers, and what reached it.
    #[derive(Default)]
    pub struct Far {
        suggestions: Vec<Suggestion>,
        place: Option<Place>,
        trouble: Mutex<Option<Trouble>>,
        sent: Mutex<Vec<String>>,
        regions: Mutex<Vec<Option<Region>>>,
        countries: Mutex<Vec<Option<&'static str>>>,
        ids: Mutex<Vec<Option<String>>>,
    }

    const KEY: &str = "a-key-the-page-never-sees";

    impl Far {
        fn answer(&self, text: &str) -> Result<(), PlacesError> {
            self.sent.lock().expect("sent").push(text.to_owned());
            match *self.trouble.lock().expect("trouble") {
                None => Ok(()),
                Some(trouble) => Err(PlacesError {
                    trouble,
                    message: "the far side said no".into(),
                }),
            }
        }
    }

    /// The system's maps, for the Apple adapter off a phone.
    impl DeviceMaps for Far {
        fn suggest(
            &self,
            text: &str,
            region: Option<Region>,
        ) -> Result<Vec<Suggestion>, PlacesError> {
            self.regions.lock().expect("regions").push(region);
            self.answer(text)?;
            Ok(self.suggestions.clone())
        }
        fn find(&self, text: &str) -> Result<Option<Place>, PlacesError> {
            self.answer(text)?;
            Ok(self.place.clone())
        }
    }

    /// An engine of another company, as one behind a server would be: it
    /// has a key, waits, takes a country and no region, and knows which
    /// numbers a street has.
    struct Register {
        far: Arc<Far>,
        key: &'static str,
    }

    #[async_trait::async_trait]
    impl AddressSource for Register {
        fn engine(&self) -> Engine {
            Engine {
                id: "town-register",
                name: "Town Register",
                company: "Example Registers",
                needs_connection: false,
                hint: Hint::Country,
                lists_numbers: true,
            }
        }
        async fn suggest(
            &self,
            text: &str,
            near: Option<Near>,
        ) -> Result<Vec<Suggestion>, PlacesError> {
            assert_eq!(self.key, KEY);
            tokio::time::sleep(std::time::Duration::from_millis(5)).await;
            let country = near.map(|near| near.country);
            self.far.countries.lock().expect("countries").push(country);
            self.far.answer(text)?;
            Ok(self.far.suggestions.clone())
        }
        async fn find(&self, text: &str, id: Option<&str>) -> Result<Option<Place>, PlacesError> {
            let id = id.map(str::to_owned);
            self.far.ids.lock().expect("ids").push(id);
            self.far.answer(text)?;
            Ok(self.far.place.clone())
        }
    }

    fn apple(far: Arc<Far>) -> Arc<dyn AddressSource> {
        engine_for("ios", Platform { maps: Some(far) }).expect("an engine")
    }
    fn register(far: Arc<Far>) -> Arc<dyn AddressSource> {
        Arc::new(Register { far, key: KEY })
    }

    struct In(Option<&'static str>);
    #[async_trait::async_trait]
    impl LookupSwitch for In {
        async fn decision(&self, _: Country) -> Decision {
            Decision::On { country: self.0 }
        }
    }

    const SUGGEST: &str = "/api/device/address-lookup/suggestions?text=Rua%20Garrett";
    const PLACE: &str = "/api/device/address-lookup/place?text=Rua%20Garrett";

    async fn ask(lookups: &Arc<Lookups>, uri: &str) -> (StatusCode, Value) {
        let request = Request::builder().uri(uri).body(Vec::new()).expect("uri");
        let answer = lookups.respond(&request).await;
        assert!(!String::from_utf8_lossy(answer.body()).contains(KEY));
        let body = serde_json::from_slice(answer.body()).unwrap_or(Value::Null);
        (answer.status(), body)
    }

    fn keys(value: &Value) -> Vec<&str> {
        let mut keys: Vec<_> = value
            .as_object()
            .map(|object| object.keys().map(String::as_str).collect())
            .unwrap_or_default();
        keys.sort_unstable();
        keys
    }

    /// The contract, for the engine `build` makes over a far side.
    async fn holds(build: fn(Arc<Far>) -> Arc<dyn AddressSource>) {
        let directory = tempfile::tempdir().expect("directory");
        let file = directory.path().join("count.json");
        let limits = Limits {
            per_second: u32::MAX,
            ..Limits::DEFAULT
        };
        let markup = "<img src=x onerror=alert(1)>";
        let far = Arc::new(Far {
            suggestions: (0..MOST_SUGGESTIONS + 5)
                .map(|n| Suggestion {
                    title: format!(" {markup}\u{0} {n} "),
                    subtitle: "x".repeat(5_000),
                    id: None,
                })
                .collect(),
            place: Some(Place {
                street: Some(format!("{markup}\u{7}")),
                number: Some("7".into()),
                postcode: Some("9".repeat(500)),
                locality: Some("Lisboa".into()),
                region: None,
                country: Some("Portugal".into()),
                latitude: Some(38.71),
                longitude: Some(-9.14),
                business: false,
            }),
            ..Far::default()
        });
        let source = build(far.clone());
        let engine = source.engine();
        let over = |switch: Arc<dyn LookupSwitch>, file| {
            Arc::new(Lookups::new(Some(source.clone()), switch, limits, file))
        };
        let sent = || std::mem::take(&mut *far.sent.lock().expect("sent"));

        // It says who it is, in the shell's own words.
        let stable = |c: char| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-';
        assert!(!engine.id.is_empty() && engine.id.chars().all(stable));
        assert!(!engine.name.is_empty() && !engine.company.is_empty());

        // Off means that nothing is sent.
        let off = over(Arc::new(Off), None);
        assert_eq!(ask(&off, LOOKUP_PATH).await.1["on"], json!(false));
        for uri in [SUGGEST, PLACE] {
            let (status, body) = ask(&off, uri).await;
            assert_eq!(status, StatusCode::FORBIDDEN);
            assert_eq!(body["code"], json!("address_lookup.off"));
        }
        assert!(sent().is_empty());

        let on = over(Arc::new(In(Some("PT"))), Some(file.clone()));
        let (_, state) = ask(&on, LOOKUP_PATH).await;
        assert_eq!(state["engine"], json!(engine.id));
        assert_eq!(state["provider"], json!(engine.name));
        assert_eq!(state["company"], json!(engine.company));
        assert_eq!(state["listsNumbers"], json!(engine.lists_numbers));
        assert_eq!(state["needsConnection"], json!(engine.needs_connection));
        assert_eq!(
            state["countryUsed"],
            json!(engine.near(Some("PT")).is_some())
        );

        // The neutral shape, within the limits, as inert text; and only
        // what was typed is sent.
        let (status, body) = ask(&on, SUGGEST).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(keys(&body), ["provider", "suggestions"]);
        let found = body["suggestions"].as_array().expect("suggestions");
        assert_eq!(found.len(), MOST_SUGGESTIONS);
        assert_eq!(keys(&found[0]), ["subtitle", "title"]);
        assert_eq!(found[0]["title"], json!(format!("{markup} 0")));
        assert!(found[0]["subtitle"]
            .as_str()
            .is_some_and(|text| text.len() <= 200));
        let (status, body) = ask(&on, PLACE).await;
        assert_eq!(status, StatusCode::OK);
        let place = &body["place"];
        assert_eq!(
            keys(place),
            [
                "business",
                "country",
                "latitude",
                "line1",
                "locality",
                "longitude",
                "number",
                "postcode",
                "region",
                "street"
            ]
        );
        assert_eq!(place["street"], json!(markup));
        assert_eq!(place["country"], Value::Null);
        assert!(place["postcode"]
            .as_str()
            .is_some_and(|text| text.len() <= 20));
        assert_eq!(sent(), ["Rua Garrett", "Rua Garrett"]);

        // Nothing is kept but the count: no text, address or coordinates.
        let kept: Value =
            serde_json::from_slice(&std::fs::read(&file).expect("count")).expect("json");
        assert_eq!(keys(&kept), ["day", "lookups"]);

        // Each trouble has a stable code, and says nothing of the engine's
        // own message; what was not sent is not counted.
        let left = || async { ask(&on, LOOKUP_PATH).await.1["remainingToday"].as_u64() };
        for (trouble, counted) in [
            (Trouble::NotSent, 0),
            (Trouble::NoAnswer, 1),
            (Trouble::Other, 1),
        ] {
            *far.trouble.lock().expect("trouble") = Some(trouble);
            for uri in [SUGGEST, PLACE] {
                let before = left().await.expect("left");
                let (status, body) = ask(&on, uri).await;
                assert_eq!(status, StatusCode::BAD_GATEWAY);
                assert_eq!(body["code"], json!("address_lookup.failed"));
                assert!(!body.to_string().contains("far side"));
                assert_eq!(left().await, Some(before - counted), "{trouble:?}");
            }
        }
    }

    #[tokio::test]
    async fn apple_maps_keeps_to_the_contract() {
        holds(apple).await;
    }

    #[tokio::test]
    async fn an_engine_of_another_company_keeps_to_the_contract() {
        holds(register).await;
    }

    /// The hint is each engine's to use: a region, the country, or neither.
    #[tokio::test]
    async fn an_engine_takes_the_region_or_the_country() {
        for (country, region) in [
            (Some("PT"), crate::country_region::region("PT")),
            // No box for it: the country still reaches an engine that takes one.
            (Some("BR"), None),
            (None, None),
        ] {
            let far = Arc::new(Far::default());
            // Whether a country is used is said as it is, engine by engine.
            for (source, used) in [
                (apple(far.clone()), region.is_some()),
                (register(far.clone()), country.is_some()),
            ] {
                let switch = Arc::new(In(country));
                let on = Arc::new(Lookups::new(Some(source), switch, Limits::DEFAULT, None));
                assert_eq!(ask(&on, SUGGEST).await.0, StatusCode::OK);
                let state = ask(&on, LOOKUP_PATH).await.1;
                assert_eq!(state["countryUsed"], json!(used), "{country:?}");
                // The page is told yes or no, never which.
                assert!(state.get("country").is_none() && state.get("region").is_none());
            }
            assert_eq!(*far.regions.lock().expect("regions"), [region]);
            assert_eq!(*far.countries.lock().expect("countries"), [country]);
        }
    }

    /// A suggestion's id goes to the page and back as it is. One too long
    /// to carry is left out rather than cut, and none is asked for.
    #[tokio::test]
    async fn a_suggestions_id_comes_back_as_it_was() {
        let long = "x".repeat(MOST_ID_CHARS);
        let far = Arc::new(Far {
            suggestions: [
                Some("a b/&=é"),
                None,
                Some(long.as_str()),
                Some(&format!("{long}x")),
                Some("a\nb"),
                Some(""),
            ]
            .into_iter()
            .map(|id| Suggestion {
                title: "Rua Garrett 73".into(),
                subtitle: String::new(),
                id: id.map(str::to_owned),
            })
            .collect(),
            ..Far::default()
        });
        let on = Arc::new(Lookups::new(
            Some(register(far.clone())),
            Arc::new(In(None)),
            Limits {
                per_second: 100,
                ..Limits::DEFAULT
            },
            None,
        ));
        let body = ask(&on, SUGGEST).await.1;
        let ids: Vec<_> = (0..6)
            .map(|n| body["suggestions"][n].get("id").cloned())
            .collect();
        let kept = [Some(json!("a b/&=é")), None, Some(json!(long)), None, None];
        assert_eq!(ids[..5], kept);
        assert_eq!(ids[5], None);
        for (query, id) in [
            ("&id=a%20b%2F%26%3D%C3%A9", Some("a b/&=é")),
            ("", None),
            ("&id=", None),
            ("&id=a%0Ab", None),
            (&format!("&id={long}x"), None),
        ] {
            assert_eq!(ask(&on, &format!("{PLACE}{query}")).await.0, StatusCode::OK);
            let given = far.ids.lock().expect("ids").pop();
            assert_eq!(given, Some(id.map(str::to_owned)), "{query}");
        }
    }

    /// A platform without an entry has no engine, whatever it offers; nor
    /// has the iPhone without its native half.
    #[test]
    fn only_a_registered_platform_has_an_engine() {
        let offers = || Platform {
            maps: Some(Arc::new(Far::default())),
        };
        assert!(engine_for("ios", offers()).is_some());
        assert!(engine_for("ios", Platform::default()).is_none());
        for platform in ["android", "web", "linux", "windows", "macos", ""] {
            assert!(engine_for(platform, offers()).is_none(), "{platform}");
        }
    }

    /// The companies a workspace that left lookup on has agreed to, per
    /// platform. Do not add one to make this pass: another company needs an
    /// agreement of its own first, kept in the setting (ADR 0046 §4.3, "The
    /// engine contract").
    const AGREED: [(&str, &str); 1] = [("ios", "Apple")];

    #[test]
    fn every_engines_company_is_one_agreed_to() {
        for platform in platform_objects::ADDRESS_LOOKUP_PLATFORMS {
            let offers = Platform {
                maps: Some(Arc::new(Far::default())),
            };
            if let Some(engine) = engine_for(platform, offers).map(|source| source.engine()) {
                assert!(
                    AGREED.contains(&(platform, engine.company)),
                    "{platform}: {}",
                    engine.company
                );
            }
        }
    }

    /// The settings page offers every platform with an engine, and names it
    /// and its company, from a table of its own, since an administrator may
    /// be on another device. The table holds nothing else. A second one says
    /// which countries can go with what is typed, or that none does.
    #[test]
    fn settings_offer_every_platform_with_an_engine() {
        let source = include_str!("../../../web/src/workspace/addressLookup.ts");
        let start = source
            .find("export const addressLookupProviders")
            .expect("table");
        let table = &source[start..start + source[start..].find("\n};").expect("end")];
        for platform in platform_objects::ADDRESS_LOOKUP_PLATFORMS {
            let offers = Platform {
                maps: Some(Arc::new(Far::default())),
            };
            match engine_for(platform, offers).map(|source| source.engine()) {
                Some(engine) => {
                    let entry = format!(
                        "{platform}: {{provider: '{}', company: '{}'}}",
                        engine.name, engine.company
                    );
                    assert!(table.contains(&entry), "{entry}");
                    let countries = match engine.hint {
                        // Which ones: see `country_region`.
                        Hint::Region => format!("{platform}: ['"),
                        Hint::Country => format!("{platform}: 'any'"),
                        Hint::Nothing => format!("{platform}: 'none'"),
                    };
                    assert!(source.contains(&countries), "{countries}");
                }
                None => assert!(!table.contains(&format!("{platform}: {{")), "{platform}"),
            }
        }
    }
}
