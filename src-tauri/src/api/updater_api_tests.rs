use super::desktop::{claim_release, mirror_url, with_mirror, Source};
use tauri_plugin_updater::Error as UpdateError;
use crate::db::system_db::SystemDatabase;

#[tokio::test]
async fn test_update_github_attempts_and_sticky_mirror() {
    use Source::{Github, Helper};
    let mut checks = Vec::new();
    let (source, _) = with_mirror(Github, |source| {
        checks.push(source);
        std::future::ready(match source {
            Github => Err(UpdateError::ReleaseNotFound),
            Helper => Ok(()),
        })
    }).await.unwrap();
    assert_eq!(checks, [Github, Github, Github, Helper]);
    let mut downloads = Vec::new();
    let error = with_mirror(source, |source| {
        downloads.push(source);
        std::future::ready(Err::<(), _>(UpdateError::Network("offline".into())))
    }).await.unwrap_err();
    assert_eq!(downloads, [Helper]);
    assert!(error.contains("offline"));
}

#[tokio::test]
async fn test_update_stops_on_up_to_date_or_signature_error() {
    for success_at in 1..=3 {
        let mut calls = 0;
        let (source, update) = with_mirror(Source::Github, |_| {
            calls += 1;
            std::future::ready(if calls == success_at {
                Ok(None::<()>)
            } else {
                Err(UpdateError::Network("timeout".into()))
            })
        }).await.unwrap();
        assert_eq!(calls, success_at);
        assert_eq!(source, Source::Github);
        assert!(update.is_none());
    }
    let mut calls = 0;
    let result = with_mirror(Source::Github, |_| {
        calls += 1;
        std::future::ready(Err::<(), _>(UpdateError::MissingSignedVersion))
    }).await;
    assert!(result.is_err());
    assert_eq!(calls, 1);
}

#[tokio::test]
async fn test_update_download_pins_checked_asset_after_three_failures() {
    let mut attempts = Vec::new();
    let url = "https://github.com/xieisabug/AIPP/releases/download/v1.12.1/Aipp.msi?x=1".parse().unwrap();
    let (_, url) = with_mirror(Source::Github, |source| {
        attempts.push(source);
        std::future::ready(match source {
            Source::Github => Err(UpdateError::Network("connection reset".into())),
            Source::Helper => mirror_url("1.12.1", &url),
        })
    }).await.unwrap();
    assert_eq!(attempts, [Source::Github, Source::Github, Source::Github, Source::Helper]);
    assert_eq!(url.as_str(), "https://aipp-helper.xiejingyang.com/updates/v1.12.1/Aipp.msi");
}

fn database() -> SystemDatabase {
    let db = SystemDatabase { conn: rusqlite::Connection::open_in_memory().unwrap() };
    db.create_tables().unwrap();
    db
}

#[test]
fn test_release_notice_existing_install_and_multiple_windows() {
    let mut db = database();
    assert!(claim_release(&mut db.conn, "1.10.0").unwrap());
    assert!(!claim_release(&mut db.conn, "1.10.0").unwrap());
    assert!(!claim_release(&mut db.conn, "1.10.2").unwrap());
    assert_eq!(db.get_config("app_release_seen").unwrap(), "1.10.2");
    assert!(!claim_release(&mut db.conn, "1.9.9").unwrap());
    assert_eq!(db.get_config("app_release_seen").unwrap(), "1.10.2");
}

#[test]
fn test_release_notice_compare_series_even_when_skipping_initial_release() {
    for (previous, current, expected) in [
        ("1.9.2", "1.10.3", true),
        ("1.10.2", "1.10.3", false),
        ("1.10.0", "1.10.3", false),
        ("1.9.2", "1.10.0", true),
        ("1.10.3", "2.0.4", true),
        ("1.10.3", "2.10.3", true),
    ] {
        let mut db = database();
        db.add_system_config("app_release_seen", previous).unwrap();
        assert_eq!(claim_release(&mut db.conn, current).unwrap(), expected, "{previous} -> {current}");
        assert!(!claim_release(&mut db.conn, current).unwrap());
    }
}

#[test]
fn test_release_notice_skip_fresh_install_until_upgrade() {
    let mut db = database();
    db.add_system_config("app_release_seen", "1.10.3").unwrap();
    assert!(!claim_release(&mut db.conn, "1.10.3").unwrap());
    assert!(!claim_release(&mut db.conn, "1.10.4").unwrap());
    assert!(claim_release(&mut db.conn, "2.0.0").unwrap());
}
