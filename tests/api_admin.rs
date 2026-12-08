//! The persistence half of the enrollment model: what a pending record looks like on disk, and how
//! the store treats expired and corrupt records.
//!
//! The HTTP behaviour built on top of these records is `tests/api_setup.rs` (setup) and, from Task 4
//! on, the admin login/migration suites that reuse the same record type.

use one_go::admin::{
    clear_expired_pending, delete_pending, load_pending, store_pending, EnrollmentKind,
    PendingEnrollment, ENROLLMENT_TTL_SECS, PENDING_ENROLLMENT_KEY,
};
use one_go::store::Settings;
use one_go::{build_app_state_with, AppState};
use serde_json::json;

struct Fixture {
    state: AppState,
    _server: wiremock::MockServer,
    _dir: tempfile::TempDir,
}

impl Fixture {
    async fn new() -> Self {
        let server = wiremock::MockServer::start().await;
        let dir = tempfile::tempdir().expect("temp dir");
        let state = build_app_state_with(
            dir.path(),
            one_go::graph::OAuthEndpoints { base: server.uri() },
            server.uri(),
            100,
        )
        .expect("build app state");
        Self {
            state,
            _server: server,
            _dir: dir,
        }
    }
}

/// A setup record with the settings a first-run wizard would stage.
fn setup_record(now: i64) -> PendingEnrollment {
    PendingEnrollment {
        kind: EnrollmentKind::Setup,
        secret: one_go::admin::new_secret(),
        token_hash: one_go::admin::hash_token(b"secret", "token"),
        expires_at: now + ENROLLMENT_TTL_SECS,
        session_version: 0,
        settings: Some(Settings {
            client_id: "client-id".to_string(),
            ..Settings::default()
        }),
    }
}

/// The record shape is a contract with Tasks 4 and 5, which read the same key for migration, reset
/// and recovery. Pinning the JSON here means a field rename cannot silently break them.
#[test]
fn pending_enrollment_json_shape() {
    let record = PendingEnrollment {
        kind: EnrollmentKind::Migration,
        secret: "SECRET".to_string(),
        token_hash: "hash".to_string(),
        expires_at: 1_234,
        session_version: 7,
        settings: None,
    };
    let value = serde_json::to_value(&record).unwrap();
    assert_eq!(
        value,
        json!({
            "kind": "migration",
            "secret": "SECRET",
            "token_hash": "hash",
            "expires_at": 1234,
            "session_version": 7,
            "settings": null,
        })
    );
    assert_eq!(
        serde_json::from_value::<PendingEnrollment>(value).unwrap(),
        record
    );
}

/// Every kind the later tasks need, with the lowercase names the JSON uses.
#[test]
fn every_enrollment_kind_round_trips() {
    for (kind, name) in [
        (EnrollmentKind::Setup, "setup"),
        (EnrollmentKind::Migration, "migration"),
        (EnrollmentKind::Reset, "reset"),
        (EnrollmentKind::Recovery, "recovery"),
    ] {
        let encoded = serde_json::to_value(kind).unwrap();
        assert_eq!(encoded, json!(name), "{kind:?}");
        assert_eq!(
            serde_json::from_value::<EnrollmentKind>(encoded).unwrap(),
            kind
        );
    }
}

/// Only setup stages settings; migration/reset/recovery commit the settings the instance already has.
#[test]
fn only_setup_carries_settings() {
    let record = setup_record(one_go::web::api::unix_now());
    assert_eq!(record.kind, EnrollmentKind::Setup);
    assert!(record.settings.is_some());

    let other = PendingEnrollment {
        kind: EnrollmentKind::Recovery,
        settings: None,
        ..record
    };
    assert!(other.settings.is_none());
}

#[actix_web::test]
async fn a_pending_record_round_trips_through_the_store() {
    let f = Fixture::new().await;
    assert_eq!(load_pending(&f.state.store).unwrap(), None);

    let record = setup_record(one_go::web::api::unix_now());
    store_pending(&f.state.store, &record).expect("store the record");
    assert_eq!(load_pending(&f.state.store).unwrap(), Some(record.clone()));

    // The raw value is the JSON of the record, under the one key the design names (spec §5.1).
    let raw = f
        .state
        .store
        .get_str(PENDING_ENROLLMENT_KEY)
        .unwrap()
        .expect("the key is written");
    assert_eq!(
        serde_json::from_str::<PendingEnrollment>(&raw).unwrap(),
        record
    );

    delete_pending(&f.state.store).expect("delete");
    assert_eq!(load_pending(&f.state.store).unwrap(), None);
}

/// An expired record is removed by the read itself, so a later caller cannot mistake a stale record
/// for a live enrollment — and so the key does not linger until someone happens to write again.
#[actix_web::test]
async fn an_expired_record_is_removed_when_it_is_read() {
    let f = Fixture::new().await;
    let record = PendingEnrollment {
        expires_at: one_go::web::api::unix_now() - 1,
        ..setup_record(one_go::web::api::unix_now())
    };
    store_pending(&f.state.store, &record).expect("store an expired record");
    assert!(f
        .state
        .store
        .get_str(PENDING_ENROLLMENT_KEY)
        .unwrap()
        .is_some());

    assert_eq!(load_pending(&f.state.store).unwrap(), None);
    assert!(
        f.state
            .store
            .get_str(PENDING_ENROLLMENT_KEY)
            .unwrap()
            .is_none(),
        "the expired record must be gone, not merely reported as absent"
    );
}

/// A record that does not decode is treated as absent rather than as a 500: the enrollment route has
/// to stay reachable so the owner can start again, and a corrupt byte must not wedge the install.
#[actix_web::test]
async fn a_corrupt_record_is_absent_not_fatal() {
    let f = Fixture::new().await;
    f.state
        .store
        .set_str(PENDING_ENROLLMENT_KEY, "{ not json")
        .expect("corrupt the record");
    assert_eq!(load_pending(&f.state.store).unwrap(), None);

    // A record of the right shape but the wrong kind name is corrupt in the same way.
    f.state
        .store
        .set_str(
            PENDING_ENROLLMENT_KEY,
            r#"{"kind":"nope","secret":"S","token_hash":"h","expires_at":99,"session_version":0,"settings":null}"#,
        )
        .expect("corrupt the kind");
    assert_eq!(load_pending(&f.state.store).unwrap(), None);
}

/// The cleanup helper is also called on the write path, so a start cannot be blocked by a record that
/// has already expired but was never read.
#[actix_web::test]
async fn clear_expired_pending_removes_only_expired_records() {
    let f = Fixture::new().await;
    let live = setup_record(one_go::web::api::unix_now());
    store_pending(&f.state.store, &live).unwrap();
    assert!(!clear_expired_pending(&f.state.store).unwrap());
    assert_eq!(load_pending(&f.state.store).unwrap(), Some(live));

    store_pending(
        &f.state.store,
        &PendingEnrollment {
            expires_at: one_go::web::api::unix_now() - 1,
            ..setup_record(one_go::web::api::unix_now())
        },
    )
    .unwrap();
    assert!(clear_expired_pending(&f.state.store).unwrap());
    assert_eq!(load_pending(&f.state.store).unwrap(), None);
    // Idempotent: nothing pending is not an error.
    assert!(!clear_expired_pending(&f.state.store).unwrap());
}
