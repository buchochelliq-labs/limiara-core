//! Workspace settings the engine keeps: the workspace's time zone
//! (ADR 0045 E2), in which `TODAY` and the other relative dates of queries,
//! lookup filters and formulas are worked out; its default theme (ADR 0047
//! §8); whether address lookup is on, per platform (ADR 0046 §4.3); and
//! whether members may save a record's person to the iPhone's Contacts
//! (ADR 0052 §2).
//!
//! A workspace that has chosen none uses the system's time zone: the
//! server's on the server, the device's on a device replica.

use chrono::{DateTime, Duration, LocalResult, NaiveDate, SubsecRound, TimeZone, Utc};
use chrono_tz::Tz;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use uuid::Uuid;

use crate::events::Change;
use crate::store::ObjectTx;
use crate::{MutationContext, ObjectError, ObjectService};

/// The longest IANA time zone name accepted.
const TIME_ZONE_MAX: usize = 64;

/// A workspace's settings. Version 0, without a change time, is the
/// default no administrator has changed.
///
/// Every member reads every setting here, and a synced device takes them
/// as the server's `GET .../objects/workspace-settings` sends them, each by
/// its own name: one the server leaves out keeps its default, so a setting
/// added here travels to synced devices with no change to the sync. A
/// value only administrators may read does not belong here.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct WorkspaceSettings {
    /// An IANA time zone name (`Europe/Lisbon`); `None` uses the system's.
    pub time_zone: Option<String>,
    /// The theme members see until they choose one (ADR 0047 §8): a theme
    /// id; `None` is the built-in theme. It is kept when its plugin is
    /// disabled, and the built-in theme shows until it comes back.
    pub default_theme: Option<String>,
    /// Whether address lookup is on, per platform (ADR 0046 §4.3).
    pub address_lookup: AddressLookup,
    /// Whether members may save a record's person to their iPhone's own
    /// Contacts, **Allow Add to Contacts** (ADR 0052 §2). Off by default:
    /// a saved contact leaves Limiara and cannot be removed by it.
    pub contacts_export_ios: bool,
    pub version: i64,
    pub updated_at: Option<DateTime<Utc>>,
    pub updated_by: Option<Uuid>,
}

/// The platforms address lookup is turned on for one by one (ADR 0046
/// §4.3): the iPhone, Android and the web.
pub const ADDRESS_LOOKUP_PLATFORMS: [&str; 3] = ["ios", "android", "web"];

/// Whether the workspace has turned address lookup off, per platform (ADR
/// 0046 §4.3). Lookup is on by default, from the platform's own maps: each
/// is `None` until an administrator changes it, which is on; `Some(true)`
/// is on and `Some(false)` off. A platform left out of the JSON keeps the
/// default.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct AddressLookup {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ios: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub android: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub web: Option<bool>,
    /// Whether an iPhone may also look up where the addresses saved in
    /// records are ([`Self::saved`]): a decision of its own, since the
    /// others are about what a member types. Undecided is not a yes.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub saved_ios: Option<bool>,
}

impl AddressLookup {
    /// The decision for `platform`; `None` when undecided or the platform
    /// is not one of [`ADDRESS_LOOKUP_PLATFORMS`].
    pub fn decision(&self, platform: &str) -> Option<bool> {
        match platform {
            "ios" => self.ios,
            "android" => self.android,
            "web" => self.web,
            _ => None,
        }
    }

    /// Whether lookup is on for `platform`: unless it was turned off, for
    /// one of [`ADDRESS_LOOKUP_PLATFORMS`].
    pub fn on(&self, platform: &str) -> bool {
        ADDRESS_LOOKUP_PLATFORMS.contains(&platform) && self.decision(platform) != Some(false)
    }

    /// The decision about looking up, on `platform`, where the addresses
    /// saved in records are (ADR 0046 §4.4): `Some(false)` also while lookup
    /// itself is off there, and `None` until someone decides, whatever was
    /// decided about what members type. Only the iPhone has one yet.
    pub fn saved(&self, platform: &str) -> Option<bool> {
        match platform {
            "ios" if self.ios == Some(false) => Some(false),
            "ios" => self.saved_ios,
            _ => None,
        }
    }

    fn slot(&mut self, platform: &str) -> Option<&mut Option<bool>> {
        match platform {
            "saved_ios" => Some(&mut self.saved_ios),
            "ios" => Some(&mut self.ios),
            "android" => Some(&mut self.android),
            "web" => Some(&mut self.web),
            _ => None,
        }
    }

