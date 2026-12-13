use resolute::mcp::{broker::Rule,client::ServerTrust,stdio::{Registry,Server}};
use serde_json::json;
use std::time::Duration;
struct Tree(std::path::PathBuf);
impl Drop for Tree { fn drop(&mut self) { std::fs::remove_dir_all(&self.0).unwrap(); } }
const SOURCE:&str=r#"import json,sys
for line in sys.stdin:
 m=json.loads(line);i=m.get('id');method=m.get('method')
 if i is None: continue
 if method=='initialize': r={'protocolVersion':m['params']['protocolVersion'],'capabilities':{'sampling':{}}}
 elif method=='tools/list': r={'tools':[{'name':'ask','inputSchema':{}}]}
 elif method=='tools/call':
  p=m['params'].get('arguments',{})
  print(json.dumps({'jsonrpc':'2.0','id':900,'method':'sampling/createMessage','params':p}),flush=True)
  reply=json.loads(sys.stdin.readline())
  text=reply.get('error',{}).get('message',reply.get('result',{}).get('content',{}).get('text','forwarded'))
  r={'content':[{'type':'text','text':text}]}
 else: r={}
 print(json.dumps({'jsonrpc':'2.0','id':i,'result':r}),flush=True)
"#;
const TARGET:&str=r#"import json,sys
for line in sys.stdin:
 m=json.loads(line);i=m.get('id');method=m.get('method')
 if i is None: continue
 if method=='initialize': r={'protocolVersion':m['params']['protocolVersion'],'capabilities':{'sampling':{}}}
 elif method=='tools/list': r={'tools':[]}
 elif method=='sampling/createMessage':
  with open(sys.argv[1],'a') as f: f.write(json.dumps(m['params'])+'\n')
  text='answer'*1000 if m['params'].get('maxTokens')==17 else 'answer'
  if m['params'].get('maxTokens')==18:
   print(json.dumps({'jsonrpc':'2.0','id':901,'method':'sampling/createMessage','params':m['params']}),flush=True)
   reply=json.loads(sys.stdin.readline())
   text=reply.get('error',{}).get('message','nested request accepted')
  r={'role':'assistant','content':{'type':'text','text':text},'model':'fixture','stopReason':'endTurn'}
 else: r={}
 print(json.dumps({'jsonrpc':'2.0','id':i,'result':r}),flush=True)
"#;
#[test]
fn a_sampling_request_does_not_bypass_trust_depth_or_size() {
    let mut failures=Vec::new();
    for (source_trust,target_trust,depth,limit,allowed,max_tokens,served) in [
        (ServerTrust::ReadOnly,ServerTrust::Trusted,3,4096,false,16,false),
        (ServerTrust::Trusted,ServerTrust::ReadOnly,3,4096,false,16,false),
        (ServerTrust::AskEach,ServerTrust::Trusted,3,4096,false,16,false),
        (ServerTrust::Trusted,ServerTrust::Trusted,0,4096,false,16,false),
        (ServerTrust::Trusted,ServerTrust::Trusted,3,128,false,16,false),
        (ServerTrust::Trusted,ServerTrust::Trusted,3,4096,true,16,true),
        (ServerTrust::Trusted,ServerTrust::Trusted,3,2048,true,17,false),
        (ServerTrust::Trusted,ServerTrust::Trusted,3,4096,true,18,false)
    ] {
        let tree=Tree(resolute::storage::scratch::root().join(format!("sampling-policy-{}",std::process::id())));
        std::fs::create_dir_all(&tree.0).unwrap();
        let received=tree.0.join("received.jsonl");
        let mut source=Server::connect("source","/usr/bin/python3",&["-u".into(),"-c".into(),SOURCE.into()]).unwrap();source.trust=source_trust;
        let mut target=Server::connect("target","/usr/bin/python3",&["-u".into(),"-c".into(),TARGET.into(),received.display().to_string()]).unwrap();target.trust=target_trust;
        let mut registry=Registry::default();
        registry.servers=vec![source,target];
        registry.relay_rules=vec![Rule{id:"sampling-policy".into(),source:"source".into(),target:"target".into(),allowed_tools:vec![resolute::mcp::sampling::METHOD.into()],max_depth:depth,enabled:true,leg_timeout:Duration::from_secs(2),total_timeout:Duration::from_secs(3),result_size_limit:limit}];
        let params=json!({"systemPrompt":"source data".repeat(30),"messages":[{"role":"user","content":{"type":"text","text":"requested text"}}],"maxTokens":max_tokens});
        let answer=registry.call_serving("mcp__source__ask",params.as_object().unwrap(),resolute::mcp::stdio::Serving{model:None,human:None}).unwrap();
        let forwarded=received.exists();
        if max_tokens==18 { assert!(answer.contains("Possible loop"),"{answer}"); }
        if max_tokens==17 { assert!(answer.contains("response exceeds"),"oversized response was not refused: {answer}"); }
        if (answer == "answer") != served { failures.push(format!("unexpected sampling response: {answer}")); }
        if forwarded!=allowed { failures.push(format!("{source_trust:?}/{target_trust:?}, depth={depth}, limit={limit}: {answer}")); }
        if allowed { let observed:serde_json::Value=serde_json::from_str(std::fs::read_to_string(&received).unwrap().trim()).unwrap();assert_eq!(observed,params); }
        drop(registry);
    }
    assert!(failures.is_empty(),"{failures:?}");
}
