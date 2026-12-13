use resolute::mcp::stdio::Server;
const SCRIPT:&str=r#"import sys,json
mode=sys.argv[1];ledger=sys.argv[2]
def tool(n):return {'name':n,'description':n,'inputSchema':{'type':'object'}}
for line in sys.stdin:
 m=json.loads(line);i=m.get('id');method=m.get('method')
 if i is None:continue
 if method=='initialize':r={'protocolVersion':m['params']['protocolVersion'],'capabilities':{'tools':{}}}
 elif method=='tools/list':
  cursor=m.get('params',{}).get('cursor');open(ledger,'a').write(repr(cursor)+'\n')
  if mode=='unpaged':r={'tools':[tool('first'),tool('second')]}
  elif mode=='repeat':r={'tools':[tool('first')],'nextCursor':'same'}
  elif mode=='endless':r={'tools':[],'nextCursor':str(int(cursor or '0')+1)}
  elif mode=='many':r={'tools':[tool('tool_'+str(n)) for n in range(0 if cursor is None else 100,100 if cursor is None else 200)],**({'nextCursor':'more'} if cursor is None else {})}
  elif cursor=='continuation':r={'tools':[tool('second')]}
  else:r={'tools':[tool('first')],'nextCursor':'continuation'}
 else:r={}
 print(json.dumps({'jsonrpc':'2.0','id':i,'result':r}),flush=True)
"#;
#[test]
fn discovery_follows_the_tool_list_cursor() {
 let root=resolute::storage::scratch::root().join(format!("tool-pages-{}",std::process::id()));std::fs::create_dir_all(&root).unwrap();let script=root.join("server.py");std::fs::write(&script,SCRIPT).unwrap();let mut failed=Vec::new();
 for mode in ["unpaged","paged"] {
  let ledger=root.join(format!("{mode}.log"));let _=std::fs::remove_file(&ledger);
  let server=Server::connect("pages","python3",&[script.display().to_string(),mode.to_owned(),ledger.display().to_string()]).unwrap();let names:Vec<_>=server.tools.iter().map(|t|t.name.as_str()).collect();let requests=std::fs::read_to_string(&ledger).unwrap();println!("{mode}: discovered={names:?}; cursors={requests:?}");if names!=["first","second"]{failed.push(mode);}drop(server);
 }
 std::fs::remove_dir_all(&root).unwrap();assert!(failed.is_empty(),"tool discovery stops with more tools explicitly advertised: {failed:?}");
}

#[test]
fn repeating_and_endless_tool_pages_are_bounded() {
 let root=resolute::storage::scratch::root().join(format!("tool-page-bounds-{}",std::process::id()));
 std::fs::create_dir_all(&root).unwrap();let script=root.join("server.py");std::fs::write(&script,SCRIPT).unwrap();
 let mut wrong=Vec::new();
 for mode in ["repeat","endless"] {
  let ledger=root.join(format!("{mode}.log"));
  let server=Server::connect("pages","python3",&[script.display().to_string(),mode.to_string(),ledger.display().to_string()]);
  let refused=server.is_err();drop(server);
  let requests=std::fs::read_to_string(&ledger).unwrap().lines().count();
  let most=if mode=="repeat" {2} else {resolute::mcp::limits::TOOL_LIST_PAGES_AT_MOST};
  if !refused || requests!=most {wrong.push(format!("{mode}: refused={refused}, requests={requests}, expected {most}"));}
 }
 std::fs::remove_dir_all(root).unwrap();
 assert!(wrong.is_empty(),"unbounded or silently partial discovery: {wrong:?}");
}

#[test]
fn every_tool_on_every_page_is_kept() {
 let root=resolute::storage::scratch::root().join(format!("tool-page-count-{}",std::process::id()));
 std::fs::create_dir_all(&root).unwrap();let script=root.join("server.py");std::fs::write(&script,SCRIPT).unwrap();let ledger=root.join("requests");
 let server=Server::connect("pages","python3",&[script.display().to_string(),"many".to_string(),ledger.display().to_string()]).unwrap();
 let names:Vec<_>=server.tools.iter().map(|tool|tool.name.clone()).collect();
 drop(server);std::fs::remove_dir_all(root).unwrap();
 assert_eq!(names.len(),200);
 assert_eq!(names.first().unwrap(),"tool_0");assert_eq!(names.last().unwrap(),"tool_199");
}