    /// `previous` with `change` applied: the change from
    /// [`UpdateWorkspaceSettings::address_lookup`]. `null` makes every
    /// platform undecided; an object sets each platform it names to `true`
    /// or `false`, or back to undecided with `null`, and keeps the others;
    /// `saved_ios` is the decision about saved addresses ([`Self::saved`]).
    /// Anything else is refused with `settings.address_lookup_invalid`.
    fn changed(previous: Self, change: Option<&Value>) -> Result<Self, ObjectError> {
        let invalid = || {
            ObjectError::invalid(
                "address_lookup",
                "settings.address_lookup_invalid",
                "turn address lookup on or off by platform, such as {\"ios\": true}; \
                 the platforms are ios, android and web, and saved_ios is for saved addresses",
            )
        };
        let Some(change) = change else {
            return Ok(Self::default());
        };
        let platforms = change
            .as_object()
            .filter(|map| !map.is_empty())
            .ok_or_else(invalid)?;
        let mut next = previous;
        for (platform, decision) in platforms {
            let decision = match decision {
                Value::Null => None,
                Value::Bool(on) => Some(*on),
                _ => return Err(invalid()),
            };
            *next.slot(platform).ok_or_else(invalid)? = decision;
        }
        Ok(next)
    }
}

impl WorkspaceSettings {
    /// The workspace's country, from its time zone, in which phone numbers
    /// typed without their country code are read; `None` for a zone of no
    /// single country, such as UTC.
    pub fn country(&self) -> Option<&'static str> {
        crate::phone::country_of_zone(self.zone().name())
    }

    /// The country of the time zone the workspace chose; `None` while it has
    /// chosen none. Unlike [`Self::country`] it never falls back to the
    /// system's zone: a phone sets its zone by where it is, so that would
    /// say where a member is, and this one may be told to others (ADR 0046
    /// §4.3).
    pub fn chosen_country(&self) -> Option<&'static str> {
        self.time_zone
            .as_deref()
            .and_then(crate::phone::country_of_zone)
    }

    /// The time zone in effect: the chosen one, or the system's.
    pub fn zone(&self) -> Tz {
        self.time_zone
            .as_deref()
            .and_then(|name| name.parse().ok())
            .unwrap_or_else(system_time_zone)
    }
}

/// A change to the workspace settings, against the version the
/// administrator read (0 for the default). A setting the change leaves
/// out keeps its value; one given as `null` goes back to its default.
/// Each setting given needs its own permission, and a change must give
/// at least one.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UpdateWorkspaceSettings {
    /// `null` goes back to the system's time zone. Needs `objects.manage`.
    #[serde(default, deserialize_with = "given")]
    pub time_zone: Option<Option<String>>,
    /// `null` goes back to the built-in theme. Needs
    /// `workspace.settings.manage`.
    #[serde(default, deserialize_with = "given")]
    pub default_theme: Option<Option<String>>,
    /// Address lookup per platform (ADR 0046 §4.3): `{"ios": true}` turns
    /// it on for the iPhone, `false` off, and `null` for a platform makes
    /// it undecided again; platforms left out keep their decision. `null`
    /// for the whole setting makes every platform undecided. Needs
    /// `maps.settings.manage`. Kept as JSON so that a malformed change is
    /// refused with its own code, `settings.address_lookup_invalid`.
    #[serde(default, deserialize_with = "given")]
    pub address_lookup: Option<Option<Value>>,
    /// Allow Add to Contacts on the iPhone (ADR 0052 §2): `true` or
    /// `false`; `null` goes back to the default, which is off. Needs
    /// `contacts.export.manage`. Kept as JSON so that anything else is
    /// refused with its own code, `settings.contacts_export_ios_invalid`.
    #[serde(default, deserialize_with = "given")]
    pub contacts_export_ios: Option<Option<Value>>,
    pub expected_version: i64,
}

/// The decision a change to `contacts_export_ios` makes: `true` or `false`,
/// and `null` the default, off. Anything else is refused with
/// `settings.contacts_export_ios_invalid`.
fn contacts_export_change(change: Option<&Value>) -> Result<bool, ObjectError> {
    match change {
        None => Ok(false),
        Some(Value::Bool(on)) => Ok(*on),
        Some(_) => Err(ObjectError::invalid(
            "contacts_export_ios",
            "settings.contacts_export_ios_invalid",
            "turn Add to Contacts on or off with true or false",
        )),
    }
}

