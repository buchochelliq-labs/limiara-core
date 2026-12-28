//! The carried plugins' own packages: what each manifest declares, and that
//! the registry accepts it. They need no store.

use plugin_contract::objects::ObjectFieldType;
use plugin_contract::{Manifest, PluginDistribution, StorageBackend};
use plugin_registry::{discover, RegistryPolicy};
use std::path::Path;

#[test]
fn the_sales_plugin_declares_leads_and_opportunities_on_paths() {
    use plugin_contract::objects::ObjectOptionOutcome::{Negative, Open, Positive};
    let manifest = Manifest::parse_toml(include_str!("../../../plugins/sales/plugin.toml"))
        .expect("the Sales manifest parses");
    assert_eq!(manifest.id, "platform.sales");
    assert_eq!(
        manifest.supply_chain.distribution,
        Some(PluginDistribution::CoreOob)
    );
    let names: Vec<_> = manifest.objects.iter().map(|o| o.name.as_str()).collect();
    assert_eq!(names, ["lead", "opportunity"]);
    let (lead, opportunity) = (&manifest.objects[0], &manifest.objects[1]);
    assert_eq!(lead.key_prefix, "led");
    assert_eq!(opportunity.key_prefix, "opp");
    // Each object's path is a single-value picklist with closing values
    // (ADR 0037 §1).
    assert_eq!(lead.path_field.as_deref(), Some("status"));
    assert_eq!(opportunity.path_field.as_deref(), Some("stage"));
    let options = |object: &plugin_contract::objects::ObjectDecl, name: &str| {
        object
            .fields
            .iter()
            .find(|field| field.name == name)
            .expect("path field")
            .options
            .iter()
            .map(|option| (option.value.clone(), option.outcome, option.weight))
            .collect::<Vec<_>>()
    };
    let status = options(lead, "status");
    assert_eq!(status.first().map(|o| o.0.as_str()), Some("new"));
    assert!(status.contains(&("qualified".into(), Positive, None)));
    assert!(status.contains(&("unqualified".into(), Negative, None)));
    assert_eq!(
        options(opportunity, "stage"),
        [
            ("prospecting".into(), Open, Some(10)),
            ("qualification".into(), Open, Some(20)),
            ("needs_analysis".into(), Open, Some(40)),
            ("proposal".into(), Open, Some(60)),
            ("negotiation".into(), Open, Some(80)),
            ("closed_won".into(), Positive, Some(100)),
            ("closed_lost".into(), Negative, Some(0)),
        ]
    );
    let close_date = opportunity
        .fields
        .iter()
        .find(|field| field.name == "close_date")
        .expect("close date");
    assert!(close_date.required);
    assert_eq!(close_date.field_type, ObjectFieldType::Date);
    // Its reports (ADR 0037 §5).
    assert_eq!(
        manifest
            .reports
            .iter()
            .map(|report| report.name.as_str())
            .collect::<Vec<_>>(),
        [
            "open_pipeline_by_stage",
            "open_pipeline_by_forecast_category",
            "won_this_year",
            "leads_by_source"
        ]
    );
    // Its app (ADR 0041 §6): leads, opportunities, the board and reports.
    assert_eq!(manifest.apps.len(), 1);
    let app = &manifest.apps[0];
    assert_eq!(
        (app.name.as_str(), app.label.as_str(), app.icon.as_str()),
        ("sales", "Sales", "sales")
    );
    assert_eq!(
        app.items
            .iter()
            .filter_map(|item| item.resolve(&manifest.id))
            .collect::<Vec<_>>(),
        [
            plugin_contract::AppItem::Object {
                api_name: "platform.sales:lead".into(),
                view: None
            },
            plugin_contract::AppItem::Object {
                api_name: "platform.sales:opportunity".into(),
                view: None
            },
            plugin_contract::AppItem::Object {
                api_name: "platform.sales:opportunity".into(),
                view: Some(plugin_contract::AppViewDecl::Board)
            },
            plugin_contract::AppItem::Report {
                plugin: "platform.sales".into(),
                name: "open_pipeline_by_stage".into()
            },
            plugin_contract::AppItem::ReportsPage,
        ]
    );
    // Probability follows the stage through a starting automation.
    assert!(lead.automations.is_empty());
    let [probability] = opportunity.automations.as_slice() else {
        panic!("one starting automation");
    };
    assert_eq!(probability.name, "probability_from_stage");
    assert_eq!(
        probability.trigger,
        plugin_contract::objects::ObjectAutomationTrigger::CreateOrUpdate
    );
    assert_eq!(probability.set.len(), 1);
    assert_eq!(probability.set[0].field, "probability");
    assert_eq!(
        probability.set[0].formula,
        "PICKLISTWEIGHT(platform.sales:stage)"
    );
    // Stored manifests are JSON and read back unchanged.
    let round_trip: Manifest =
        serde_json::from_value(serde_json::to_value(&manifest).expect("json"))
            .expect("stored manifests read back");
    assert_eq!(round_trip.objects, manifest.objects);
}

