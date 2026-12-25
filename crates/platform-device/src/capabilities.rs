//! Local-only runtime capabilities (ADR 0024 §6, ADR 0034 §9): what a
//! native plugin may reach of the shell's own services. A plugin declares
//! them; the shell grants them when it builds the plugin, and hands it a
//! handle only for what it declared. Nothing is ambient: the change feed
//! and the route context have no other way in, and the web view has none
//! at all.
//!
//! These are not user permissions, which the engine checks for the member,
//! and they grant nothing in the workspace: a plugin holding one still
//! reads records only through the engine as the member. Of them,
//! `device.arrival` needs an OS permission (location), which the phone asks
//! the member for when they turn the arrival prompt on, and `device.map`
//! asks for it only to show them where they are.
//!
//! In a local workspace (ADR 0024, "Standalone workspaces") the change
//! feed, the route context and the assistant stay closed. `device.arrival`
//! works there as with a server (ADR 0041 §13, ADR 0054 §2): it reads no
//! record and reaches no network, only the circles the member's own
//! opt-in on this device made the shell compute. Their centres come from
//! the member's records, so the capability is the shell's own
//! ([`LocalCapability::shell_only`]): a plugin an app adds cannot hold it.
//! `device.activity` (ADR 0054 §2) is the same: it works in a local
//! workspace after the member's opt-in on this device, it carries a label,
//! a start time and a token and never a record, and it is the shell's own,
//! since what it shows comes from the member's records and a tap it
//! reports is taken as the member's. `device.notices` is the same again:
//! it carries a text, a time and an id each, and never a record.
//! `device.map` (ADR 0041 §10) works in a local workspace too: it carries,
//! only while the member has the map open, a number, a label and a place
//! for each pin the shell read as them, and no record's id. It asks the
//! OS for the member's location only when they tap to see it on the map,
//! and what the OS answers stays in the native map.

use crate::activity::{ActivityHandle, ActivityService};
use crate::arrival::{ArrivalHandle, ArrivalService};
use crate::assistant::confirm::{AssistantClock, SystemClock};
use crate::assistant::{AssistantBridge, AssistantService};
use crate::feed::{ChangeSubscription, ReplicaFeed};
use crate::maps::{MapHandle, MapService};
use crate::positions::PositionService;
use crate::reminders::{ReminderHandle, ReminderService};
use crate::route::{RouteContext, RouteSubscription};
use std::collections::BTreeSet;
use std::fmt;
use std::str::FromStr;

/// One local-only capability.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum LocalCapability {
    /// `device.replica_changes`: subscribe to the replica change feed.
    ReplicaChanges,
    /// `device.route_context`: read the route the web shell shows.
    RouteContext,
    /// `device.assistant`: call the assistant bridge (ADR 0034), which
    /// consumes the feed and the route context itself.
    Assistant,
    /// `device.arrival`: the circles the phone watches for the arrival
    /// prompt (ADR 0041 §13), and saying one was entered or answered. It
    /// reads no record; the circles' centres come from the member's
    /// records, and an answer it reports is taken as the member's, so only
    /// the shell's own plugin holds it.
    Arrival,
    /// `device.activity`: the activity in progress the phone shows on its
    /// lock screen (ADR 0054 §2), and saying it was tapped. It reads no
    /// record; what it shows comes from the member's records, so only the
    /// shell's own plugin holds it.
    Activity,
    /// `device.notices`: the notices the phone shows at a time of their
    /// own (ADR 0054 §2), and saying one was tapped. It reads no record;
    /// which there are comes from the member's records, so only the
    /// shell's own plugin holds it.
    Notices,
    /// `device.map`: the pins the phone draws on its own map while a page
    /// shows one (ADR 0041 §10), and saying one was tapped. It reads no
    /// record; names and places come from the member's records, so only
    /// the shell's own plugin holds it.
    Map,
}

impl LocalCapability {
    pub const ALL: [Self; 7] = [
        Self::ReplicaChanges,
        Self::RouteContext,
        Self::Assistant,
        Self::Arrival,
        Self::Activity,
        Self::Notices,
        Self::Map,
    ];