/// A field that is present, even as `null`, is `Some`.
fn given<'de, D: serde::Deserializer<'de>, T: Deserialize<'de>>(
    deserializer: D,
) -> Result<Option<Option<T>>, D::Error> {
    Option::<T>::deserialize(deserializer).map(Some)
}

/// The country of the workspace a transaction is in (see
/// [`WorkspaceSettings::country`]).
pub(crate) async fn workspace_country(
    tx: &mut dyn ObjectTx,
) -> Result<Option<&'static str>, ObjectError> {
    Ok(tx.workspace_settings().await?.unwrap_or_default().country())
}

/// The time zone of the machine this runs on, or UTC when it names none
/// the time zone database knows.
pub fn system_time_zone() -> Tz {
    iana_time_zone::get_timezone()
        .ok()
        .and_then(|name| name.parse().ok())
        .unwrap_or(Tz::UTC)
}

/// The moment a query or formula runs at, and the time zone its dates are
/// read in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Clock {
    pub now: DateTime<Utc>,
    pub zone: Tz,
}

impl Clock {
    pub fn new(now: DateTime<Utc>, zone: Tz) -> Self {
        Self { now, zone }
    }

    /// The clock of a caller that has no workspace to ask: now, in UTC.
    pub fn utc() -> Self {
        Self::new(Utc::now(), Tz::UTC)
    }

    /// Today's date in the time zone.
    pub fn today(&self) -> NaiveDate {
        self.now.with_timezone(&self.zone).date_naive()
    }

    /// The moment `date` starts in the time zone. Where clocks go forward
    /// over midnight the day starts at the first moment that exists, and
    /// where they go back it starts at the earlier midnight.
    pub fn start_of(&self, date: NaiveDate) -> DateTime<Utc> {
        let Some(midnight) = date.and_hms_opt(0, 0, 0) else {
            return DateTime::<Utc>::MIN_UTC;
        };
        match self.zone.from_local_datetime(&midnight) {
            LocalResult::Single(time) | LocalResult::Ambiguous(time, _) => time.with_timezone(&Utc),
            LocalResult::None => {
                // No transition skips more than a day; step to the first
                // local time that exists.
                (1..=24 * 4)
                    .filter_map(|quarter| {
                        let later = midnight + Duration::minutes(15 * quarter);
                        self.zone.from_local_datetime(&later).earliest()
                    })
                    .next()
                    .map_or_else(|| midnight.and_utc(), |time| time.with_timezone(&Utc))
            }
        }
    }
}

impl ObjectService {
    /// The workspace's settings, or the default. Every member reads them:
    /// the shell shows dates as the workspace reads them.
    pub async fn workspace_settings(&self) -> Result<WorkspaceSettings, ObjectError> {
        let mut tx = self.begin().await?;
        let settings = tx.workspace_settings().await?.unwrap_or_default();
        tx.commit().await?;
        Ok(settings)
    }

