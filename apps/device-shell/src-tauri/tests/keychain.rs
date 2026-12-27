//! The desktop keychain adapter against the platform's real keychain (the
//! kernel keyring on Linux), under a service name of the test's own.

use device_shell::keychain::Keychain;
use platform_device::app::{
    DeviceProfile, ProfileMember, ProfileWorkspace, SessionVault, StoredSession,
};
use platform_device::DatabaseKeys;
use std::collections::BTreeSet;
use uuid::Uuid;

fn keychain() -> Keychain {
    Keychain::new(format!("app.limiara.shell.test-{}", Uuid::now_v7()))
}

#[tokio::test]
async fn the_session_is_kept_replaced_and_forgotten() {
    let keychain = keychain();
    assert!(keychain.load().await.expect("load").is_none());
    let mut session = StoredSession {
        server: "https://limiara.example.com".into(),
        refresh_token: "refresh-1".into(),
        offline_limit_seconds: 1_209_600,
        profile: DeviceProfile {
            device_id: Uuid::now_v7(),
            member: ProfileMember {
                id: Uuid::now_v7(),
                display_name: "Ada".into(),
                email: None,
                permissions: BTreeSet::new(),
                roles: BTreeSet::from(["Engineer".to_owned()]),
                role_ids: vec![Uuid::now_v7()],
            },
            workspace: ProfileWorkspace {
                id: Uuid::now_v7(),
                name: "Engines".into(),
            },
        },
        assistant: Default::default(),
        energy: Default::default(),
        arrival: Default::default(),
        activity: Default::default(),
        reminders: Default::default(),
        ways_from_here: false,
    };
    keychain.save(&session).await.expect("save");
    session.refresh_token = "refresh-2".into();
    keychain.save(&session).await.expect("rotate");
    let loaded = keychain.load().await.expect("load").expect("a session");
    assert_eq!(loaded.refresh_token, "refresh-2");
    assert_eq!(loaded.profile, session.profile);
    keychain.delete().await.expect("delete");
    assert!(keychain.load().await.expect("load").is_none());
}

#[tokio::test]
async fn a_workspace_key_is_created_once_and_destroyed() {
    let keychain = keychain();
    let workspace = Uuid::now_v7();
    let first = keychain.key(workspace).await.expect("key");
    let again = keychain.key(workspace).await.expect("key");
    assert_eq!(first.as_bytes(), again.as_bytes());
    let other = Uuid::now_v7();
    assert_ne!(
        keychain.key(other).await.expect("other").as_bytes(),
        first.as_bytes()
    );
    keychain.destroy(other).await.expect("cleanup");
    keychain.destroy(workspace).await.expect("destroy");
    let fresh = keychain.key(workspace).await.expect("fresh key");
    assert_ne!(fresh.as_bytes(), first.as_bytes());
    keychain.destroy(workspace).await.expect("cleanup");
}

/// Calls run at the same time, so they would spread over many threads: each
/// must find what was written last, and nothing once it is destroyed.
#[tokio::test]
async fn calls_at_the_same_time_agree_on_a_key() {
    let keychain = keychain();
    let workspace = Uuid::now_v7();
    let mut before = None;
    for round in 0..20 {
        let first = keychain.key(workspace).await.expect("key");
        let calls: Vec<_> = (0..16)
            .map(|_| {
                let keychain = keychain.clone();
                tokio::spawn(async move { keychain.key(workspace).await })
            })
            .collect();
        for call in calls {
            let found = call.await.expect("joined").expect("key");
            assert_eq!(found.as_bytes(), first.as_bytes(), "round {round}");
        }
        assert_ne!(before, Some(*first.as_bytes()), "round {round}");
        before = Some(*first.as_bytes());
        keychain.destroy(workspace).await.expect("destroy");
    }
}

/// Callers that find no key at the same time are all given the one that was
/// made, and a local workspace's key is made by one of them only.
#[tokio::test]
async fn a_key_asked_for_at_the_same_time_is_made_once() {
    use device_shell::keychain::LocalKeys;
    use platform_device::app::LocalKeyStore;
    let keychain = keychain();
    let local = LocalKeys(keychain.clone());
    for round in 0..20 {
        let workspace = Uuid::now_v7();
        let keys: Vec<_> = (0..16)
            .map(|_| {
                let keychain = keychain.clone();
                tokio::spawn(async move { keychain.key(workspace).await })
            })
            .collect();
        let mut given = BTreeSet::new();
        for key in keys {
            given.insert(*key.await.expect("joined").expect("key").as_bytes());
        }
        assert_eq!(given.len(), 1, "round {round}");
        keychain.destroy(workspace).await.expect("cleanup");

        let made: Vec<_> = (0..16)
            .map(|_| {
                let local = local.clone();
                tokio::spawn(async move { local.create(workspace).await })
            })
            .collect();
        let mut makers = 0;
        for one in made {
            makers += usize::from(one.await.expect("joined").is_ok());
        }
        assert_eq!(makers, 1, "round {round}");
        LocalKeyStore::destroy(&local, workspace)
            .await
            .expect("cleanup");
    }
}

/// The first thing a process asks for is found, though another process
/// stored it. The test runs itself again for each process.
#[cfg(target_os = "linux")]
#[tokio::test]
async fn a_key_is_still_there_after_a_restart() {
    const SERVICE: &str = "LIMIARA_TEST_KEYRING_SERVICE";
    const FOUND: &str = "the key is ";
    let workspace = Uuid::from_u128(0x0190_0000_0000_7000_8000_0000_0000_0001);
    if let Ok(service) = std::env::var(SERVICE) {
        let key = Keychain::new(service).key(workspace).await.expect("key");
        println!("{FOUND}{:?}", key.as_bytes());
        return;
    }
    let service = format!("app.limiara.shell.test-{}", Uuid::now_v7());
    let launch = || {
        let output = std::process::Command::new(std::env::current_exe().expect("this test"))
            .args(["--exact", "a_key_is_still_there_after_a_restart"])
            .arg("--nocapture")
            .env(SERVICE, &service)
            .output()
            .expect("launched");
        let text = String::from_utf8_lossy(&output.stdout).into_owned();
        text.lines()
            .find_map(|line| line.split_once(FOUND).map(|(_, key)| key.to_owned()))
            .expect("a key")
    };
    let (first, second) = (launch(), launch());
    let keychain = Keychain::new(service.clone());
    keychain.destroy(workspace).await.expect("cleanup");
    assert_eq!(first, second);
}
