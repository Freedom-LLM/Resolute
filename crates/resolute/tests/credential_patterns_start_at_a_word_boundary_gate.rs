use resolute::sandbox::redaction::Redactor;

#[test]
fn an_ordinary_word_inside_a_path_is_not_an_api_key() {
    let redactor = Redactor::new();
    for path in ["./task-tracking-application/document.txt", "./risk-assessment-toolkit/document.txt", "./hook-ask-attached-yes-12345-ThreadId(2)/question.py", "mkdir desk-management-dashboard-v2", "git checkout feature/task-queue-retry-backoff-logic", "git checkout -b chore/disk-cleanup-old-artifacts-probe", "./flask-batch-processing-pipeline/run.sh", "./kiosk-application-dashboard-module/run.sh", "npm install @example/task-runner-plugin-collection", "kubectl -n risk-scoring-production-cluster get pods"] {
        assert!(redactor.survives(path).is_none(), "ordinary path was refused: {path}");
        assert_eq!(redactor.redact(path).0, path);
    }
}

#[test]
fn a_real_api_key_is_caught_after_each_argument_boundary() {
    let redactor = Redactor::new();
    for prefix in ["sk-", "sk-ant-"] {
        let secret = format!("{prefix}{}", "a1B2".repeat(8));
        for prefix in ["", " ", "=", ":", "\"", "'", "/", "(", "_ "] {
            let value = format!("{prefix}{secret}");
            assert_eq!(redactor.survives(&value).as_deref(), Some("api_key"), "key was missed after {prefix:?}");
            assert!(!redactor.redact(&value).0.contains(&secret), "key was not masked after {prefix:?}");
        }
    }
}

fn ordinary_and_secret(index: usize, ordinary: &str, secret: &str) {
    let redactor = Redactor::new();
    let (kind, shape) = resolute::sandbox::redaction::PATTERN_ROWS[index];
    let pattern = regex::Regex::new(shape).unwrap();
    assert!(!pattern.is_match(ordinary), "{kind} matched ordinary input: {ordinary}");
    assert!(redactor.survives(ordinary).is_none(), "ordinary input was refused: {ordinary}");
    assert_eq!(redactor.redact(ordinary).0, ordinary);
    if (1..=27).contains(&index) {
        let identifier = format!("ordinary_{secret}_description");
        assert!(!pattern.is_match(&identifier), "{kind} matched inside an ordinary identifier");
        assert!(redactor.survives(&identifier).is_none(), "ordinary identifier was refused");
        assert_eq!(redactor.redact(&identifier).0, identifier);
    }
    for boundary in ["", " ", "=", ":", "\"", "'"] {
        let input = format!("{boundary}{secret}");
        assert!(pattern.is_match(&input), "{kind} missed its real shape after {boundary:?}");
        assert!(redactor.survives(&input).is_some(), "{kind} was not refused");
        assert!(!redactor.redact(&input).0.contains(secret), "{kind} was not redacted");
    }
}

macro_rules! pattern_row {
    ($name:ident, $index:expr, $ordinary:expr, $secret:expr) => {
        #[test]
        fn $name() { ordinary_and_secret($index, $ordinary, &$secret); }
    };
}

pattern_row!(private_key_has_an_ordinary_control_and_a_real_shape, 0, "ordinary public-key documentation", format!("-----BEGIN {}-----\n{}\n-----END {}-----", "PRIVATE KEY", "YWJj".repeat(24), "PRIVATE KEY"));

pattern_row!(api_key_long_has_an_ordinary_control_and_a_real_shape, 1, "./task-tracking-application/document.txt", format!("sk-ant-{}", "a1B2".repeat(8)));

pattern_row!(api_key_short_has_an_ordinary_control_and_a_real_shape, 2, "./risk-assessment-toolkit/document.txt", format!("sk-{}", "a1B2".repeat(8)));

pattern_row!(api_key_google_has_an_ordinary_control_and_a_real_shape, 3, "prefixAIza_settings_for_application", format!("AIza{}", "a1B2".repeat(10)));

pattern_row!(github_token_has_an_ordinary_control_and_a_real_shape, 4, "prefixghp_settings_for_application", format!("ghp_{}", "a1B2".repeat(8)));