    /// Whether only the shell's own plugins may declare the capability:
    /// the shell refuses it in a plugin an app adds.
    pub fn shell_only(self) -> bool {
        matches!(
            self,
            Self::Arrival | Self::Activity | Self::Notices | Self::Map
        )
    }

    /// The capability's stable name.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::ReplicaChanges => "device.replica_changes",
            Self::RouteContext => "device.route_context",
            Self::Assistant => "device.assistant",
            Self::Arrival => "device.arrival",
            Self::Activity => "device.activity",
            Self::Notices => "device.notices",
            Self::Map => "device.map",
        }
    }
}

impl fmt::Display for LocalCapability {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.as_str())
    }
}

impl FromStr for LocalCapability {
    type Err = CapabilityError;

    fn from_str(name: &str) -> Result<Self, Self::Err> {
        Self::ALL
            .into_iter()
            .find(|capability| capability.as_str() == name)
            .ok_or_else(|| CapabilityError::Unknown(name.to_owned()))
    }
}

/// Why a declaration or a handle was refused.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum CapabilityError {
    /// The declaration names a capability the shell does not offer.
    #[error("`{0}` is not a local capability")]
    Unknown(String),
    /// The declaration names no plugin.
    #[error("a plugin declaration names its plugin")]
    PluginUnnamed,
    /// The plugin asked for a handle it did not declare.
    #[error("the plugin `{plugin}` did not declare `{capability}`")]
    NotGranted {
        plugin: String,
        capability: LocalCapability,
    },
}

impl CapabilityError {
    /// The stable error code.
    pub fn code(&self) -> &'static str {
        match self {
            Self::Unknown(_) => "device.capability_unknown",
            Self::PluginUnnamed => "device.capability_invalid",
            Self::NotGranted { .. } => "device.capability_not_granted",
        }
    }
}

/// What a native plugin declares: its name and the local capabilities it
/// uses.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PluginDeclaration {
    plugin: String,
    capabilities: BTreeSet<LocalCapability>,
}

impl PluginDeclaration {
    /// A declaration from the plugin's own list of capability names. An
    /// unknown name refuses the whole declaration, so a typo never leaves a
    /// plugin quietly without what it needs, and nothing new is granted by
    /// spelling.
    pub fn new(plugin: &str, capabilities: &[&str]) -> Result<Self, CapabilityError> {
        if plugin.trim().is_empty() {
            return Err(CapabilityError::PluginUnnamed);
        }
        Ok(Self {
            plugin: plugin.to_owned(),
            capabilities: capabilities
                .iter()
                .map(|name| name.parse())
                .collect::<Result<_, _>>()?,
        })
    }

    pub fn plugin(&self) -> &str {
        &self.plugin
    }

    pub fn capabilities(&self) -> &BTreeSet<LocalCapability> {
        &self.capabilities
    }
}

/// The shell's services that local capabilities reach. The controller
/// owns them for the app's lifetime.
#[derive(Debug, Clone)]
pub struct LocalServices {
    feed: ReplicaFeed,
    routes: RouteContext,
    assistant: AssistantService,
    arrival: ArrivalService,
    activity: ActivityService,
    reminders: ReminderService,
    maps: MapService,
    positions: PositionService,
}

impl Default for LocalServices {
    fn default() -> Self {
        Self::new(ReplicaFeed::default(), RouteContext::default())
    }
}

impl LocalServices {
    /// Services with no assistant: the desktop's.
    pub fn new(feed: ReplicaFeed, routes: RouteContext) -> Self {
        Self::with_assistant(feed, routes, None, std::sync::Arc::new(SystemClock))
    }

    /// Services on a platform with `assistant` (Siri on iOS, Gemini on
    /// Android): the assistant bridge accepts calls naming only it.
    /// `clock` times confirmations; the shell passes [`SystemClock`].
    pub fn with_assistant(
        feed: ReplicaFeed,
        routes: RouteContext,
        assistant: Option<platform_objects::Assistant>,
        clock: std::sync::Arc<dyn AssistantClock>,
    ) -> Self {
        let assistant = AssistantService::new(feed.clone(), routes.clone(), assistant, clock);
        let positions = PositionService::default();
        let (arrival, maps) = (ArrivalService::default(), MapService::default());
        arrival.attach(&positions);
        maps.attach(&positions);
        Self {
            feed,
            routes,
            assistant,
            arrival,
            activity: ActivityService::default(),
            reminders: ReminderService::default(),
            maps,
            positions,
        }
    }

