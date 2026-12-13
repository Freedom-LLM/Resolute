mod common;
use common::{FakeProvider,Fixture,Reply};
use serde_json::{Value,json};
#[test]
fn each_reported_usage_field_survives_when_its_sibling_is_absent() {
 let cases=[
  ("both-control",json!({"prompt_tokens":9,"completion_tokens":3,"total_tokens":12,"cost":0.0247})),
  ("neither-control",json!({})),
  ("prompt-only",json!({"prompt_tokens":9})),
  ("completion-only",json!({"completion_tokens":3})),
  ("cost-only",json!({"cost":0.0247})),
  ("total-only",json!({"total_tokens":12})),
 ];
 let mut wrong=Vec::new();
 for (label,usage) in cases {
  let fixture=Fixture::new(label);
  let provider=FakeProvider::start(vec![Reply::TextUsageObject{content:"Completed.".into(),usage:usage.clone()}]);
  fixture.write_config(&format!("[model]\nbackend = 'custom'\nid = 'test/model'\nbase_url = '{}'\n",provider.base_url()));
  let run=fixture.cli(&["run","--no-setup","--max-turns","1","Report complete."]);assert!(run.ok,"{}",run.all());
  assert_eq!(provider.requests().len(),1);
  let events=fixture.events();let event=events.iter().find(|e|e["type"]=="model_turn").unwrap();
  assert_eq!(event["payload"]["usage"],usage,"raw usage was changed");
  let read=fixture.cli(&["usage","--json"]);assert!(read.ok,"{}",read.all());
  let out:Value=serde_json::from_str(&read.stdout).unwrap();let actual=&out["categories"]["session"];
  println!("{label}: provider={usage}; CLI={actual}");
  for (from,to) in [("prompt_tokens","prompt_tokens"),("completion_tokens","completion_tokens"),("total_tokens","total_tokens"),("cost","cost")] {
   let expected=usage.get(from).unwrap_or(&Value::Null);
   if &actual[to]!=expected {wrong.push(format!("{label}: {from} reported {expected}, shown {}",actual[to]));}
  }
 }
 assert!(wrong.is_empty(),"reported usage fields were dropped: {wrong:#?}");
}