#[test]
fn the_field_service_plugin_declares_requests_jobs_visits_and_checklists() {
    use plugin_contract::objects::ObjectOptionOutcome::{Negative, Open, Positive};
    use plugin_contract::objects::{
        ObjectDataClassification, ObjectDeleteBehaviour, ObjectSharingDecl,
    };
    let manifest = Manifest::parse_toml(include_str!("../../../plugins/field-service/plugin.toml"))
        .expect("the Field Service manifest parses");
    assert_eq!(manifest.id, "platform.fieldservice");
    assert_eq!(
        manifest.supply_chain.distribution,
        Some(PluginDistribution::CoreOob)
    );
    // Contacts is optional: the request's customer waits for a
    // workspace's people and organisations to be in service.
    assert!(manifest.dependencies.is_empty());
    assert!(manifest
        .optional_dependencies
        .contains_key("platform.contacts"));
    let names: Vec<_> = manifest.objects.iter().map(|o| o.name.as_str()).collect();
    assert_eq!(names, ["request", "job", "visit", "checklist_item"]);
    let object = |name: &str| {
        manifest
            .objects
            .iter()
            .find(|object| object.name == name)
            .expect("object")
    };
    let field = |object_name: &str, name: &str| {
        object(object_name)
            .fields
            .iter()
            .find(|field| field.name == name)
            .expect("field")
    };
    let expectations = [
        ("request", "req", ObjectSharingDecl::Read, Some("status")),
        ("job", "job", ObjectSharingDecl::Read, Some("status")),
        ("visit", "vis", ObjectSharingDecl::Private, Some("status")),
        ("checklist_item", "chk", ObjectSharingDecl::Private, None),
    ];
    for (name, prefix, sharing, path) in expectations {
        let declared = object(name);
        assert_eq!(declared.key_prefix, prefix);
        assert_eq!(declared.sharing_model, Some(sharing), "{name}");
        assert_eq!(declared.path_field.as_deref(), path, "{name}");
        assert_eq!(declared.track_history, Some(true), "{name}");
        // Only visits are scheduled (ADR 0041 §4).
        let calendar = (name == "visit").then_some(("scheduled_start", "scheduled_end"));
        assert_eq!(
            declared
                .calendar_start
                .as_deref()
                .zip(declared.calendar_end.as_deref()),
            calendar,
            "{name}"
        );
    }
    let path = |name: &str| {
        field(name, "status")
            .options
            .iter()
            .map(|option| (option.value.clone(), option.outcome))
            .collect::<Vec<_>>()
    };
    assert_eq!(
        path("request"),
        [
            ("new".into(), Open),
            ("assessing".into(), Open),
            ("converted".into(), Positive),
            ("declined".into(), Negative),
        ]
    );
    assert_eq!(
        path("job"),
        [
            ("unscheduled".into(), Open),
            ("scheduled".into(), Open),
            ("in_progress".into(), Open),
            ("done".into(), Positive),
            ("cancelled".into(), Negative),
        ]
    );
    assert_eq!(
        path("visit"),
        [
            ("scheduled".into(), Open),
            ("on_the_way".into(), Open),
            ("in_progress".into(), Open),
            ("done".into(), Positive),
            ("cancelled".into(), Negative),
        ]
    );
    // A visit belongs to a job and is placed on the calendar by its start.
    let job = field("visit", "job");
    assert_eq!(job.field_type, ObjectFieldType::Lookup);
    assert!(job.required);
    assert_eq!(job.delete_behaviour, Some(ObjectDeleteBehaviour::Restrict));
    let start = field("visit", "scheduled_start");
    assert_eq!(start.field_type, ObjectFieldType::DateTime);
    assert!(start.required && start.indexed);
    assert_eq!(
        field("checklist_item", "visit").reference_object.as_deref(),
        Some("platform.fieldservice:visit")
    );
    // Interim, until ADR 0045's accounts and contacts: a request's
    // customer is one of Contacts' people or organisations.
    let customer = field("request", "customer");
    assert_eq!(customer.field_type, ObjectFieldType::RelatedTo);
    assert_eq!(
        customer.reference_objects,
        ["platform.contacts:person", "platform.contacts:organisation"]
    );
    let step = &manifest.guided_creates[0].steps[0];
    assert_eq!(step.name, "customer");
    assert_eq!(step.objects, customer.reference_objects);
    assert_eq!(
        step.sets.get("customer").map(String::as_str),
        Some("@{customer.id}")
    );
    assert_eq!(step.fallback_fields, ["client_name", "client_phone"]);
    // Client details, addresses and the notes written about the work
    // are personal data (ADR 0041 §13).
    for (object, name) in [
        ("request", "client_name"),
        ("request", "client_phone"),
        ("request", "address"),
        ("job", "client_name"),
        ("job", "client_phone"),
        ("job", "site_address"),
        ("job", "instructions"),
        ("visit", "address"),
        ("visit", "completion_notes"),
    ] {
        let declared = field(object, name);
        assert_eq!(
            declared.data_classification,
            Some(ObjectDataClassification::Personal),
            "{object}.{name}"
        );
        assert!(declared.purpose.is_some(), "{object}.{name}");
    }
    assert_eq!(
        field("job", "site_address").field_type,
        ObjectFieldType::Address
    );
    assert_eq!(
        manifest
            .reports
            .iter()
            .map(|report| report.name.as_str())
            .collect::<Vec<_>>(),
        [
            "visits_by_status_this_week",
            "jobs_done_this_month",
            "requests_by_source",
            "unscheduled_jobs"
        ]
    );
    let automations = |name: &str| {
        object(name)
            .automations
            .iter()
            .map(|automation| (automation.name.as_str(), automation.set[0].field.as_str()))
            .collect::<Vec<_>>()
    };
    assert_eq!(
        automations("request"),
        [("converted_at_on_convert", "converted_at")]
    );
    assert_eq!(
        automations("job"),
        [("completed_at_on_done", "completed_at")]
    );
    assert_eq!(
        automations("visit"),
        [
            ("set_off_at_on_the_way", "set_off_at"),
            ("started_at_on_start", "started_at"),
            ("finished_at_on_done", "finished_at")
        ]
    );
    let round_trip: Manifest =
        serde_json::from_value(serde_json::to_value(&manifest).expect("json"))
            .expect("stored manifests read back");
    assert_eq!(round_trip.objects, manifest.objects);
}

