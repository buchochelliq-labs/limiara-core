//! Workspace settings the engine keeps: the workspace's time zone
//! (ADR 0045 E2), in which `TODAY` and the other relative dates of queries,
//! lookup filters and formulas are worked out.
//!
//! A workspace that has chosen none uses the system's time zone: the
//! server's on the server, the device's on a device replica.

use chrono::{DateTime, Duration, LocalResult, NaiveDate, SubsecRound, TimeZone, Utc};
use chrono_tz::Tz;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::events::Change;
use crate::store::ObjectTx;
use crate::{MutationContext, ObjectError, ObjectService};

/// The longest IANA time zone name accepted.
const TIME_ZONE_MAX: usize = 64;

/// A workspace's settings. Version 0, without a change time, is the
/// default no administrator has changed.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct WorkspaceSettings {
    /// An IANA time zone name (`Europe/Lisbon`); `None` uses the system's.
    pub time_zone: Option<String>,
    /// The theme members see until they choose one (ADR 0047 §8): a theme
    /// id; `None` is the built-in theme. It is kept when its plugin is
    /// disabled, and the built-in theme shows until it comes back.
    pub default_theme: Option<String>,
    pub version: i64,
    pub updated_at: Option<DateTime<Utc>>,
    pub updated_by: Option<Uuid>,
}

impl WorkspaceSettings {
    /// The workspace's country, from its time zone, in which phone numbers
    /// typed without their country code are read; `None` for a zone of no
    /// single country, such as UTC.
    pub fn country(&self) -> Option<&'static str> {
        crate::phone::country_of_zone(self.zone().name())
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
    pub expected_version: i64,
}

/// A field that is present, even as `null`, is `Some`.
fn given<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<Option<String>>, D::Error> {
    Option::<String>::deserialize(deserializer).map(Some)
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
    /// - A change that gives no setting is refused with
    ///   `settings.nothing_given`, and a stale version with
    ///   `records.version_conflict`.
    pub async fn update_workspace_settings(
        &self,
        input: UpdateWorkspaceSettings,
        context: MutationContext,
    ) -> Result<WorkspaceSettings, ObjectError> {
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
        if input.time_zone.is_none() && input.default_theme.is_none() {
            // Nothing to permit or refuse yet, so say what is missing only
            // to someone who could change a setting.
            if !self.caller().can_manage()
                && !self
                    .caller()
                    .has(crate::WORKSPACE_SETTINGS_MANAGE_PERMISSION)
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
                    "choose a theme by its id, such as platform.themes:tuga",
                ))
            }
        };
        let mut tx = self.begin().await?;
        let previous = tx.workspace_settings().await?.unwrap_or_default();
        if previous.version != input.expected_version {
            return Err(ObjectError::VersionConflict);
        }
        let settings = WorkspaceSettings {
            time_zone: time_zone.unwrap_or_else(|| previous.time_zone.clone()),
            default_theme: default_theme.unwrap_or_else(|| previous.default_theme.clone()),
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

    /// Now, in the workspace's time zone.
    pub(crate) async fn clock(&self, tx: &mut dyn ObjectTx) -> Result<Clock, ObjectError> {
        let zone = tx
            .workspace_settings()
            .await?
            .map_or_else(system_time_zone, |settings| settings.zone());
        Ok(Clock::new(Utc::now(), zone))
    }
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
    }
}