    /// The services with `activity` in place of the default activity
    /// service, for tests that set its clock.
    pub fn with_activity(mut self, activity: ActivityService) -> Self {
        self.activity = activity;
        self
    }

    /// The activity in progress's service (ADR 0054): opened and closed
    /// with the workspace, a local one included, with the member's device
    /// setting.
    pub fn activity(&self) -> &ActivityService {
        &self.activity
    }

    /// The reminders' service (ADR 0054 §5): opened and closed with the
    /// workspace, a local one included, with the member's device setting.
    pub fn reminders(&self) -> &ReminderService {
        &self.reminders
    }

    /// The map's service (ADR 0041 §10): opened and closed with the
    /// workspace, a local one included.
    pub fn maps(&self) -> &MapService {
        &self.maps
    }

    /// Where addresses without coordinates are (ADR 0046 §4.4), for the map
    /// and the arrival prompt: opened and closed with the workspace, a local
    /// one included.
    pub fn positions(&self) -> &PositionService {
        &self.positions
    }

    /// The services with `arrival` in place of the default arrival
    /// service, for tests that set its clock.
    pub fn with_arrival(mut self, arrival: ArrivalService) -> Self {
        arrival.attach(&self.positions);
        self.arrival = arrival;
        self
    }

    /// The arrival prompt's service (ADR 0041 §13): opened and closed with
    /// the workspace, a local one included, with the member's device
    /// setting.
    pub fn arrival(&self) -> &ArrivalService {
        &self.arrival
    }

    pub fn feed(&self) -> &ReplicaFeed {
        &self.feed
    }

    pub fn routes(&self) -> &RouteContext {
        &self.routes
    }

    /// The shell's side of the assistant bridge: opened and closed with
    /// the workspace, with the member's device setting.
    pub fn assistant(&self) -> &AssistantService {
        &self.assistant
    }

    /// The handles a plugin gets: exactly what it declared. The shell
    /// grants them once, when it builds the plugin, so they outlive any one
    /// workspace. A local workspace gives the feed, the route context and
    /// the assistant nothing: its host feeds no changes, reports no route
    /// and never opens the assistant (ADR 0024, "Standalone workspaces").
    /// The arrival handle works there too, once its member turned the
    /// prompt on: it carries circles and tokens, never a record. So does
    /// the activity handle, once its member turned an activity on: it
    /// carries a label, a start time and a token. And so does the notices
    /// handle, once its member turned a reminder on: it carries texts,
    /// times and ids made of a token. And so does the map handle, while the
    /// member has a map open: it carries numbers, labels and places.
    pub fn grant(&self, declaration: &PluginDeclaration) -> PluginGrant {
        let declared = |capability| declaration.capabilities.contains(&capability);
        PluginGrant {
            plugin: declaration.plugin.clone(),
            feed: declared(LocalCapability::ReplicaChanges).then(|| self.feed.clone()),
            routes: declared(LocalCapability::RouteContext).then(|| self.routes.clone()),
            assistant: declared(LocalCapability::Assistant)
                .then(|| self.assistant.bridge_for(&declaration.plugin)),
            arrival: declared(LocalCapability::Arrival).then(|| self.arrival.clone()),
            activity: declared(LocalCapability::Activity).then(|| self.activity.clone()),
            reminders: declared(LocalCapability::Notices).then(|| self.reminders.clone()),
            maps: declared(LocalCapability::Map).then(|| self.maps.clone()),
        }
    }
}

/// What the shell granted one plugin. Each subscription is checked
/// against the declaration before it is handed out.
#[derive(Debug, Clone)]
pub struct PluginGrant {
    plugin: String,
    feed: Option<ReplicaFeed>,
    routes: Option<RouteContext>,
    assistant: Option<AssistantBridge>,
    arrival: Option<ArrivalService>,
    activity: Option<ActivityService>,
    reminders: Option<ReminderService>,
    maps: Option<MapService>,
}

