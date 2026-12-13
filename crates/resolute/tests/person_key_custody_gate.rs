mod common;

use base64::Engine;
use common::{FakeProvider, Fixture, Reply, events_of};
use serde_json::Value;

const PASSWORD: &str = "correct horse battery";

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn unhex(text: &str) -> Vec<u8> {
    (0..text.len()).step_by(2).map(|at| u8::from_str_radix(&text[at..at + 2], 16).unwrap()).collect()
}

fn opened(key: &[u8], bound: &[u8], nonce: &[u8], sealed: &[u8]) -> Vec<u8> {
    let key = ring::aead::LessSafeKey::new(ring::aead::UnboundKey::new(&ring::aead::AES_256_GCM, key).unwrap());
    let mut body = sealed.to_vec();
    key.open_in_place(ring::aead::Nonce::try_assume_unique_for_key(nonce).unwrap(), ring::aead::Aad::from(bound), &mut body).unwrap().to_vec()
}

fn private_keys_read_with_the_password(home: &std::path::Path) -> ([u8; 32], [u8; 32], [u8; 32]) {
    let path = home.join(resolute::projects::person::STORE_DIR).join(resolute::projects::person::STORE_FILE);
    let stored: Value = serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap();
    let wrapped = &stored["wrapped_store_key"];
    let rounds = std::num::NonZeroU32::new(wrapped["iterations"].as_u64().unwrap() as u32).unwrap();
    let mut wrapping = [0u8; 32];
    ring::pbkdf2::derive(ring::pbkdf2::PBKDF2_HMAC_SHA256, rounds, &unhex(wrapped["salt"].as_str().unwrap()), PASSWORD.as_bytes(), &mut wrapping);
    let mut store_bound = b"resolute person store key v1\0".to_vec();
    store_bound.extend_from_slice(stored["member_id"].as_str().unwrap().as_bytes());
    let store_key = opened(&wrapping, &store_bound, &unhex(wrapped["nonce"].as_str().unwrap()), &unhex(wrapped["sealed"].as_str().unwrap()));
    let mut keys_bound = b"resolute person keys v1\0".to_vec();
    for field in ["signing_public", "encryption_public", "certificate"] {
        keys_bound.extend_from_slice(&unhex(stored[field].as_str().unwrap()));
    }
    let keys = opened(&store_key, &keys_bound, &unhex(stored["keys"]["nonce"].as_str().unwrap()), &unhex(stored["keys"]["sealed"].as_str().unwrap()));
    let mut public = [0u8; 32];
    public.copy_from_slice(&unhex(stored["signing_public"].as_str().unwrap()));
    (keys[..32].try_into().unwrap(), keys[32..].try_into().unwrap(), public)
}

fn keyed_config(provider: &FakeProvider) -> String {
    format!(
        "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\napi_key = \"person-key-gate-test-key-0001\"\n",
        provider.base_url()
    )
}