#[test]
fn the_activities_plugin_names_the_sales_objects_its_records_may_be_about() {
    let manifest = Manifest::parse_toml(include_str!("../../../plugins/activities/plugin.toml"))
        .expect("the Activities manifest parses");
    assert_eq!(
        manifest
            .optional_dependencies
            .keys()
            .map(String::as_str)
            .collect::<Vec<_>>(),
        ["platform.contacts", "platform.sales"]
    );
    let names: Vec<_> = manifest.objects.iter().map(|o| o.name.as_str()).collect();
    assert_eq!(names, ["task", "event"]);
    for object in &manifest.objects {
        for (name, expected) in [
            (
                "who",
                &["platform.sales:lead", "platform.contacts:person"][..],
            ),
            (
                "related_to",
                &[
                    "platform.sales:opportunity",
                    "platform.contacts:person",
                    "platform.contacts:organisation",
                ],
            ),
        ] {
            let field = object
                .fields
                .iter()
                .find(|field| field.name == name)
                .expect("related-to field");
            // Sales' objects join once Sales is enabled (ADR 0035 G18), and
            // Contacts' once they are engine objects (ADR 0035 §7).
            assert_eq!(field.reference_objects, expected, "{}.{name}", object.name);
        }
    }
}

#[test]
fn the_carried_packages_pass_the_core_policy_on_both_backends() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    // Discovered beside the plugins they are carried with.
    let paths = ["contacts", "activities", "sales", "field-service", "themes"]
        .map(|plugin| root.join("plugins").join(plugin).join("plugin.toml"));
    for backend in [StorageBackend::Postgres, StorageBackend::Sqlite] {
        let report = discover(
            &paths,
            &RegistryPolicy {
                reserved_namespaces: vec!["platform".into()],
                trusted_core_repositories: vec![
                    "https://github.com/buchochelliq-labs/limiara-core".into(),
                ],
                trusted_provenance_hosts: vec!["github.com".into()],
                storage_backend: backend,
            },
        );
        assert!(report.failures.is_empty(), "{:?}", report.failures);
        let ids: Vec<_> = report
            .accepted
            .iter()
            .map(|plugin| plugin.manifest.id.as_str())
            .collect();
        assert!(ids.contains(&"platform.sales"), "{ids:?}");
        assert!(ids.contains(&"platform.fieldservice"), "{ids:?}");
        assert!(ids.contains(&"platform.themes"), "{ids:?}");
    }
}