pattern_row!(fine_grained_repository_token_has_an_ordinary_control_and_a_real_shape, 5, "prefixgithub_pat_settings_for_application", format!("github_pat_{}", "a1B2".repeat(8)));

pattern_row!(gitlab_token_has_an_ordinary_control_and_a_real_shape, 6, "prefixglpat_settings_for_application", format!("glpat-{}", "a1B2".repeat(8)));

pattern_row!(slack_token_has_an_ordinary_control_and_a_real_shape, 7, "xoxo-bakery-website-redesign-assets", format!("xoxb-{}-{}-{}", "1234567890", "1234567890", "a1B2".repeat(8)));

pattern_row!(slack_app_token_has_an_ordinary_control_and_a_real_shape, 8, "prefixxapp-1-application-settings-module", format!("xapp-1-{}", "a1B2".repeat(8)));

pattern_row!(aws_key_has_an_ordinary_control_and_a_real_shape, 9, "prefixAKIAABCDEFGHIJKLMNOPsuffix", format!("AKIA{}", "ABCD".repeat(4)));

pattern_row!(stripe_key_has_an_ordinary_control_and_a_real_shape, 10, "prefixsk_live_settings_for_application", format!("sk_live_{}", "a1B2".repeat(8)));

pattern_row!(npm_token_has_an_ordinary_control_and_a_real_shape, 11, "prefixnpm_settings_for_application", format!("npm_{}", "a1B2".repeat(8)));

pattern_row!(pypi_token_has_an_ordinary_control_and_a_real_shape, 12, "prefixpypi-AgEIsettings-for-application", format!("pypi-AgEI{}", "a1B2".repeat(8)));

pattern_row!(sendgrid_key_has_an_ordinary_control_and_a_real_shape, 13, "ERRORS.MSG.invalid_configuration_value.format_with_context", format!("SG.{}.{}", "a".repeat(22), "b".repeat(43)));

pattern_row!(google_oauth_token_has_an_ordinary_control_and_a_real_shape, 14, "prefixya29.settings_for_application", format!("ya29.{}", "a1B2".repeat(8)));

pattern_row!(twilio_key_has_an_ordinary_control_and_a_real_shape, 15, "prefixSK0123456789abcdef0123456789abcdefsuffix", format!("SK{}", "0123456789abcdef".repeat(2)));

pattern_row!(huggingface_token_has_an_ordinary_control_and_a_real_shape, 16, "prefixhf_settings_for_application", format!("hf_{}", "a1B2".repeat(8)));

pattern_row!(docker_pat_has_an_ordinary_control_and_a_real_shape, 17, "prefixdckr_pat_settings_for_application", format!("dckr_pat_{}", "a1B2".repeat(8)));

pattern_row!(shopify_token_has_an_ordinary_control_and_a_real_shape, 18, "prefixshpat_0123456789abcdef0123456789abcdef", format!("shpat_{}", "0123456789abcdef".repeat(2)));

pattern_row!(square_token_has_an_ordinary_control_and_a_real_shape, 19, "prefixsq0atp-settings-for-application", format!("sq0atp-{}", "a1B2".repeat(8)));

pattern_row!(sentry_token_has_an_ordinary_control_and_a_real_shape, 20, "prefixsntrys_settings_for_application", format!("sntrys_{}", "a1B2".repeat(8)));

pattern_row!(grafana_token_has_an_ordinary_control_and_a_real_shape, 21, "bglc_settings_loader_module_for_production_use.py", format!("glc_{}", "YWJj".repeat(12)));

pattern_row!(postman_key_has_an_ordinary_control_and_a_real_shape, 22, "prefixPMAK-0123456789abcdef0123456789abcdef", format!("PMAK-{}", "0123456789abcdef".repeat(2)));

pattern_row!(linear_key_has_an_ordinary_control_and_a_real_shape, 23, "prefixlin_api_settings_for_application", format!("lin_api_{}", "a1B2".repeat(8)));

pattern_row!(supabase_key_has_an_ordinary_control_and_a_real_shape, 24, "prefixsbp_0123456789abcdef0123456789abcdef", format!("sbp_{}", "0123456789abcdef".repeat(2)));

pattern_row!(notion_token_has_an_ordinary_control_and_a_real_shape, 25, "prefixntn_settings_for_application", format!("ntn_{}", "a1B2".repeat(10)));