impl PluginGrant {
    pub fn plugin(&self) -> &str {
        &self.plugin
    }

    /// Whether the plugin holds `capability`.
    pub fn holds(&self, capability: LocalCapability) -> bool {
        match capability {
            LocalCapability::ReplicaChanges => self.feed.is_some(),
            LocalCapability::RouteContext => self.routes.is_some(),
            LocalCapability::Assistant => self.assistant.is_some(),
            LocalCapability::Arrival => self.arrival.is_some(),
            LocalCapability::Activity => self.activity.is_some(),
            LocalCapability::Notices => self.reminders.is_some(),
            LocalCapability::Map => self.maps.is_some(),
        }
    }

    /// The assistant bridge (`device.assistant`).
    pub fn assistant(&self) -> Result<AssistantBridge, CapabilityError> {
        self.assistant
            .clone()
            .ok_or_else(|| self.refused(LocalCapability::Assistant))
    }

    /// The arrival prompt's circles and reports (`device.arrival`).
    pub fn arrival(&self) -> Result<ArrivalHandle, CapabilityError> {
        self.arrival
            .clone()
            .map(ArrivalHandle::new)
            .ok_or_else(|| self.refused(LocalCapability::Arrival))
    }

    /// What the phone shows as in progress, and its taps
    /// (`device.activity`).
    pub fn activity(&self) -> Result<ActivityHandle, CapabilityError> {
        self.activity
            .clone()
            .map(ActivityHandle::new)
            .ok_or_else(|| self.refused(LocalCapability::Activity))
    }

    /// The notices the phone holds, and their taps (`device.notices`).
    pub fn notices(&self) -> Result<ReminderHandle, CapabilityError> {
        self.reminders
            .clone()
            .map(ReminderHandle::new)
            .ok_or_else(|| self.refused(LocalCapability::Notices))
    }

    /// What the phone draws on its map, and its taps (`device.map`).
    pub fn map(&self) -> Result<MapHandle, CapabilityError> {
        self.maps
            .clone()
            .map(MapHandle::new)
            .ok_or_else(|| self.refused(LocalCapability::Map))
    }

    /// Subscribes to the replica change feed (`device.replica_changes`).
    pub fn replica_changes(&self) -> Result<ChangeSubscription, CapabilityError> {
        self.feed
            .as_ref()
            .map(ReplicaFeed::subscribe)
            .ok_or_else(|| self.refused(LocalCapability::ReplicaChanges))
    }

    /// Subscribes to the route context (`device.route_context`).
    pub fn route_context(&self) -> Result<RouteSubscription, CapabilityError> {
        self.routes
            .as_ref()
            .map(RouteContext::subscribe)
            .ok_or_else(|| self.refused(LocalCapability::RouteContext))
    }