/// The first-party themes (ADR 0047 §10): Tuga, Mãe and Avó, keeping
/// their Portuguese names, each passing the validator by day and at night.
#[test]
fn the_first_party_themes_plugin_declares_its_six_themes() {
    let manifest = Manifest::parse_toml(include_str!("../../../plugins/themes/plugin.toml"))
        .expect("the themes plugin is valid");
    assert_eq!(manifest.id, "platform.themes");
    assert!(manifest.objects.is_empty());
    let themes: Vec<(&str, &str)> = manifest
        .themes
        .iter()
        .map(|theme| (theme.name.as_str(), theme.label.as_str()))
        .collect();
    assert_eq!(
        themes,
        [
            ("tuga", "Tuga"),
            ("mae", "Mãe"),
            ("avo", "Avó"),
            ("hi_vis", "Hi-vis"),
            ("azulejo", "Azulejo"),
            ("night_shift", "Night shift")
        ]
    );
    let ornaments: Vec<&str> = manifest
        .themes
        .iter()
        .map(|theme| theme.ornament.as_str())
        .collect();
    assert_eq!(
        ornaments,
        ["flag", "petals", "stitch", "stripes", "tiles", "rings"]
    );
    // Each passes the validator, contrast included, by day and at night.
    for theme in &manifest.themes {
        assert_eq!(
            plugin_contract::themes::validate_theme(theme),
            Ok(()),
            "{}",
            theme.name
        );
    }
}

#[test]
fn the_first_party_themes_plugin_offers_its_six_themes() {
    let manifest = Manifest::parse_toml(include_str!("../../../plugins/themes/plugin.toml"))
        .expect("the themes plugin");
    let block = platform_objects_http::theme_contributions(&[&manifest], None, None);
    let ids: Vec<&str> = block["offered"]
        .as_array()
        .expect("a list")
        .iter()
        .filter_map(|theme| theme["id"].as_str())
        .collect();
    assert_eq!(
        ids,
        [
            "platform.themes:tuga",
            "platform.themes:mae",
            "platform.themes:avo",
            "platform.themes:hi_vis",
            "platform.themes:azulejo",
            "platform.themes:night_shift"
        ]
    );
    assert_eq!(block["default"], "original");
}
