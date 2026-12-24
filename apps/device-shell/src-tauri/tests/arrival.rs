//! The arrival prompt's routes (ADR 0041 §13) with a phone standing in for
//! the native half: off until the member turns it on, the phone asked for
//! the position permission only then, nothing watched once it is off, and
//! a device without the native half says "not available".

use device_shell::arrival::{self, Arrivals, Circles};
use device_shell::{Asset, Shell};
use http::Request;
use platform_device::app::{
    AppSettings, Browser, Controller, LoopbackRedirects, MemoryVault, Services,
};
use platform_device::arrival::{AskedPlaces, Circle};
use platform_device::MemoryKeys;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

struct NoBrowser;

impl Browser for NoBrowser {
    fn open(&self, _url: &str) -> Result<(), String> {
        Err("no browser in tests".into())
    }
}

/// A phone that records what it is handed and answers what the member
/// allows.
struct Phone {
    allowed: Mutex<device_arrival::Location>,
    asked: Mutex<usize>,
    handed: Mutex<Vec<device_arrival::Watching>>,
    /// What the phone keeps of the places it asked about, as the native
    /// half does: each list makes it hold only what is watched.
    places: Mutex<AskedPlaces>,
    /// How many times more the phone fails to make it follow a list.
    failing: Mutex<usize>,
    /// While held by a test, the permission question is on screen.
    question: Mutex<()>,
}

impl Phone {
    fn new(allowed: device_arrival::Location) -> Arc<Self> {
        Arc::new(Self {
            allowed: Mutex::new(allowed),
            asked: Mutex::new(0),
            handed: Mutex::new(Vec::new()),
            places: Mutex::new(AskedPlaces::default()),
            failing: Mutex::new(0),
            question: Mutex::new(()),
        })
    }

    fn permission_now(&self) -> device_arrival::Permission {
        device_arrival::Permission {
            location: *self.allowed.lock().expect("allowed"),
            notifications: true,
        }
    }

    fn last(&self) -> Option<device_arrival::Watching> {
        self.handed.lock().expect("handed").last().cloned()
    }
}

impl Circles for Phone {
    fn watch(
        &self,
        watching: &device_arrival::Watching,
    ) -> Result<(), device_arrival::ArrivalError> {
        self.handed.lock().expect("handed").push(watching.clone());
        let circles: Vec<Circle> = watching.circles.iter().map(circle_of).collect();
        let mut places = self.places.lock().expect("places");
        let mut follows = places.clone();
        follows.watched(&circles);
        let mut failing = self.failing.lock().expect("failing");
        if follows != *places && *failing > 0 {
            // The circles are as the list says; what was asked is not.
            *failing -= 1;
            return Err(device_arrival::ArrivalError::Platform(
                "what was asked could not be forgotten".into(),
            ));
        }
        *places = follows;
        Ok(())
    }

    fn permission(&self) -> Result<device_arrival::Permission, device_arrival::ArrivalError> {
        Ok(self.permission_now())
    }

    fn request(&self) -> Result<device_arrival::Permission, device_arrival::ArrivalError> {
        *self.asked.lock().expect("asked") += 1;
        let _answered = self.question.lock().expect("question");
        Ok(self.permission_now())
    }
}

/// The circle the phone reads from what it was handed.
fn circle_of(handed: &device_arrival::Circle) -> Circle {
    let parts: Vec<&str> = handed.id.split('.').collect();
    let number = |index: usize| parts[index].parse::<i64>().expect("a number");
    Circle {
        token: parts[0].to_owned(),
        latitude: handed.latitude,
        longitude: handed.longitude,
        radius_m: 150,
        not_before: number(1),
        not_after: number(2),
        starts: number(4),
        prompt: 0,
    }
}