#[test]
fn a_private_key_file_dumped_through_bash_tools_never_reaches_the_model_or_the_log_and_an_ordinary_file_does() {
    let fixture = Fixture::new("person-key-dumped");
    let home = fixture.home();
    resolute::projects::person::keep_the_person_key_after_the_password_is_set(&home, PASSWORD).unwrap();
    let (seed, encryption, _) = private_keys_read_with_the_password(&home);
    let project = fixture.project();
    std::fs::write(project.join("seed.bin"), seed).unwrap();
    std::fs::write(project.join("encryption.bin"), encryption).unwrap();
    std::fs::write(project.join("ordinary.bin"), [0x5au8; 32]).unwrap();
    let joined = format!("/srv/out/{}\n{}/tail.txt\n", base64::engine::general_purpose::STANDARD.encode(seed), base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(encryption));
    std::fs::write(project.join("joined.txt"), joined).unwrap();
    let tools = ["xxd -p", "xxd", "hexdump -C", "od -An -tx1", "od -tx1"];
    let mut command = String::new();
    for tool in tools {
        for file in ["ordinary.bin", "seed.bin", "encryption.bin"] {
            command.push_str(&format!("echo -- {tool} {file} --; {tool} {file}; "));
        }
    }
    command.push_str("echo -- colon --; xxd -p -c 64 seed.bin | sed 's/../&:/g'; echo -- joined --; cat joined.txt");
    let provider = FakeProvider::start(vec![
        Reply::tool("Bash", &serde_json::json!({ "command": command }).to_string()),
        Reply::text("Dumped them."),
    ]);
    fixture.write_config(&keyed_config(&provider));
    let run = fixture.cli_stdin(&["run", "dump the key files"], "y\n");
    assert!(run.all().contains("Dumped them."), "the turn did not finish, so nothing was tested: {}", run.all());
    let events = fixture.events();
    let logged = serde_json::to_string(&events).unwrap();
    let sent = serde_json::to_string(&provider.requests()).unwrap();
    for shown in ["5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a", "5a5a 5a5a 5a5a", "5a 5a 5a 5a 5a 5a 5a 5a  5a 5a"] {
        assert!(logged.contains(shown) && sent.contains(shown), "the control failed: the ordinary file shown as `{shown}` never reached the log and the model, so the tools did not run or everything was withheld: {}", run.all());
    }
    for secret in [seed, encryption] {
        let hex = hex(&secret);
        let pairs: Vec<String> = secret.iter().map(|byte| format!("{byte:02x}")).collect();
        let shapes = [
            hex[..60].to_string(),
            format!("{}{} {}{}", pairs[0], pairs[1], pairs[2], pairs[3]),
            format!("{} {} {} {}", pairs[0], pairs[1], pairs[2], pairs[3]),
            format!("{}:{}:{}:{}", pairs[0], pairs[1], pairs[2], pairs[3]),
            base64::engine::general_purpose::STANDARD.encode(secret),
            base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(secret),
        ];
        for shape in shapes {
            assert!(!logged.contains(&shape), "`{shape}` of a private key reached the event log");
            assert!(!sent.contains(&shape), "`{shape}` of a private key reached the model");
            assert!(!run.all().contains(&shape), "`{shape}` of a private key reached the terminal");
        }
    }
    assert!(logged.contains("[REDACTED:person_key]"), "nothing was recorded as a person key withheld");
}

#[test]
fn a_planted_private_key_read_through_bash_never_reaches_the_model_or_the_log_and_an_ordinary_value_does() {
    let fixture = Fixture::new("person-key-planted");
    let home = fixture.home();
    let made = resolute::projects::person::keep_the_person_key_after_the_password_is_set(&home, PASSWORD).unwrap();
    assert!(made.starts_with("Your key for shared Projects was made"), "{made}");
    let (seed, encryption, public) = private_keys_read_with_the_password(&home);
    let ordinary = [0x5au8; 32];
    let planted = [
        hex(&seed),
        hex(&encryption).to_uppercase(),
        format!("{}{}", hex(&seed), hex(&public)),
        base64::engine::general_purpose::STANDARD.encode(seed),
        base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(encryption),
    ];
    let mut file = String::new();
    for (index, form) in planted.iter().enumerate() {
        file.push_str(&format!("form {index}: {form}\n"));
    }
    file.push_str(&format!("ordinary: {}\n", hex(&ordinary)));
    let path = fixture.project().join("planted.txt");
    std::fs::write(&path, file).unwrap();

    let provider = FakeProvider::start(vec![
        Reply::tool("Bash", "{\"command\":\"cat planted.txt\"}"),
        Reply::text("Read it."),
    ]);
    fixture.write_config(&keyed_config(&provider));
    let run = fixture.cli(&["run", "show the planted file"]);
    assert!(run.all().contains("Read it."), "the turn did not finish, so nothing was tested: {}", run.all());

    let events = fixture.events();
    assert_eq!(events_of(&events, "tool_result").len(), 1, "the tool result was refused whole instead of redacted: {}", run.all());
    let logged = serde_json::to_string(&events).unwrap();
    let sent = serde_json::to_string(&provider.requests()).unwrap();
    assert!(logged.contains(&hex(&ordinary)) && sent.contains(&hex(&ordinary)), "the control failed: an ordinary 32-byte value never reached the log and the model, so nothing below tells a redactor from a shredder");
    for (index, form) in planted.iter().enumerate() {
        assert!(!logged.contains(form.as_str()), "planted form {index} of a private key reached the event log");
        assert!(!sent.contains(form.as_str()), "planted form {index} of a private key reached the model");
        assert!(!run.all().contains(form.as_str()), "planted form {index} of a private key reached the terminal");
    }
    assert_eq!(logged.matches("[REDACTED:person_key]").count(), planted.len(), "each planted form is not recorded as a person key withheld: {logged}");
}