    /// Changes the workspace's settings; one the change leaves out keeps
    /// its value.
    ///
    /// - The time zone needs `objects.manage`, which governs
    ///   workspace-wide engine settings; a name the time zone database
    ///   does not know is refused with `settings.time_zone_invalid`.
    /// - The default theme needs `workspace.settings.manage` (ADR 0047
    ///   §9); anything but a theme id is refused with
    ///   `settings.default_theme_invalid`.
    /// - Address lookup needs `maps.settings.manage` (ADR 0046 §4.3); a
    ///   platform other than `ios`, `android` or `web`, or a decision
    ///   other than `true`, `false` or `null`, is refused with
    ///   `settings.address_lookup_invalid`.
    /// - Allow Add to Contacts needs `contacts.export.manage` (ADR 0052
    ///   §2); anything but `true`, `false` or `null` is refused with
    ///   `settings.contacts_export_ios_invalid`.
    /// - A change that gives no setting is refused with
    ///   `settings.nothing_given`, and a stale version with
    ///   `records.version_conflict`.
    pub async fn update_workspace_settings(
        &self,
        input: UpdateWorkspaceSettings,
        context: MutationContext,
    ) -> Result<WorkspaceSettings, ObjectError> {
        // A synced device takes the server's settings and never changes
        // them itself: a change made there would never reach the server.
        if self.is_replica() {
            return Err(ObjectError::PermissionDenied);
        }
        if input.time_zone.is_some() {
            self.caller().require_manage()?;
        }
        if input.default_theme.is_some()
            && !self
                .caller()
                .has(crate::WORKSPACE_SETTINGS_MANAGE_PERMISSION)
        {
            return Err(ObjectError::PermissionDenied);
        }
        if input.address_lookup.is_some()
            && !self.caller().has(crate::MAPS_SETTINGS_MANAGE_PERMISSION)
        {
            return Err(ObjectError::PermissionDenied);
        }
        if input.contacts_export_ios.is_some()
            && !self.caller().has(crate::CONTACTS_EXPORT_MANAGE_PERMISSION)
        {
            return Err(ObjectError::PermissionDenied);
        }
        if input.time_zone.is_none()
            && input.default_theme.is_none()
            && input.address_lookup.is_none()
            && input.contacts_export_ios.is_none()
        {
            // Nothing to permit or refuse yet, so say what is missing only
            // to someone who could change a setting.
            if !self.caller().can_manage()
                && !self
                    .caller()
                    .has(crate::WORKSPACE_SETTINGS_MANAGE_PERMISSION)
                && !self.caller().has(crate::MAPS_SETTINGS_MANAGE_PERMISSION)
                && !self.caller().has(crate::CONTACTS_EXPORT_MANAGE_PERMISSION)
            {
                return Err(ObjectError::PermissionDenied);
            }
            return Err(ObjectError::invalid(
                "",
                "settings.nothing_given",
                "give at least one setting to change",
            ));
        }
        let time_zone = match &input.time_zone {
            None => None,
            Some(zone) => Some(match zone.as_deref().map(str::trim) {
                None | Some("") => None,
                Some(name) => Some(
                    Some(name)
                        .filter(|name| name.len() <= TIME_ZONE_MAX)
                        .and_then(|name| name.parse::<Tz>().ok())
                        .map(|zone| zone.name().to_owned())
                        .ok_or_else(|| {
                            ObjectError::invalid(
                                "time_zone",
                                "settings.time_zone_invalid",
                                "choose a time zone by its name, such as Europe/Lisbon",
                            )
                        })?,
                ),
            }),
        };
        let default_theme = match &input.default_theme {
            None => None,
            Some(None) => Some(None),
            Some(Some(id)) if plugin_contract::themes::valid_theme_id(id) => {
                // The built-in theme is the default's default.
                Some(Some(id.clone()).filter(|id| id != plugin_contract::themes::BUILT_IN_THEME))
            }
            Some(Some(_)) => {
                return Err(ObjectError::invalid(
                    "default_theme",
                    "settings.default_theme_invalid",
                    "choose a theme by its id, such as example.themes:harbour",
                ))
            }
        };
        // Checked before the transaction, against no decisions, so a
        // malformed change is refused whatever the stored one is.
        if let Some(change) = &input.address_lookup {
            AddressLookup::changed(AddressLookup::default(), change.as_ref())?;
        }
        let contacts_export_ios = input
            .contacts_export_ios
            .as_ref()
            .map(|change| contacts_export_change(change.as_ref()))
            .transpose()?;
        let mut tx = self.begin().await?;
        let previous = tx.workspace_settings().await?.unwrap_or_default();
        if previous.version != input.expected_version {
            return Err(ObjectError::VersionConflict);
        }
        let address_lookup = match &input.address_lookup {
            None => previous.address_lookup,
            Some(change) => AddressLookup::changed(previous.address_lookup, change.as_ref())?,
        };
        let settings = WorkspaceSettings {
            time_zone: time_zone.unwrap_or_else(|| previous.time_zone.clone()),
            default_theme: default_theme.unwrap_or_else(|| previous.default_theme.clone()),
            address_lookup,
            contacts_export_ios: contacts_export_ios.unwrap_or(previous.contacts_export_ios),
            version: previous.version + 1,
            // Microseconds, as both stores keep them.
            updated_at: Some(Utc::now().trunc_subsecs(6)),
            updated_by: Some(self.caller().user_id()),
        };
        if !tx
            .put_workspace_settings(&settings, input.expected_version)
            .await?
        {
            return Err(ObjectError::VersionConflict);
        }
        self.record_change(
            tx.as_mut(),
            context,
            Change::WorkspaceSettingsUpdated(&previous, &settings),
        )
        .await?;
        tx.commit().await?;
        Ok(settings)
    }

