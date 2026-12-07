use super::*;

fn config(pairs: &[(&str, &str)]) -> Result<Config, ConfigError> {
    Config::from_lookup(|name| {
        pairs
            .iter()
            .find(|(key, _)| *key == name)
            .map(|(_, value)| (*value).to_owned())
    })
}

#[test]
fn listens_on_localhost_when_no_address_is_set() {
    let config = config(&[(DATABASE, "/data/tenport.db")]).unwrap();
    assert_eq!(config.listen, "127.0.0.1:8080".parse().unwrap());
    assert_eq!(config.database, PathBuf::from("/data/tenport.db"));
}

#[test]
fn reads_the_address_that_is_set() {
    let config = config(&[(LISTEN, "0.0.0.0:3000"), (DATABASE, "tenport.db")]).unwrap();
    assert_eq!(config.listen, "0.0.0.0:3000".parse().unwrap());
}

#[test]
fn refuses_a_missing_database() {
    assert_eq!(config(&[]), Err(ConfigError::Missing { name: DATABASE }));
}

#[test]
fn refuses_an_address_without_a_port() {
    assert_eq!(
        config(&[(LISTEN, "0.0.0.0"), (DATABASE, "tenport.db")]),
        Err(ConfigError::BadAddress {
            name: LISTEN,
            value: "0.0.0.0".to_owned()
        })
    );
}

#[test]
fn runs_use_the_mounted_template_and_namespace_tenbox_by_default() {
    let config = config(&[(DATABASE, "tenport.db")]).unwrap();
    assert_eq!(
        config.run_template,
        PathBuf::from("/etc/tenport/run-template")
    );
    assert_eq!(
        config.run_services,
        PathBuf::from("/etc/tenport/run-services")
    );
    assert_eq!(config.run_namespace, "tenbox");
    assert_eq!(config.box_image, "ghcr.io/enojen/tenbox-box:latest");
}

#[test]
fn reads_the_run_settings_that_are_set() {
    let config = config(&[
        (DATABASE, "tenport.db"),
        (RUN_TEMPLATE, "/t"),
        (RUN_SERVICES, "/s"),
        (RUN_NAMESPACE, "boxes"),
        (BOX_IMAGE, "box:1"),
    ])
    .unwrap();
    assert_eq!(config.run_template, PathBuf::from("/t"));
    assert_eq!(config.run_services, PathBuf::from("/s"));
    assert_eq!(config.run_namespace, "boxes");
    assert_eq!(config.box_image, "box:1");
}

#[test]
fn has_no_archive_bucket_when_none_of_its_names_is_set() {
    let config = config(&[(DATABASE, "tenport.db")]).unwrap();
    assert_eq!(config.task_archive_bucket, None);
}

#[test]
fn reads_the_archive_bucket_when_all_its_names_are_set() {
    let config = config(&[
        (DATABASE, "tenport.db"),
        (
            TASK_ARCHIVE_BUCKET,
            "https://objects.example.test/tenbox-test",
        ),
        (TASK_ARCHIVE_BUCKET_REGION, "hel1"),
        (TASK_ARCHIVE_BUCKET_KEY_FILE, "/bucket/key"),
        (TASK_ARCHIVE_BUCKET_SECRET_FILE, "/bucket/secret"),
    ])
    .unwrap();
    assert_eq!(
        config.task_archive_bucket,
        Some(TaskArchiveBucketConfig {
            url: "https://objects.example.test/tenbox-test".to_owned(),
            region: "hel1".to_owned(),
            key_file: PathBuf::from("/bucket/key"),
            secret_file: PathBuf::from("/bucket/secret"),
        })
    );
}

#[test]
fn refuses_an_archive_bucket_that_misses_one_of_its_names() {
    assert_eq!(
        config(&[
            (DATABASE, "tenport.db"),
            (
                TASK_ARCHIVE_BUCKET,
                "https://objects.example.test/tenbox-test"
            ),
            (TASK_ARCHIVE_BUCKET_REGION, "hel1"),
            (TASK_ARCHIVE_BUCKET_KEY_FILE, "/bucket/key"),
        ]),
        Err(ConfigError::Missing {
            name: TASK_ARCHIVE_BUCKET_SECRET_FILE
        })
    );
}

#[test]
fn reads_the_run_credential_key_file_when_it_is_set() {
    let unset = config(&[(DATABASE, "tenport.db")]).unwrap();
    let set = config(&[
        (DATABASE, "tenport.db"),
        (RUN_CREDENTIAL_KEY_FILE, "/run-credentials/key"),
    ])
    .unwrap();

    assert_eq!(unset.run_credential_key_file, None);
    assert_eq!(
        set.run_credential_key_file,
        Some(PathBuf::from("/run-credentials/key"))
    );
}

