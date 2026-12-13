use resolute::mcp::{limits::Subscriptions, stdio::Server};

const SCRIPT: &str = r#"import sys,json
ledger=sys.argv[1]
mode=sys.argv[2]
for line in sys.stdin:
    m=json.loads(line)
    i=m.get('id')
    method=m.get('method')
    if i is None:
        continue
    if method=='initialize':
        r={'protocolVersion':m['params']['protocolVersion'],'capabilities':{'resources':{'subscribe':True}}}
    elif method=='tools/list':
        r={'tools':[]}
    elif method=='resources/list':
        uris=['test:///bad','test:///good'] if mode=='bad-first' else ['test:///bad'] if mode=='bad-only' else ['test:///good']
        r={'resources':[{'uri':uri} for uri in uris]}
    elif method=='resources/subscribe':
        uri=m['params']['uri']
        with open(ledger,'a') as out:
            out.write(uri+'\n')
        if uri.endswith('bad'):
            print(json.dumps({'jsonrpc':'2.0','id':i,'error':{'code':-32602,'message':'resource unavailable'}}),flush=True)
            continue
        r={}
    else:
        r={}
    print(json.dumps({'jsonrpc':'2.0','id':i,'result':r}),flush=True)
"#;

#[test]
fn failed_resource_subscriptions_do_not_spend_a_watch_place() {
    let root = resolute::storage::scratch::root().join(format!("subscription-budget-{}", std::process::id()));
    std::fs::create_dir_all(&root).unwrap();
    let script = root.join("server.py");
    std::fs::write(&script, SCRIPT).unwrap();
    let mut failed = Vec::new();
    for mode in ["good-only", "bad-first", "bad-only"] {
        let ledger = root.join(format!("{mode}.log"));
        let mut server = Server::connect("resource-counter", "python3", &[
            script.display().to_string(), ledger.display().to_string(), mode.to_string(),
        ]).unwrap();
        let mut budget = Subscriptions::new(1, 1);
        let refused = server.subscribe_resources(&mut budget, "");
        let attempts = std::fs::read_to_string(&ledger).unwrap();
        let good = attempts.lines().any(|uri| uri == "test:///good");
        eprintln!("{mode}: attempted={attempts:?} charged={} refusal={refused:?}", budget.total());
        assert_eq!(budget.total(), if mode == "bad-only" { 0 } else { 1 });
        if mode != "bad-only" && !good {
            failed.push(mode);
        }
        drop(server);
    }
    std::fs::remove_dir_all(&root).unwrap();
    assert!(failed.is_empty(), "refused subscription consumed the valid resource's watch place: {failed:?}");
}