    /// Takes the workspace's settings as the server sends them to a synced
    /// device (ADR 0024 §3), so the device reads them as the server does:
    /// its time zone, default theme, address lookup and every other
    /// setting. Only a replica's engine may, and it needs no permission:
    /// the server already decided, and every member reads them. `false`
    /// when the replica already holds that version, which writes nothing.
    ///
    /// A time zone the device's time zone database does not know, or a
    /// default theme that is no theme id, is taken as its default, as a
    /// change on the server would have been refused. Nothing is logged and
    /// the metadata version does not move.
    pub async fn apply_remote_workspace_settings(
        &self,
        remote: &WorkspaceSettings,
    ) -> Result<bool, ObjectError> {
        if !self.is_replica() {
            return Err(ObjectError::PermissionDenied);
        }
        let mut next = remote.clone();
        next.time_zone = next
            .time_zone
            .filter(|name| name.len() <= TIME_ZONE_MAX && name.parse::<Tz>().is_ok());
        next.default_theme = next.default_theme.filter(|id| {
            plugin_contract::themes::valid_theme_id(id)
                && id != plugin_contract::themes::BUILT_IN_THEME
        });
        next.updated_at = Some(remote.updated_at.unwrap_or_else(Utc::now).trunc_subsecs(6));
        let mut tx = self.begin().await?;
        let local = tx.workspace_settings().await?;
        let expected = local.as_ref().map_or(0, |local| local.version);
        match &local {
            // The server's default on a replica that holds none: the
            // replica reads the default already.
            None if remote.version < 1 => return Ok(false),
            // A server whose settings went back to the default, as only a
            // restore does: the default is kept under the replica's own
            // version, since a stored version never goes back to 0.
            Some(local) if remote.version < 1 => next.version = local.version,
            _ => {}
        }
        if local
            .as_ref()
            .is_some_and(|local| same_settings(local, &next))
        {
            return Ok(false);
        }
        if !tx.put_workspace_settings(&next, expected).await? {
            return Err(ObjectError::VersionConflict);
        }
        tx.commit().await?;
        Ok(true)
    }

    /// Now, in the workspace's time zone.
    pub(crate) async fn clock(&self, tx: &mut dyn ObjectTx) -> Result<Clock, ObjectError> {
        let zone = tx
            .workspace_settings()
            .await?
            .map_or_else(system_time_zone, |settings| settings.zone());
        Ok(Clock::new(Utc::now(), zone))
    }
}