fn controller(directory: &std::path::Path) -> Arc<Controller> {
    Controller::new(
        directory.join("workspaces"),
        AppSettings {
            redirect_uri: "http://127.0.0.1:47185/callback".into(),
            device_name: "Test".into(),
            platform: "ios".into(),
        },
        Services {
            vault: Arc::new(MemoryVault::default()),
            keys: Arc::new(MemoryKeys::new()),
            local_workspaces: Arc::new(platform_device::app::MemoryLocalWorkspaces::default()),
            local_keys: Arc::new(platform_device::app::MemoryLocalKeys::default()),
            backup_keys: Arc::new(platform_device::backup::MemoryBackupKeys::default()),
            backup_folders: Arc::new(platform_device::auto_backup::NoBackupFolders),
            browser: Arc::new(NoBrowser),
            redirects: Arc::new(
                LoopbackRedirects::new("http://127.0.0.1:47185/callback").expect("loopback"),
            ),
        },
    )
}

fn shell(directory: &std::path::Path, phone: Option<Arc<Phone>>) -> Shell {
    let assets = HashMap::from([(
        "/index.html".to_owned(),
        Asset {
            bytes: b"<div id=\"root\"></div>".to_vec(),
            mime_type: "text/html".into(),
        },
    )]);
    let shell = Shell::new(
        controller(directory),
        Arc::new(assets),
        directory.join("demonstration"),
    );
    match phone {
        Some(phone) => {
            // As the app starts the plugin: its grant, then its lists.
            let handle = arrival::declaration()
                .and_then(|declaration| shell.controller().grant(&declaration).arrival())
                .expect("granted");
            let circles: Arc<dyn Circles> = phone;
            tokio::spawn(arrival::follow(
                handle,
                circles.clone(),
                shell.controller().clone(),
            ));
            shell.with_arrival(Arrivals::new(Some(circles)))
        }
        None => shell,
    }
}

async fn call(shell: &Shell, method: &str, path: &str, body: Option<Value>) -> (u16, Value) {
    let mut request = Request::builder()
        .method(method)
        .uri(format!("limiara://localhost{path}"));
    if body.is_some() {
        request = request.header("content-type", "application/json");
    }
    let bytes = body
        .map(|body| serde_json::to_vec(&body).expect("body"))
        .unwrap_or_default();
    let response = shell.respond(request.body(bytes).expect("request")).await;
    (
        response.status().as_u16(),
        serde_json::from_slice(response.body()).unwrap_or(Value::Null),
    )
}

