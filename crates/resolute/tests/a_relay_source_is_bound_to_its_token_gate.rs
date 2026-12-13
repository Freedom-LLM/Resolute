#[path = "common/terminal.rs"]
mod terminal;

use resolute::{daemon::{perm::Broker,registry::Registry},mcp::{provider::{Provider,Settings},tokens::Store,server::ClientTrust,rpc::Request,Transport},storage::{Layout,perms::Policy}};
use serde_json::json;
struct Tree(std::path::PathBuf);
impl Drop for Tree { fn drop(&mut self) { std::fs::remove_dir_all(&self.0).unwrap(); } }
#[test]
fn a_declared_client_name_does_not_grant_a_relay_source() {
    for (capabilities,expected) in [(vec![],""),(vec!["relay-source:source".to_string()],"source"),(vec!["relay-source:source".to_string(),"relay-source:other".to_string()],"")] {
        let tree=Tree(resolute::storage::scratch::root().join(format!("relay-auth-{}",std::process::id())));
        std::fs::create_dir_all(&tree.0).unwrap();
        let layout=Layout::at(&tree.0);
        let mut store=Store::load(resolute::mcp::tokens::store_path(&layout));
        let (_,token)=store.generate(ClientTrust::Operator,capabilities,Vec::new(),Policy::default()).unwrap();
        let provider=Provider::new(Registry::new(&tree.0,Broker::new()),layout,Settings::default());
        let client=provider.connect(Transport::UnixSocket);
        let response=provider.handle(&client,&Request{id:Some(json!(1)),method:"initialize".into(),params:json!({"token":token,"clientInfo":{"name":"source"}}).as_object().unwrap().clone()}).unwrap();
        assert!(response.value().get("error").is_none(),"{response:?}");
        assert_eq!(client.name(),expected,"self-declared name became authenticated relay identity");
        assert_eq!(client.row()["name"],"source");
    }
}
#[test]
fn the_operator_can_issue_and_inspect_a_source_binding() {
    let tree=Tree(resolute::storage::scratch::root().join(format!("relay-issue-{}",std::process::id())));
    std::fs::create_dir_all(&tree.0).unwrap();
    let layout=Layout::at(&tree.0);
    std::fs::write(layout.config(), "[mcp.servers.source]\ncommand='echo'\n").unwrap();
    let output = terminal::operator_command(layout.root(), layout.root(), &["mcp", "server", "token", "generate", "--relay-source", "source"]);
    let issued = resolute::cli::mcp_cmd::Outcome { ok: output.status.success(), text: format!("{}{}", String::from_utf8_lossy(&output.stdout), String::from_utf8_lossy(&output.stderr)) };
    assert!(issued.ok,"{}",issued.text);
    assert!(issued.text.contains("relay source"));
    let store=Store::load(resolute::mcp::tokens::store_path(&layout));
    assert_eq!(store.tokens()[0].tools,vec!["relay-source:source"]);
}
#[test]
fn a_bound_callback_is_refused_at_provider_ingress() {
    let tree=Tree(resolute::storage::scratch::root().join(format!("relay-ingress-{}",std::process::id())));
    std::fs::create_dir_all(&tree.0).unwrap();
    let layout=Layout::at(&tree.0);let mut store=Store::load(resolute::mcp::tokens::store_path(&layout));
    let (_,token)=store.generate(ClientTrust::Operator,vec!["relay-source:source".into()],Vec::new(),Policy::default()).unwrap();
    let provider=Provider::new(Registry::new(&tree.0,Broker::new()),layout,Settings::default());
    let client=provider.connect(Transport::UnixSocket);
    provider.handle(&client,&Request{id:Some(json!(1)),method:"initialize".into(),params:json!({"token":token}).as_object().unwrap().clone()}).unwrap();
    let active=resolute::mcp::broker::hold_relay_leg("relay-session","source",1,3);
    for (method,params) in [("tool.call",json!({"session_id":"relay-session","tool":"mcp__target__read","arguments":{}})),("tool.read_resource",json!({"session_id":"relay-session","server":"target","uri":"note://one"}))] {
        let response=provider.handle(&client,&Request{id:Some(json!(2)),method:method.into(),params:params.as_object().unwrap().clone()}).unwrap();
        assert_eq!(response.value()["error"]["code"],resolute::mcp::rpc::code::FORBIDDEN,"{response:?}");
        assert!(response.value()["error"]["message"].as_str().unwrap().contains("Possible loop"));
    }
    drop(active);
}

#[test]
fn an_unbound_existing_relay_names_its_rule_and_token_remedy() {
    let tree=Tree(resolute::storage::scratch::root().join(format!("relay-upgrade-{}",std::process::id())));
    std::fs::create_dir_all(&tree.0).unwrap();
    let layout=Layout::at(&tree.0);
    std::fs::write(layout.config(), "[mcp.servers.source]\ncommand='echo'\n[mcp.servers.target]\ncommand='echo'\n[[mcp_relay]]\nid='existing-route'\nsource='source'\ntarget='target'\nallowed_tools=['read']\nenabled=true\n").unwrap();
    let mut store=Store::load(resolute::mcp::tokens::store_path(&layout));
    let (_,token)=store.generate(ClientTrust::Operator,vec![],Vec::new(),Policy::default()).unwrap();
    let provider=Provider::new(Registry::new(&tree.0,Broker::new()),layout,Settings::default());
    let client=provider.connect(Transport::UnixSocket);
    provider.handle(&client,&Request{id:Some(json!(1)),method:"initialize".into(),params:json!({"token":token,"clientInfo":{"name":"source"}}).as_object().unwrap().clone()}).unwrap();
    let response=provider.handle(&client,&Request{id:Some(json!(2)),method:"tool.call".into(),params:json!({"session_id":"session","tool":"mcp__target__read","arguments":{}}).as_object().unwrap().clone()}).unwrap();
    let error=response.value()["error"]["message"].as_str().unwrap();
    assert!(error.contains("existing-route") && error.contains("--relay-source source"), "{error}");
}