    fn refused(&self, capability: LocalCapability) -> CapabilityError {
        CapabilityError::NotGranted {
            plugin: self.plugin.clone(),
            capability,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn capabilities_have_stable_names() {
        for capability in LocalCapability::ALL {
            assert_eq!(capability.as_str().parse(), Ok(capability));
        }
        assert_eq!(
            LocalCapability::ReplicaChanges.as_str(),
            "device.replica_changes"
        );
        assert_eq!(
            LocalCapability::RouteContext.as_str(),
            "device.route_context"
        );
        assert_eq!(LocalCapability::Arrival.as_str(), "device.arrival");
        assert_eq!(LocalCapability::Activity.as_str(), "device.activity");
        assert_eq!(LocalCapability::Notices.as_str(), "device.notices");
        assert_eq!(LocalCapability::Map.as_str(), "device.map");
        // What comes from the member's records is kept to the shell's own
        // plugins: the arrival prompt's circles, the activity in progress,
        // the reminders and the map's pins.
        for capability in LocalCapability::ALL {
            assert_eq!(
                capability.shell_only(),
                matches!(
                    capability,
                    LocalCapability::Arrival
                        | LocalCapability::Activity
                        | LocalCapability::Notices
                        | LocalCapability::Map
                )
            );
        }
    }

    #[test]
    fn a_declaration_names_only_known_capabilities() {
        let declared = PluginDeclaration::new("device-route-probe", &["device.route_context"])
            .expect("declaration");
        assert_eq!(declared.plugin(), "device-route-probe");
        assert_eq!(
            declared.capabilities(),
            &BTreeSet::from([LocalCapability::RouteContext])
        );
        for unknown in ["device.camera", "assistant", "replica_changes", ""] {
            let error = PluginDeclaration::new("probe", &[unknown]).expect_err(unknown);
            assert_eq!(error.code(), "device.capability_unknown");
        }
        assert_eq!(
            PluginDeclaration::new(" ", &[]).map_err(|error| error.code()),
            Err("device.capability_invalid")
        );
    }

    #[test]
    fn a_plugin_gets_only_what_it_declared() {
        let services = LocalServices::default();
        let routes_only = services.grant(
            &PluginDeclaration::new("probe", &["device.route_context"]).expect("declaration"),
        );
        assert!(routes_only.route_context().is_ok());
        assert!(routes_only.holds(LocalCapability::RouteContext));
        assert!(!routes_only.holds(LocalCapability::ReplicaChanges));
        let refused = routes_only.replica_changes().expect_err("not declared");
        assert_eq!(refused.code(), "device.capability_not_granted");
        assert_eq!(
            refused,
            CapabilityError::NotGranted {
                plugin: "probe".into(),
                capability: LocalCapability::ReplicaChanges
            }
        );

        let nothing = services.grant(&PluginDeclaration::new("bare", &[]).expect("declaration"));
        assert!(nothing.replica_changes().is_err());
        assert!(nothing.route_context().is_err());
        assert_eq!(
            nothing
                .assistant()
                .map(|_| ())
                .map_err(|error| error.code()),
            Err("device.capability_not_granted")
        );
        let assistant = services
            .grant(&PluginDeclaration::new("siri", &["device.assistant"]).expect("declaration"));
        assert_eq!(
            assistant
                .assistant()
                .map(|bridge| bridge.plugin().to_owned()),
            Ok("siri".into())
        );
        assert!(assistant.replica_changes().is_err());

        let both = services.grant(
            &PluginDeclaration::new("index", &["device.replica_changes", "device.route_context"])
                .expect("declaration"),
        );
        assert!(both.replica_changes().is_ok());
        assert!(both.route_context().is_ok());
        assert!(!both.holds(LocalCapability::Assistant));
        // The arrival prompt's circles go only to who declared them.
        assert_eq!(
            both.arrival().map(|_| ()).map_err(|error| error.code()),
            Err("device.capability_not_granted")
        );
        let arrival = services
            .grant(&PluginDeclaration::new("circles", &["device.arrival"]).expect("declaration"));
        assert!(arrival.arrival().is_ok());
        assert!(arrival.replica_changes().is_err() && arrival.route_context().is_err());
        assert!(arrival.assistant().is_err());
        // Nor does what the lock screen shows.
        assert_eq!(
            arrival.activity().map(|_| ()).map_err(|error| error.code()),
            Err("device.capability_not_granted")
        );
        let activity = services
            .grant(&PluginDeclaration::new("notices", &["device.activity"]).expect("declaration"));
        assert!(activity.activity().is_ok() && activity.holds(LocalCapability::Activity));
        assert!(activity.arrival().is_err() && activity.replica_changes().is_err());
        assert_eq!(
            activity.notices().map(|_| ()).map_err(|error| error.code()),
            Err("device.capability_not_granted")
        );
        let notices = services
            .grant(&PluginDeclaration::new("notices", &["device.notices"]).expect("declaration"));
        assert!(notices.notices().is_ok() && notices.holds(LocalCapability::Notices));
        assert!(notices.activity().is_err() && notices.replica_changes().is_err());
        // Nor what a map draws.
        assert_eq!(
            notices.map().map(|_| ()).map_err(|error| error.code()),
            Err("device.capability_not_granted")
        );
        let map =
            services.grant(&PluginDeclaration::new("maps", &["device.map"]).expect("declaration"));
        assert!(map.map().is_ok() && map.holds(LocalCapability::Map));
        assert!(map.arrival().is_err() && map.replica_changes().is_err());
    }
}