/// What the phone was last handed, once it has `count` circles.
async fn handed(phone: &Phone, count: usize) -> device_arrival::Watching {
    for _ in 0..400 {
        if let Some(last) = phone.last().filter(|last| last.circles.len() == count) {
            return last;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    panic!(
        "the phone was never handed {count} circles: {:?}",
        phone.last()
    );
}

#[tokio::test]
async fn a_device_without_the_native_half_says_not_available() {
    let directory = tempfile::tempdir().expect("dir");
    let shell = shell(directory.path(), None);
    let (status, state) = call(&shell, "GET", arrival::ARRIVAL_PATH, None).await;
    assert_eq!((status, &state), (200, &json!({"available": false})));
    let (status, refused) = call(
        &shell,
        "PUT",
        arrival::ARRIVAL_PATH,
        Some(json!({"enabled": true})),
    )
    .await;
    assert_eq!(status, 503, "{refused}");
    assert_eq!(refused["code"], "arrival.unavailable");
    let (status, refused) = call(&shell, "GET", arrival::ARRIVAL_PROMPT_PATH, None).await;
    assert_eq!(status, 503, "{refused}");
    assert_eq!(refused["code"], "arrival.unavailable");
    // Nothing was turned on behind it.
    assert!(!shell.controller().arrival_settings().on);
    shell.controller().shut_down().await;
}

#[tokio::test]
async fn the_member_turns_it_on_and_off_and_the_phone_is_asked_only_then() {
    let directory = tempfile::tempdir().expect("dir");
    let phone = Phone::new(device_arrival::Location::Denied);
    let shell = shell(directory.path(), Some(phone.clone()));
    shell.controller().resume().await;

    // No workspace: nothing to turn on, and the phone is not asked.
    let (status, refused) = call(
        &shell,
        "PUT",
        arrival::ARRIVAL_PATH,
        Some(json!({"enabled": true})),
    )
    .await;
    assert_eq!(status, 409, "{refused}");
    assert_eq!(refused["code"], "arrival.no_workspace");
    assert_eq!(*phone.asked.lock().expect("asked"), 0);

    let local = shell
        .controller()
        .create_local_with("Tuga", "Ada", &["platform.fieldservice".to_owned()])
        .await
        .expect("created");
    // Off until the member turns it on; reading the state asks nothing.
    let (status, state) = call(&shell, "GET", arrival::ARRIVAL_PATH, None).await;
    assert_eq!(status, 200, "{state}");
    assert_eq!(state["available"], true);
    assert_eq!(state["enabled"], false);
    assert_eq!(state["radius_m"], 150);
    assert_eq!(
        (&state["radius_min_m"], &state["radius_max_m"]),
        (&json!(50), &json!(500))
    );
    assert_eq!(state["location"], "denied");
    assert_eq!(*phone.asked.lock().expect("asked"), 0);

    // The phone refuses the position: it stays off.
    let (status, refused) = call(
        &shell,
        "PUT",
        arrival::ARRIVAL_PATH,
        Some(json!({"enabled": true, "language": "pt-PT"})),
    )
    .await;
    assert_eq!(status, 403, "{refused}");
    assert_eq!(refused["code"], "arrival.location_denied");
    assert_eq!(*phone.asked.lock().expect("asked"), 1);
    assert!(!shell.controller().arrival_settings().on);

    // Anything else than the three fields, or a radius outside its
    // limits, is refused.
    for (body, code) in [
        (json!({"enabled": true, "latitude": 1}), "arrival.invalid"),
        (json!({"radius_m": 49}), "arrival.radius_invalid"),
        (json!({"radius_m": 501}), "arrival.radius_invalid"),
        (json!({"language": "../x"}), "arrival.invalid"),
    ] {
        let (status, refused) = call(&shell, "PUT", arrival::ARRIVAL_PATH, Some(body)).await;
        assert_eq!(status, 400, "{refused}");
        assert_eq!(refused["code"], code);
    }

    // A visit of now, through the bridge.
    let base = format!("/api/v1/workspaces/{}/objects", local.id);
    let (status, job) = call(
        &shell,
        "POST",
        &format!("{base}/platform.fieldservice:job/records"),
        Some(json!({"name": "Boiler job"})),
    )
    .await;
    assert_eq!(status, 201, "{job}");
    let now = chrono::Utc::now();
    let (status, visit) = call(
        &shell,
        "POST",
        &format!("{base}/platform.fieldservice:visit/records"),
        Some(json!({
            "name": "Boiler",
            "platform.fieldservice:job": job["id"],
            "platform.fieldservice:address": {
                "line1": "Rua das Flores 12", "locality": "Lisboa", "country": "PT",
                "latitude": 38.7101, "longitude": -9.1427,
            },
            "platform.fieldservice:scheduled_start": now.to_rfc3339(),
            "platform.fieldservice:scheduled_end": (now + chrono::Duration::hours(1)).to_rfc3339(),
        })),
    )
    .await;
    assert_eq!(status, 201, "{visit}");

    // Allowed while the app is open: on, in the member's language.
    *phone.allowed.lock().expect("allowed") = device_arrival::Location::WhenInUse;
    let (status, state) = call(
        &shell,
        "PUT",
        arrival::ARRIVAL_PATH,
        Some(json!({"enabled": true, "language": "pt-PT", "radius_m": 200})),
    )
    .await;
    assert_eq!(status, 200, "{state}");
    assert_eq!(state["enabled"], true);
    assert_eq!(state["offered"], true);
    assert_eq!(state["location"], "when_in_use");
    assert_eq!(state["radius_m"], 200);
    assert_eq!(state["watched"], 1);
    let list = handed(&phone, 1).await;
    assert_eq!(list.circles[0].radius, 200.0);
    assert_eq!(
        list.questions[0].text,
        "Vai começar o seu próximo trabalho?"
    );
    assert_eq!(list.questions[0].accept, "Começar trabalho");
    assert_eq!(list.questions[0].decline, "Agora não");
    // The phone holds an id, a centre and a radius: no name, no record.
    let text = serde_json::to_string(&list).expect("json");
    for private in [
        "Boiler",
        "Rua das Flores",
        visit["id"].as_str().expect("id"),
    ] {
        assert!(!text.contains(private), "{text}");
    }

    // Entering the circle with the app open: the page is given the
    // question and the record, and starts it through the bridge.
    let token = list.circles[0]
        .id
        .split('.')
        .next()
        .expect("token")
        .to_owned();
    shell
        .controller()
        .local_services()
        .arrival()
        .report(&token, false);
    let (status, prompt) = call(&shell, "GET", arrival::ARRIVAL_PROMPT_PATH, None).await;
    assert_eq!(status, 200, "{prompt}");
    assert_eq!(prompt["accepted"], false);
    assert_eq!(prompt["question_here"], "Vai começar um trabalho aqui?");
    assert_eq!(prompt["records"][0]["name"], "Boiler");
    assert_eq!(prompt["records"][0]["action"], "start");
    let (status, started) = call(
        &shell,
        "POST",
        &format!(
            "{base}/platform.fieldservice:visit/records/{}/quick-actions/start",
            prompt["records"][0]["id"].as_str().expect("id")
        ),
        Some(json!({"expected_version": prompt["records"][0]["version"]})),
    )
    .await;
    assert_eq!(status, 200, "{started}");
    // The shell's own write hook renews the list: the circle is gone.
    assert!(handed(&phone, 0).await.questions.is_empty());

    // Turned off: the phone is handed an empty list, and nothing is asked.
    let (status, state) = call(
        &shell,
        "PUT",
        arrival::ARRIVAL_PATH,
        Some(json!({"enabled": false})),
    )
    .await;
    assert_eq!(status, 200, "{state}");
    assert_eq!(
        (&state["enabled"], &state["watched"]),
        (&json!(false), &json!(0))
    );
    assert_eq!(*phone.asked.lock().expect("asked"), 2);
    shell.controller().close_local().await;
    shell.controller().shut_down().await;
}

#[tokio::test]
async fn a_list_the_phone_could_not_forget_by_is_handed_again() {
    let directory = tempfile::tempdir().expect("dir");
    let phone = Phone::new(device_arrival::Location::Always);
    let shell = shell(directory.path(), Some(phone.clone()));
    shell.controller().resume().await;
    let local = shell
        .controller()
        .create_local_with("Tuga", "Ada", &["platform.fieldservice".to_owned()])
        .await
        .expect("created");
    let base = format!("/api/v1/workspaces/{}/objects", local.id);
    let (status, job) = call(
        &shell,
        "POST",
        &format!("{base}/platform.fieldservice:job/records"),
        Some(json!({"name": "Boiler job"})),
    )
    .await;
    assert_eq!(status, 201, "{job}");
    let now = chrono::Utc::now();
    let (status, visit) = call(
        &shell,
        "POST",
        &format!("{base}/platform.fieldservice:visit/records"),
        Some(json!({
            "name": "Boiler",
            "platform.fieldservice:job": job["id"],
            "platform.fieldservice:address": {
                "line1": "Rua das Flores 12", "locality": "Lisboa", "country": "PT",
                "latitude": 38.7101, "longitude": -9.1427,
            },
            "platform.fieldservice:scheduled_start": now.to_rfc3339(),
            "platform.fieldservice:scheduled_end": (now + chrono::Duration::hours(1)).to_rfc3339(),
        })),
    )
    .await;
    assert_eq!(status, 201, "{visit}");
    let (status, state) = call(
        &shell,
        "PUT",
        arrival::ARRIVAL_PATH,
        Some(json!({"enabled": true})),
    )
    .await;
    assert_eq!(status, 200, "{state}");
    let list = handed(&phone, 1).await;
    // The phone asked about the place, and keeps that.
    let circle = circle_of(&list.circles[0]);
    assert!(phone
        .places
        .lock()
        .expect("places")
        .enters(&circle, now.timestamp()));

    // Turned off, but the phone fails once to forget what it asked: it
    // says so, and is handed the empty list again until it has.
    *phone.failing.lock().expect("failing") = 1;
    let (status, state) = call(
        &shell,
        "PUT",
        arrival::ARRIVAL_PATH,
        Some(json!({"enabled": false})),
    )
    .await;
    assert_eq!(status, 200, "{state}");
    handed(&phone, 0).await;
    let forgotten = tokio::time::timeout(Duration::from_secs(30), async {
        while !phone.places.lock().expect("places").is_empty() {
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    })
    .await;
    assert!(
        forgotten.is_ok(),
        "what was asked stayed after the prompt was turned off"
    );
    assert_eq!(*phone.failing.lock().expect("failing"), 0);
    shell.controller().close_local().await;
    shell.controller().shut_down().await;
}

/// The permission question can stay on screen while other things happen.
/// Its answer turns the prompt on only if the member still wants it, and
/// only in the workspace they were asked in.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_late_permission_answer_never_undoes_a_turn_off_or_reaches_another_workspace() {
    let directory = tempfile::tempdir().expect("dir");
    let phone = Phone::new(device_arrival::Location::Always);
    let shell = Arc::new(shell(directory.path(), Some(phone.clone())));
    let controller = shell.controller().clone();
    controller.resume().await;
    let plugins = ["platform.fieldservice".to_owned()];
    controller
        .create_local_with("Tuga", "Ada", &plugins)
        .await
        .expect("created");
    let turn_on = || {
        let shell = shell.clone();
        tokio::spawn(async move {
            call(
                &shell,
                "PUT",
                arrival::ARRIVAL_PATH,
                Some(json!({"enabled": true})),
            )
            .await
        })
    };
    let asked = |times: usize| {
        let phone = phone.clone();
        async move {
            while *phone.asked.lock().expect("asked") < times {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        }
    };
    // Holds the question on screen from a thread of its own, so no lock
    // is kept across an await.
    let on_screen = || {
        let phone = phone.clone();
        let (shown, is_shown) = std::sync::mpsc::channel();
        let (answer, answered) = std::sync::mpsc::channel::<()>();
        std::thread::spawn(move || {
            let _question = phone.question.lock().expect("question");
            shown.send(()).expect("shown");
            let _ = answered.recv();
        });
        is_shown.recv().expect("shown");
        answer
    };

    // Turned off while the question was on screen.
    let answer = on_screen();
    let asking = turn_on();
    asked(1).await;
    let (status, _) = call(
        &shell,
        "PUT",
        arrival::ARRIVAL_PATH,
        Some(json!({"enabled": false})),
    )
    .await;
    assert_eq!(status, 200);
    drop(answer);
    let (status, refused) = asking.await.expect("ran");
    assert_eq!(status, 409, "{refused}");
    assert!(!controller.arrival_settings().on);

    // A change of language meanwhile is no reason to refuse.
    let answer = on_screen();
    let asking = turn_on();
    asked(2).await;
    let (status, _) = call(
        &shell,
        "PUT",
        arrival::ARRIVAL_PATH,
        Some(json!({"language": "pt-PT"})),
    )
    .await;
    assert_eq!(status, 200);
    drop(answer);
    let (status, state) = asking.await.expect("ran");
    assert_eq!(status, 200, "{state}");
    let settings = controller.arrival_settings();
    assert!(settings.on);
    assert_eq!(settings.language.as_deref(), Some("pt-PT"));

    // Another workspace is open when the answer comes.
    let answer = on_screen();
    let asking = turn_on();
    asked(3).await;
    controller.close_local().await;
    let second = controller
        .create_local_with("Second", "Grace", &plugins)
        .await
        .expect("created");
    drop(answer);
    let (status, refused) = asking.await.expect("ran");
    assert_eq!(status, 409, "{refused}");
    assert_eq!(refused["code"], "arrival.no_workspace");
    assert!(!controller.arrival_settings().on);

    // The same workspace and member, closed and opened again: another
    // session, which nobody asked for this in.
    let answer = on_screen();
    let asking = turn_on();
    asked(4).await;
    controller.close_local().await;
    controller.open_local(second.id).await.expect("reopened");
    drop(answer);
    let (status, refused) = asking.await.expect("ran");
    assert_eq!(status, 409, "{refused}");
    assert_eq!(refused["code"], "arrival.no_workspace");
    assert!(!controller.arrival_settings().on);
    controller.shut_down().await;
}