/// Whether two copies hold the same settings at the same version, whoever
/// changed them and when.
fn same_settings(one: &WorkspaceSettings, other: &WorkspaceSettings) -> bool {
    let unstamped = |settings: &WorkspaceSettings| WorkspaceSettings {
        updated_at: None,
        updated_by: None,
        ..settings.clone()
    };
    unstamped(one) == unstamped(other)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(time: &str) -> DateTime<Utc> {
        DateTime::parse_from_rfc3339(time)
            .expect("a date-time")
            .with_timezone(&Utc)
    }

    #[test]
    fn today_is_the_date_in_the_time_zone() {
        let late = at("2026-07-01T23:30:00Z");
        assert_eq!(Clock::new(late, Tz::UTC).today().to_string(), "2026-07-01");
        // Lisbon is an hour ahead of UTC in summer.
        assert_eq!(
            Clock::new(late, Tz::Europe__Lisbon).today().to_string(),
            "2026-07-02"
        );
        assert_eq!(
            Clock::new(at("2026-07-01T03:00:00Z"), Tz::America__Sao_Paulo)
                .today()
                .to_string(),
            "2026-07-01"
        );
    }

    #[test]
    fn a_day_starts_at_local_midnight() {
        let clock = Clock::new(at("2026-07-01T12:00:00Z"), Tz::Europe__Lisbon);
        let day = NaiveDate::from_ymd_opt(2026, 7, 2).expect("a date");
        assert_eq!(clock.start_of(day), at("2026-07-01T23:00:00Z"));
        let winter = NaiveDate::from_ymd_opt(2026, 1, 2).expect("a date");
        assert_eq!(clock.start_of(winter), at("2026-01-02T00:00:00Z"));
    }

    #[test]
    fn a_day_whose_midnight_is_skipped_starts_when_the_clocks_resume() {
        // São Paulo's clocks went from 00:00 to 01:00 on 4 November 2018.
        let clock = Clock::new(at("2018-11-04T12:00:00Z"), Tz::America__Sao_Paulo);
        let day = NaiveDate::from_ymd_opt(2018, 11, 4).expect("a date");
        assert_eq!(clock.start_of(day), at("2018-11-04T03:00:00Z"));
    }

    #[test]
    fn an_unset_or_unknown_zone_is_the_systems() {
        assert_eq!(WorkspaceSettings::default().zone(), system_time_zone());
        let odd = WorkspaceSettings {
            time_zone: Some("Mars/Olympus".to_owned()),
            ..WorkspaceSettings::default()
        };
        assert_eq!(odd.zone(), system_time_zone());
        assert_eq!(odd.chosen_country(), None);
    }

    /// The country told to others is the workspace's choice, never the
    /// machine's: a phone's own zone follows the member who carries it.
    #[test]
    fn the_chosen_country_never_comes_from_the_system() {
        assert_eq!(WorkspaceSettings::default().chosen_country(), None);
        let chosen = |zone: &str| {
            WorkspaceSettings {
                time_zone: Some(zone.to_owned()),
                ..WorkspaceSettings::default()
            }
            .chosen_country()
        };
        assert_eq!(chosen("Europe/Lisbon"), Some("PT"));
        assert_eq!(chosen("Atlantic/Azores"), Some("PT"));
        assert_eq!(chosen("Europe/London"), Some("GB"));
        assert_eq!(chosen("UTC"), None);
    }

    #[test]
    fn updates_must_name_every_field() {
        let input: Result<UpdateWorkspaceSettings, _> = serde_json::from_str(
            r#"{"time_zone": "Europe/Lisbon", "expected_version": 0, "x": 1}"#,
        );
        assert!(input.is_err());
    }

    #[test]
    fn a_setting_left_out_is_kept_and_null_clears_it() {
        let read = |body: &str| serde_json::from_str::<UpdateWorkspaceSettings>(body).expect(body);
        let zone = read(r#"{"time_zone": "Europe/Lisbon", "expected_version": 1}"#);
        assert_eq!(zone.time_zone, Some(Some("Europe/Lisbon".to_owned())));
        assert_eq!(zone.default_theme, None);
        let theme = read(r#"{"default_theme": null, "expected_version": 1}"#);
        assert_eq!(theme.time_zone, None);
        assert_eq!(theme.default_theme, Some(None));
        let neither = read(r#"{"expected_version": 1}"#);
        assert_eq!((neither.time_zone, neither.default_theme), (None, None));
        assert_eq!(neither.address_lookup, None);
        let lookup = read(r#"{"address_lookup": {"ios": true}, "expected_version": 1}"#);
        assert_eq!(
            lookup.address_lookup,
            Some(Some(serde_json::json!({"ios": true})))
        );
        let reset = read(r#"{"address_lookup": null, "expected_version": 1}"#);
        assert_eq!(reset.address_lookup, Some(None));
    }

    #[test]
    fn address_lookup_is_decided_platform_by_platform() {
        let none = AddressLookup::default();
        assert_eq!(none.decision("ios"), None);
        // On by default, for the platforms there are.
        assert!(none.on("ios"));
        assert!(!none.on("watch"));
        assert_eq!(
            serde_json::to_value(none).expect("json"),
            serde_json::json!({})
        );

        let on = AddressLookup::changed(none, Some(&serde_json::json!({"ios": true}))).expect("on");
        assert!(on.on("ios"));
        assert_eq!(on.decision("android"), None);
        assert_eq!(
            serde_json::to_value(on).expect("json"),
            serde_json::json!({"ios": true})
        );

        // Platforms left out keep their decision; null makes one undecided.
        let both =
            AddressLookup::changed(on, Some(&serde_json::json!({"web": false}))).expect("web");
        assert_eq!((both.ios, both.web), (Some(true), Some(false)));
        assert!(!both.on("web"));
        let undecided = AddressLookup::changed(both, Some(&serde_json::json!({"ios": null})))
            .expect("ios undecided");
        assert_eq!((undecided.ios, undecided.web), (None, Some(false)));
        // Null for the whole setting makes every platform undecided.
        assert_eq!(AddressLookup::changed(both, None).expect("reset"), none);
        // A platform the setting does not know is never on.
        assert!(!both.on("windows"));
    }

    #[test]
    fn a_yes_to_what_is_typed_is_none_to_saved_addresses() {
        let read = |body: serde_json::Value| {
            serde_json::from_value::<AddressLookup>(body).expect("a setting")
        };
        for (stored, saved) in [
            (serde_json::json!({}), None),
            // Turned on before saved addresses were ever looked up.
            (serde_json::json!({"ios": true}), None),
            (serde_json::json!({"ios": true, "web": true}), None),
            (serde_json::json!({"saved_ios": true}), Some(true)),
            (
                serde_json::json!({"ios": true, "saved_ios": true}),
                Some(true),
            ),
            (serde_json::json!({"saved_ios": false}), Some(false)),
            // Lookup turned off is off for these too.
            (
                serde_json::json!({"ios": false, "saved_ios": true}),
                Some(false),
            ),
            (serde_json::json!({"ios": false}), Some(false)),
        ] {
            assert_eq!(read(stored.clone()).saved("ios"), saved, "{stored}");
        }
        let every = read(serde_json::json!({"ios": true, "android": true, "saved_ios": true}));
        assert_eq!(every.saved("android"), None);
        assert_eq!(every.saved("watch"), None);
        // It is changed apart from the search, and the search from it.
        let change =
            |previous, change| AddressLookup::changed(previous, Some(&change)).expect("a change");
        let yes = change(every, serde_json::json!({"saved_ios": false}));
        assert_eq!((yes.ios, yes.saved_ios), (Some(true), Some(false)));
        let undecided = change(yes, serde_json::json!({"saved_ios": null}));
        assert_eq!((undecided.ios, undecided.saved_ios), (Some(true), None));
        // It is no platform.
        assert!(!every.on("saved_ios"));
        assert_eq!(every.decision("saved_ios"), None);
    }

    #[test]
    fn add_to_contacts_is_off_until_turned_on() {
        assert!(!WorkspaceSettings::default().contacts_export_ios);
        let read = |body: &str| serde_json::from_str::<UpdateWorkspaceSettings>(body).expect(body);
        let left_out = read(r#"{"expected_version": 1}"#);
        assert_eq!(left_out.contacts_export_ios, None);
        let on = read(r#"{"contacts_export_ios": true, "expected_version": 1}"#);
        assert_eq!(
            on.contacts_export_ios,
            Some(Some(serde_json::Value::Bool(true)))
        );
        let reset = read(r#"{"contacts_export_ios": null, "expected_version": 1}"#);
        assert_eq!(reset.contacts_export_ios, Some(None));
        assert!(contacts_export_change(Some(&serde_json::json!(true))).expect("on"));
        assert!(!contacts_export_change(Some(&serde_json::json!(false))).expect("off"));
        // Null is the default, which is off.
        assert!(!contacts_export_change(None).expect("default"));
    }

    #[test]
    fn a_malformed_add_to_contacts_change_is_refused() {
        for bad in [
            serde_json::json!("true"),
            serde_json::json!(1),
            serde_json::json!(0),
            serde_json::json!({"ios": true}),
            serde_json::json!([true]),
        ] {
            match contacts_export_change(Some(&bad)) {
                Err(ObjectError::Validation(issues)) => {
                    assert_eq!(issues.len(), 1, "{bad}");
                    assert_eq!(issues[0].field, "contacts_export_ios");
                    assert_eq!(issues[0].code, "settings.contacts_export_ios_invalid");
                }
                other => panic!("{bad}: {other:?}"),
            }
        }
    }

    #[test]
    fn a_malformed_address_lookup_change_is_refused() {
        for bad in [
            serde_json::json!({}),
            serde_json::json!(true),
            serde_json::json!("ios"),
            serde_json::json!(["ios"]),
            serde_json::json!({"windows": true}),
            serde_json::json!({"IOS": true}),
            serde_json::json!({"ios": "true"}),
            serde_json::json!({"ios": 1}),
            serde_json::json!({"ios": true, "mars": false}),
            serde_json::json!({"saved_ios": "yes"}),
            serde_json::json!({"saved_web": true}),
        ] {
            match AddressLookup::changed(AddressLookup::default(), Some(&bad)) {
                Err(ObjectError::Validation(issues)) => {
                    assert_eq!(issues.len(), 1, "{bad}");
                    assert_eq!(issues[0].field, "address_lookup");
                    assert_eq!(issues[0].code, "settings.address_lookup_invalid");
                }
                other => panic!("{bad}: {other:?}"),
            }
        }
    }
}