pattern_row!(airtable_token_has_an_ordinary_control_and_a_real_shape, 26, "prefixpatabcdefghijklmn.0123456789abcdef0123456789abcdef01234567", format!("pat{}.{}", "abcdefghijklmn", "0123456789".repeat(4)));

pattern_row!(telegram_bot_token_has_an_ordinary_control_and_a_real_shape, 27, "prefix1234567890:AAmodule-settings-for-application", format!("{}:AA{}", "1234567890", "a1B2".repeat(10)));

pattern_row!(url_password_has_an_ordinary_control_and_a_real_shape, 28, "https://service.example/documentation", format!("{}://{}:{}@{}/", "https", "operator", "a1B2".repeat(8), "service.example"));

pattern_row!(bearer_token_has_an_ordinary_control_and_a_real_shape, 29, "preBearer authorization_header_documentation", format!("Bearer {}", "a1B2".repeat(8)));

pattern_row!(basic_auth_has_an_ordinary_control_and_a_real_shape, 30, "preBasic authorization_header_documentation", format!("Basic {}", "YWJj".repeat(8)));

pattern_row!(signed_url_has_an_ordinary_control_and_a_real_shape, 31, "https://service.example/?signature_format=base64url_documentation", format!("https://service.example/?sig={}", "a1B2".repeat(8)));

pattern_row!(generic_secret_has_an_ordinary_control_and_a_real_shape, 32, "secret_scanning_enabled: true_for_all_repositories", format!("client_secret={}", "a1B2".repeat(8)));

#[test]
fn a_setting_that_only_contains_a_credential_word_is_not_a_secret_assignment() {
    let redactor = Redactor::new();
    for ordinary in ["secret_scanning_enabled: true_for_all_repositories", "api_key_rotation_days: 90_days_by_default_policy", "access_key_id_header_name=X-Access-Key-Identifier", "token_count=1234567890123456"] {
        assert!(redactor.survives(ordinary).is_none(), "ordinary setting refused: {ordinary}");
        assert_eq!(redactor.redact(ordinary).0, ordinary);
    }
    for name in ["token", "client_secret", "secret_key", "AWS_SECRET_ACCESS_KEY", "private_key", "credential", "passphrase", "password", "AUTHORIZATION"] {
        let input = format!("{name}={}", "a1B2".repeat(8));
        assert_eq!(redactor.survives(&input).as_deref(), Some("generic_secret"), "complete credential name was missed: {name}");
        assert!(!redactor.redact(&input).0.contains(&"a1B2".repeat(8)));
    }
}

#[test]
fn known_values_still_match_inside_an_ordinary_word() {
    let value = "a1B2".repeat(8);
    let redactor = Redactor::new().with_known("configured_token", &value);
    let input = format!("ordinary{value}suffix");
    assert!(redactor.survives(&input).is_some());
    assert!(!redactor.redact(&input).0.contains(&value));
}

#[test]
fn every_pattern_has_an_ordinary_control_and_a_real_shape() {
    assert_eq!(resolute::sandbox::redaction::PATTERN_ROWS.len(), 33, "update the named per-pattern controls when the table changes");
}

#[test]
fn short_status_values_stay_ordinary_after_json_serialization() {
    let redactor = Redactor::new();
    for separator in ["\n", "\r", "\t"] {
        let raw = format!("GATE_PROVIDER_KEY=ABSENT{separator}GATE_UNNAMED=PRESENT{separator}TZ=PRESENT");
        assert!(redactor.survives(&raw).is_none());
        let mut encoded = raw.clone();
        for _ in 0..3 {
            encoded = serde_json::json!({"stdout": encoded}).to_string();
            assert!(redactor.survives(&encoded).is_none(), "short statuses became a credential after encoding: {encoded}");
        }
        assert_eq!(redactor.redact(&raw).0, raw);
    }
}

#[test]
fn a_non_whitespace_escape_does_not_split_a_credential_value() {
    let redactor = Redactor::new();
    for slashes in ["\\", "\\\\"] {
        let secret = format!("{}{}q{}", "a1B2".repeat(8), slashes, "c3D4".repeat(8));
        let input = format!("password={secret}");
        assert!(redactor.survives(&input).is_some());
        assert!(!redactor.redact(&input).0.contains(&secret));
        assert!(!redactor.redact(&input).0.contains(&"c3D4".repeat(8)));
    }
}
