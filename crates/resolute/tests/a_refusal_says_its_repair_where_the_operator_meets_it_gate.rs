mod common;
#[path = "common/enforcement.rs"]
mod enforcement;

use common::Fixture;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;

const CREDENTIAL: &str = "opaque0value0kept0private0077";

fn owner_reads_are_refused() -> bool {
    if unsafe { libc::geteuid() } != 0 {
        return true;
    }
    enforcement::stood_down("a refusal driven by permission bits", Some("this account is root, which reads and lists a file whatever its permission bits say"), "this gate from an ordinary account");
    false
}

fn a_plugin_source(fixture: &Fixture) -> std::path::PathBuf {
    let dir = fixture.project().join("echopkg");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("resolute.toml"), "[plugin]\nname = \"echoplug\"\nversion = \"1.0.0\"\n\n[command]\nexec = \"python3 server.py\"\n\n[permissions]\nfilesystem = \"none\"\n").unwrap();
    std::fs::write(dir.join("server.py"), "print('serving')\n").unwrap();
    dir
}

fn install(fixture: &Fixture, source: &Path) -> common::Run {
    fixture.cli_stdin(&["plugins", "install", "--unconfined", source.to_str().unwrap()], &format!("{}\n", resolute::sandbox::catastrophic::CONFIRM_PHRASE))
}

fn reopen(path: &Path, mode: u32) {
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode)).unwrap();
}

#[test]
fn a_plugin_list_that_cannot_read_its_folder_says_what_it_could_not_list() {
    if !owner_reads_are_refused() {
        return;
    }
    let fixture = Fixture::new("refusal-plugin-list");
    let plugins = fixture.home().join("plugins");
    std::fs::create_dir_all(&plugins).unwrap();
    reopen(&plugins, 0o000);
    let run = fixture.cli(&["plugins", "list"]);
    reopen(&plugins, 0o755);
    assert!(run.all().contains(&format!("{} cannot be listed completely", plugins.display())) && run.all().contains("so what is under this directory is not completely listed here"), "{}", run.all());
}

#[test]
fn a_plugin_source_with_an_unreadable_member_is_not_installed_and_says_which_source() {
    if !owner_reads_are_refused() {
        return;
    }
    let fixture = Fixture::new("refusal-plugin-member");
    let source = a_plugin_source(&fixture);
    let sealed = source.join("sealed.py");
    std::fs::write(&sealed, "secret = 1\n").unwrap();
    reopen(&sealed, 0o000);
    let run = install(&fixture, &source);
    reopen(&sealed, 0o644);
    assert!(!run.ok, "a source with an unreadable member was installed: {}", run.all());
    assert!(run.all().contains(&format!("Cannot snapshot the plugin source at {}", source.display())) && run.all().contains("The operator must make every package member readable before retrying"), "{}", run.all());
    assert!(!fixture.home().join("plugins").join("echoplug").exists(), "part of the plugin was installed");
}

#[test]
fn a_plugin_source_whose_private_root_cannot_be_checked_is_not_installed() {
    if !owner_reads_are_refused() {
        return;
    }
    let fixture = Fixture::new("refusal-plugin-private-root");
    let source = a_plugin_source(&fixture);
    reopen(&source, 0o644);
    let run = install(&fixture, &source);
    reopen(&source, 0o755);
    assert!(!run.ok, "a source nobody could look into was installed: {}", run.all());
    assert!(run.all().contains("Whether the plugin source holds .private-root could not be checked") && run.all().contains("Nothing was installed") && run.all().contains("The operator must repair source permissions before retrying"), "{}", run.all());
}

#[test]
fn an_unreadable_publisher_key_names_its_removal_and_what_to_add_again() {
    if !owner_reads_are_refused() {
        return;
    }
    let fixture = Fixture::new("refusal-publisher-key");
    let keys = fixture.home().join("keys");
    std::fs::create_dir_all(&keys).unwrap();
    let key = keys.join("vendor.pub");
    std::fs::write(&key, "untrusted comment: a publisher\nRWQAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA\n").unwrap();
    reopen(&key, 0o000);
    let run = fixture.cli(&["keys"]);
    reopen(&key, 0o644);
    assert!(run.all().contains(&format!("{} cannot be read", key.display())) && run.all().contains("so a package its key signed verifies as unverified; remove it with `resolute keys remove vendor` and add the publisher's key again"), "{}", run.all());
}

fn private_secrets(fixture: &Fixture, body: &str) {
    resolute::storage::atomic::write_replace(&fixture.home().join("secrets.toml"), body.as_bytes(), resolute::storage::perms::Policy::new(0o600), resolute::storage::perms::Class::Data).unwrap();
}

#[test]
fn a_server_with_a_credential_in_its_arguments_names_where_the_credential_belongs() {
    let fixture = Fixture::new("refusal-server-argument");
    private_secrets(&fixture, &format!("key = {CREDENTIAL:?}\n"));
    fixture.write_config("[mcp.servers.worker]\ncommand='python3'\nargs=['server.py','secrets:key']\n");
    let config = resolute::config::load_for_the_daemon(&fixture.home()).unwrap();
    let registry = resolute::mcp::stdio::Registry::connect_all(&config);
    let refused = registry.failed.clone();
    drop(registry);
    assert!(refused.iter().any(|(name, why)| name == "worker" && why.contains("not started: the server's process arguments carry a credential") && why.contains("that another local account could read") && why.contains("move the credential to the server's declared env block and remove it from args before reconnecting")), "{refused:?}");
}

#[test]
fn a_hook_with_a_credential_in_its_command_names_where_the_credential_belongs() {
    let fixture = Fixture::new("refusal-hook-argument");
    private_secrets(&fixture, &format!("guard_command = {:?}\n", format!("python3 guard.py {CREDENTIAL}")));
    fixture.write_config("[hooks.custom.guard]\nevent='pre_tool_call'\ncommand='secrets:guard_command'\nscope='global'\n");
    let config = resolute::config::load_for_the_daemon(&fixture.home()).unwrap();
    let faults = resolute::hooks::runner::hook_faults(&config);
    assert!(faults.iter().any(|why| why.contains("hook `guard` was not loaded: its command carries a credential") && why.contains("in process arguments another local account could read") && why.contains("remove the credential from the command and provide an approved private credential file for the hook instead")), "{faults:?}");
}
