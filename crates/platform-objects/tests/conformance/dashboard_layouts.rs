//! Members' own arrangements of an app's Today on every backend (ADR 0048
//! §5, §6): each member keeps and reads only their own, the engine checks
//! the shape and limits, and every change is audited.

use super::dashboard_cards::manifest;
use super::{caller, context, service};
use platform_objects::*;
use plugin_contract::Manifest;
use std::sync::Arc;
use uuid::Uuid;

pub const APP: &str = "example.today:today";
const PLUGIN: &str = "example.today";

fn widget(id: &str, size: WidgetSize) -> LayoutWidget {
    LayoutWidget {
        id: id.to_owned(),
        size,
    }
}

fn layout(widgets: Vec<LayoutWidget>, hidden: &[&str]) -> PutDashboardLayout {
    PutDashboardLayout {
        widgets,
        hidden: hidden.iter().map(|id| (*id).to_owned()).collect(),
    }
}

fn invalid<T: std::fmt::Debug>(outcome: Result<T, ObjectError>) {
    match outcome {
        Err(ObjectError::Validation(issues)) => {
            assert!(issues
                .iter()
                .all(|issue| issue.code == DASHBOARD_LAYOUT_INVALID));
        }
        other => panic!("expected an invalid arrangement: {other:?}"),
    }
}

/// Returns how many arrangements were kept or reset, each of which left
/// one audit entry and one event.
pub async fn run(store: Arc<dyn ObjectStore>, tenant: Uuid) -> i64 {
    let mut changes = 0;
    let manifest = manifest();
    let plugins: [&Manifest; 1] = [&manifest];
    let ana_id = Uuid::now_v7();
    let ana = service(&store, caller(tenant, ana_id, &[], &[]));
    let bob = service(&store, caller(tenant, Uuid::now_v7(), &[], &[]));

    // No arrangement until one is kept: the app's own applies.
    assert_eq!(
        ana.dashboard_layout(&plugins, APP).await.expect("none yet"),
        None
    );

    // Any member keeps their own, with sizes and hidden widgets.
    let kept = ana
        .put_dashboard_layout(
            &plugins,
            APP,
            layout(
                vec![
                    widget("example.today:open_visits", WidgetSize::Small),
                    widget("example.today:my_visits", WidgetSize::Large),
                ],
                &["example.today:all_visits"],
            ),
            context(),
        )
        .await
        .expect("kept");
    changes += 1;
    let read = ana
        .dashboard_layout(&plugins, APP)
        .await
        .expect("read")
        .expect("ana's arrangement");
    assert_eq!(read.widgets, kept.widgets);
    assert_eq!(read.hidden, ["example.today:all_visits"]);
    assert_eq!(read.app_id, APP);

    // Keeping another replaces it, whole.
    ana.put_dashboard_layout(
        &plugins,
        APP,
        layout(
            vec![widget("example.today:my_visits", WidgetSize::Medium)],
            &[],
        ),
        context(),
    )
    .await
    .expect("replaced");
    changes += 1;
    let read = ana
        .dashboard_layout(&plugins, APP)
        .await
        .expect("read")
        .expect("ana's arrangement");
    assert_eq!(
        read.widgets,
        [widget("example.today:my_visits", WidgetSize::Medium)]
    );
    assert!(read.hidden.is_empty());

    // Each member's is their own: Bob sees none of Ana's, and his does not
    // change hers.
    assert_eq!(
        bob.dashboard_layout(&plugins, APP).await.expect("bob"),
        None
    );
    bob.put_dashboard_layout(
        &plugins,
        APP,
        layout(vec![], &["example.today:my_visits"]),
        context(),
    )
    .await
    .expect("bob's");
    changes += 1;
    assert_eq!(
        ana.dashboard_layout(&plugins, APP)
            .await
            .expect("ana")
            .expect("still hers")
            .widgets,
        [widget("example.today:my_visits", WidgetSize::Medium)]
    );

    // The shape and limits are the engine's to check.
    invalid(
        ana.put_dashboard_layout(
            &plugins,
            APP,
            layout(
                vec![
                    widget("example.today:my_visits", WidgetSize::Small),
                    widget("example.today:my_visits", WidgetSize::Large),
                ],
                &[],
            ),
            context(),
        )
        .await,
    );
    invalid(
        ana.put_dashboard_layout(
            &plugins,
            APP,
            layout(
                (0..=MAX_LAYOUT_WIDGETS)
                    .map(|index| widget(&format!("card_{index}"), WidgetSize::Small))
                    .collect(),
                &[],
            ),
            context(),
        )
        .await,
    );
    invalid(
        ana.put_dashboard_layout(
            &plugins,
            APP,
            layout(vec![widget("", WidgetSize::Small)], &[]),
            context(),
        )
        .await,
    );
    invalid(
        ana.put_dashboard_layout(
            &plugins,
            APP,
            layout(
                vec![widget(
                    &"x".repeat(MAX_LAYOUT_WIDGET_ID + 1),
                    WidgetSize::Small,
                )],
                &[],
            ),
            context(),
        )
        .await,
    );
    invalid(
        ana.put_dashboard_layout(&plugins, APP, layout(vec![], &["a", "a"]), context())
            .await,
    );

    // Only an app of a plugin the workspace has.
    assert!(matches!(
        ana.dashboard_layout(&plugins, "example.today:elsewhere")
            .await,
        Err(ObjectError::NotFound)
    ));
    assert!(matches!(
        ana.put_dashboard_layout(&plugins, "nowhere:today", layout(vec![], &[]), context())
            .await,
        Err(ObjectError::NotFound)
    ));
    assert!(matches!(
        ana.dashboard_layout(&[], APP).await,
        Err(ObjectError::NotFound)
    ));

    // A plugin installer arranges nothing, as no one's member.
    let installer = service(
        &store,
        ObjectCaller::plugin_installer(tenant, ana_id, PLUGIN),
    );
    assert!(matches!(
        installer
            .put_dashboard_layout(&plugins, APP, layout(vec![], &[]), context())
            .await,
        Err(ObjectError::PermissionDenied)
    ));

    // Reset forgets it, back to the app's own; resetting none leaves no
    // evidence.
    assert!(ana
        .reset_dashboard_layout(&plugins, APP, context())
        .await
        .expect("reset"));
    changes += 1;
    assert_eq!(
        ana.dashboard_layout(&plugins, APP).await.expect("gone"),
        None
    );
    assert!(!ana
        .reset_dashboard_layout(&plugins, APP, context())
        .await
        .expect("nothing to reset"));
    // Bob's is untouched.
    assert_eq!(
        bob.dashboard_layout(&plugins, APP)
            .await
            .expect("bob")
            .expect("his")
            .hidden,
        ["example.today:my_visits"]
    );
    changes
}