#[test]
fn reads_the_injector_token_and_the_github_app_when_they_are_set() {
    let config = config(&[
        (DATABASE, "tenport.db"),
        (INJECTOR_TOKEN_FILE, "/run-credentials/injector-token"),
        (GITHUB_APP_ID, "5669876"),
        (GITHUB_APP_KEY_FILE, "/github-app/key.pem"),
    ])
    .unwrap();

    assert_eq!(
        config.injector_token_file,
        Some(PathBuf::from("/run-credentials/injector-token"))
    );
    assert_eq!(config.github_app_id.as_deref(), Some("5669876"));
    assert_eq!(
        config.github_app_key_file,
        Some(PathBuf::from("/github-app/key.pem"))
    );
}

#[test]
fn has_no_github_webhook_secret_when_none_is_set() {
    let config = config(&[(DATABASE, "tenport.db")]).unwrap();
    assert_eq!(config.github_webhook_secret_file, None);
}

#[test]
fn reads_the_file_of_the_github_webhook_secret() {
    let config = config(&[
        (DATABASE, "tenport.db"),
        (GITHUB_WEBHOOK_SECRET_FILE, "/github/webhook-secret"),
    ])
    .unwrap();
    assert_eq!(
        config.github_webhook_secret_file,
        Some(PathBuf::from("/github/webhook-secret"))
    );
}

#[test]
fn buildkitd_is_the_statefulset_buildkitd_of_the_namespace_buildkit_idle_for_30_minutes_by_default()
{
    let config = config(&[(DATABASE, "tenport.db")]).unwrap();
    assert_eq!(config.buildkit_namespace, "buildkit");
    assert_eq!(config.buildkit_statefulset, "buildkitd");
    assert_eq!(config.buildkit_idle, Duration::from_secs(30 * 60));
}

#[test]
fn reads_the_buildkitd_settings_that_are_set() {
    let config = config(&[
        (DATABASE, "tenport.db"),
        (BUILDKIT_NAMESPACE, "builds"),
        (BUILDKIT_STATEFULSET, "daemon"),
        (BUILDKIT_IDLE_SECONDS, "90"),
    ])
    .unwrap();
    assert_eq!(config.buildkit_namespace, "builds");
    assert_eq!(config.buildkit_statefulset, "daemon");
    assert_eq!(config.buildkit_idle, Duration::from_secs(90));
}

#[test]
fn refuses_an_idle_time_that_is_not_a_number_of_seconds() {
    assert_eq!(
        config(&[(DATABASE, "tenport.db"), (BUILDKIT_IDLE_SECONDS, "soon")]),
        Err(ConfigError::BadSeconds {
            name: BUILDKIT_IDLE_SECONDS,
            value: "soon".to_owned()
        })
    );
}

const A_TOKEN: &str = "tbx_0000000000000000000000000000000000000000000000000000000000000001";

#[test]
fn is_in_production_mode_when_no_mode_is_set() {
    let config = config(&[(DATABASE, "tenport.db")]).unwrap();
    assert_eq!(config.mode, Mode::Production);
}

#[test]
fn reads_the_try_mode_with_its_token() {
    let config = config(&[
        (DATABASE, "tenport.db"),
        (MODE, "try"),
        (TRY_TOKEN, A_TOKEN),
    ])
    .unwrap();
    assert_eq!(
        config.mode,
        Mode::Try {
            token: Token::parse(A_TOKEN).unwrap()
        }
    );
}

#[test]
fn refuses_the_try_mode_without_a_token() {
    assert_eq!(
        config(&[(DATABASE, "tenport.db"), (MODE, "try")]),
        Err(ConfigError::Missing { name: TRY_TOKEN })
    );
}

#[test]
fn refuses_a_try_token_that_is_not_a_token() {
    assert!(matches!(
        config(&[
            (DATABASE, "tenport.db"),
            (MODE, "try"),
            (TRY_TOKEN, "secret")
        ]),
        Err(ConfigError::BadToken(_))
    ));
}

#[test]
fn refuses_an_unknown_mode() {
    assert_eq!(
        config(&[(DATABASE, "tenport.db"), (MODE, "demo")]),
        Err(ConfigError::BadMode {
            name: MODE,
            value: "demo".to_owned()
        })
    );
}
