import http.server,json,os,pathlib,signal,socket,subprocess,sys,tempfile,threading,time
BIN=sys.argv[1];MODE=sys.argv[2]
root=pathlib.Path(tempfile.mkdtemp(prefix='headless-child-',dir=os.environ.get('RESOLUTE_GATE_SCRATCH')));home=root/'home';project=root/'project';home.mkdir();project.mkdir()
records=[];lock=threading.Lock();release=threading.Event();arrived=threading.Event();counts={};wires=[];tool_identity=None

def record(kind,**values):
 with lock:
  row=dict(t=time.monotonic(),kind=kind,**values);records.append(row)
  with (root/'raw.jsonl').open('a') as f:f.write(json.dumps(row)+'\n')

def wait(pred,what,seconds=12):
 until=time.monotonic()+seconds
 while time.monotonic()<until:
  value=pred()
  if value:return value
  time.sleep(.01)
 raise AssertionError(what)

class Wire:
 def __init__(self,name):
  self.name=name;self.frames=[];self.sock=socket.socket(socket.AF_UNIX);self.sock.connect(str(home/'resolute.sock'));wires.append(self)
  threading.Thread(target=self.read,daemon=True).start()
 def read(self):
  try:
   for line in self.sock.makefile():
    frame=json.loads(line);self.frames.append(frame);record('frame',client=self.name,frame=frame)
  except (ValueError,OSError):pass
 def send(self,msg):self.sock.sendall((json.dumps(msg)+'\n').encode())
 def request(self,msg):
  at=len(self.frames);self.send(msg)
  return wait(lambda:next((f for f in self.frames[at:] if f.get('type') in ['reply','error']),None),'control request did not answer')
 def frame(self,kind,at=0):return wait(lambda:next((f for f in self.frames[at:] if f.get('type')==kind),None),'missing '+kind)

def tool(name,args,call):return {'role':'assistant','tool_calls':[{'id':call,'type':'function','function':{'name':name,'arguments':json.dumps(args)}}]}
marker=project/'tool.pid'
script=project/'held_tool.py';script.write_text('import os,pathlib,time\npathlib.Path('+repr(str(marker))+').write_text(str(os.getpid()))\ntime.sleep(120)\n')
class Provider(http.server.BaseHTTPRequestHandler):
 def log_message(self,*args):pass
 def do_GET(self):self.answer({'data':[{'id':'test/model'}]})
 def answer(self,value):
  body=json.dumps(value).encode()
  try:self.send_response(200);self.send_header('Content-Length',str(len(body)));self.end_headers();self.wfile.write(body)
  except (BrokenPipeError,ConnectionResetError):pass
 def do_POST(self):
  request=json.loads(self.rfile.read(int(self.headers['Content-Length'])))
  users=[m.get('content') for m in request.get('messages',[]) if m.get('role')=='user']
  who=next((v for v in ['PARENT_GOAL','CHILD_GOAL','SECOND_CHILD'] if v in users),None)
  if who is None:response={'role':'assistant','content':'write'}
  else:
   with lock:counts[who]=counts.get(who,0)+1;n=counts[who]
   record('provider',who=who,n=n)
   if who=='PARENT_GOAL':
    if n==1:response=tool('Spawn',{'goal':'CHILD_GOAL','wait':True},'spawn_one')
    elif MODE=='owner-restore' and n==2:response=tool('Bash',{'command':'python3 '+str(script)},'parent_tool')
    elif MODE=='admission' and n==2:response=tool('Spawn',{'goal':'SECOND_CHILD','wait':True},'spawn_two')
    else:response={'role':'assistant','content':'Parent complete'}
   else:
    if n==1:
     arrived.set();release.wait(20)
     if MODE in ['tool-kill','parent-kill','shutdown']:response=tool('Bash',{'command':'python3 '+str(script)},'held_tool')
     else:response=tool('Write',{'path':str(project/'written.txt'),'content':'child control'},'write_one')
    elif MODE=='revoke' and n==2:
     wait(lambda:(project/'release-second').exists(),'second tool release missing')
     response=tool('Write',{'path':str(project/'second.txt'),'content':'second'},'write_two')
    else:response={'role':'assistant','content':'REPORT: child complete'}
  finish='tool_calls' if 'tool_calls' in response else 'stop'
  if request.get('stream'):
   delta=dict(response)
   if 'tool_calls' in delta:delta['tool_calls']=[dict(c,index=i) for i,c in enumerate(delta['tool_calls'])]
   body=('data: '+json.dumps({'choices':[{'index':0,'delta':delta}]})+'\n\ndata: '+json.dumps({'choices':[{'index':0,'delta':{},'finish_reason':finish}]})+'\n\ndata: [DONE]\n\n').encode()
   try:self.send_response(200);self.send_header('Content-Type','text/event-stream');self.send_header('Content-Length',str(len(body)));self.end_headers();self.wfile.write(body)
   except (BrokenPipeError,ConnectionResetError):pass
  else:self.answer({'choices':[{'message':response,'finish_reason':finish}],'usage':{'prompt_tokens':10,'completion_tokens':10}})
server=http.server.ThreadingHTTPServer(('127.0.0.1',0),Provider);threading.Thread(target=server.serve_forever,daemon=True).start()
(home/'config.toml').write_text(f'max_concurrent_children=1\n[dashboard]\nenabled=false\n[daemon]\nshutdown_grace_secs=2\n[model]\nbackend="custom"\nid="test/model"\nbase_url="http://127.0.0.1:{server.server_port}/v1"\napi_key="test-key-unique-token"\n[[grants]]\ntool="Spawn"\nscope="neutral:**"\n')
out=open(root/'daemon-output.log','w');daemon=subprocess.Popen([BIN,'daemon','start'],cwd=project,env=dict(os.environ,RESOLUTE_HOME=str(home)),stdin=subprocess.DEVNULL,stdout=out,stderr=out)
def events(sid):return [json.loads(l) for l in (home/'sessions'/sid/'events.jsonl').read_text().splitlines()]
def identity(pid):
 try:
  f=pathlib.Path(f'/proc/{pid}/stat').read_text().rsplit(')',1)[1].split();return dict(pid=pid,start=f[19],state=f[0])
 except FileNotFoundError:return None
try:
 wait(lambda:(home/'resolute.sock').exists(),'daemon socket missing')
 parent_wire=Wire('parent');operator=Wire('operator')
 parent=parent_wire.request({'type':'session.start','project_path':str(project),'model':'test/model','detach':False})['data']['session_id']
 parent_watch=Wire('parent-watch');parent_watch.send({'type':'session.attach','session_id':parent,'view':'events'});parent_watch.frame('attached')
 parent_wire.send({'type':'input','session_id':parent,'text':'PARENT_GOAL'})
 assert arrived.wait(12),'child never reached the provider'
 spawn=wait(lambda:next((e for e in events(parent) if e['type']=='subagent_spawn'),None),'parent never recorded its child');child=spawn['payload']['child_session']
 rows=operator.request({'type':'list','all':True});record('held_rows',rows=rows)
 child_row=next(r for r in rows['data']['sessions'] if r['session_id']==child)
 assert child_row['live'] is True,'running child is absent from the live registry'
 status=operator.request({'type':'status','session_id':child});assert status['type']=='reply','running child has no status'
 watcher=Wire('child');watcher.send({'type':'session.attach','session_id':child,'view':'events'});attached=watcher.frame('attached')
 assert attached['role']=='read_only','headless child acquired an interactive client'
 refused=watcher.request({'type':'input','session_id':child,'text':'SECOND_WRITER'})
 assert refused['type']=='error','headless child accepted another turn'
 assert counts['CHILD_GOAL']==1 and not (project/'written.txt').exists(),'attachment disturbed the original held turn'
 if MODE=='admission':
  wait(lambda:counts.get('PARENT_GOAL',0)>=3,'parent never attempted its second spawn')
  assert counts.get('SECOND_CHILD',0)==0,'child admission exceeded one live child'
  assert any(e['type']=='tool_result' and not e['payload'].get('success',True) for e in events(parent)),'second spawn did not record its refusal'
 if MODE=='orphan-permission':
  operator.request({'type':'end','session_id':parent});wait(lambda:any(e['type']=='session_end' for e in events(parent)),'parent did not end before child question')
 if MODE in ['model-kill','permission-kill']:
  if MODE=='permission-kill':
   release.set();pending=watcher.frame('perm.request')
   assert not (project/'written.txt').exists(),'pending permission already executed its write'
  began=time.monotonic();killed=operator.request({'type':'kill','session_id':child,'force':True});elapsed=time.monotonic()-began
  assert killed['type']=='reply' and elapsed<3,'killing a held model did not settle promptly'
  if MODE=='model-kill':assert not release.is_set(),'model kill control released the provider'
  else:
   refused=operator.request({'type':'perm.decide','session_id':child,'call_id':pending['call_id'],'answer':'y'})
   assert refused['type']=='error' and not (project/'written.txt').exists(),'killed child accepted a stale permission answer'
 else:
  release.set();ask=watcher.frame('perm.request')
  assert ask['session_id']==child and ask['facts'],'child permission question was not announced with its identity and facts'
  if MODE!='orphan-permission':
   parent_ask=wait(lambda:next((f for f in parent_watch.frames if f.get('type')=='perm.request' and f.get('session_id')==child),None),'parent watcher did not learn of child permission')
  if MODE=='late-permission':
   late=Wire('late');late.send({'type':'session.attach','session_id':child,'view':'events'})
   assert late.frame('attached')['role']=='read_only','late watcher acquired interactive control'
   assert late.frame('perm.request')['call_id']==ask['call_id'],'late watcher did not receive the pending question'
  answer='session' if MODE=='revoke' else 'y'
  replied=operator.request({'type':'perm.decide','session_id':child,'call_id':ask['call_id'],'answer':answer});assert replied['type']=='reply','child permission answer refused'
  if MODE!='orphan-permission':
   wait(lambda:any(f.get('type')=='perm.resolved' and f.get('session_id')==child for f in parent_watch.frames),'parent watcher did not learn permission was resolved')
  if MODE in ['tool-kill','parent-kill','shutdown']:
   wait(lambda:marker.exists() and marker.read_text().strip(),'child tool never ran');tool_identity=identity(int(marker.read_text()));assert tool_identity and tool_identity['state']!='Z','tool was not live before stop'
   if MODE=='shutdown':
    wait(lambda:counts.get('PARENT_GOAL',0)>=2,'parent still dispatching')
    operator.request({'type':'end','session_id':parent});wait(lambda:any(e['type']=='session_end' for e in events(parent)),'parent did not end')
    began=time.monotonic();daemon.terminate();daemon.wait(timeout=15);elapsed=time.monotonic()-began
    assert elapsed>=1.8,'child was omitted from the nonzero shutdown grace'
   else:
    target=parent if MODE=='parent-kill' else child
    reply=operator.request({'type':'kill','session_id':target,'force':True,'reason':'the operator gave this reason'});assert reply['type']=='reply','kill was not acknowledged'
   wait(lambda:identity(tool_identity['pid']) is None or identity(tool_identity['pid'])['state']=='Z','tool survived kill or shutdown')
  elif MODE=='revoke':
   wait(lambda:(project/'written.txt').exists(),'grant control did not write')
   grant=wait(lambda:next((e['seq'] for e in events(child) if e['type']=='perm_grant' and e['payload'].get('decision')=='granted_session'),None),'session grant not recorded')
   at=len(operator.frames);operator.send({'type':'grant.revoke','session_id':child,'grant_id':str(grant)})
   time.sleep(.1);(project/'release-second').write_text('release')
   revoked=wait(lambda:next((f for f in operator.frames[at:] if f.get('type') in ['reply','error']),None),'revocation did not settle')
   assert revoked['type']=='reply','live child could not revoke its grant'
   second=wait(lambda:next((f for f in watcher.frames if f.get('type')=='perm.request' and str(f.get('call_id','')).split(':question:')[0]=='write_two'),None),'revoked child grant did not ask again')
   assert not (project/'second.txt').exists(),'revoked grant still authorized a write'
   operator.request({'type':'perm.decide','session_id':child,'call_id':second['call_id'],'answer':'n'})
  else:wait(lambda:(project/'written.txt').exists(),'original child never completed its real write')
 wait(lambda:any(e['type']=='session_end' for e in events(child)),'child durable record has no ending')
 ending=next(e for e in events(child) if e['type']=='session_end')
 expected='killed' if MODE in ['model-kill','permission-kill','tool-kill','parent-kill','shutdown'] else 'completed'
 assert ending['payload']['final_state']==expected,'child ending disagrees with operator stop or normal completion'
 if MODE=='tool-kill':
  assert ending['payload'].get('reason_given')=='the operator gave this reason','the reason given for the kill did not reach the ending of the child it stopped: '+json.dumps(ending['payload'])
 if MODE=='parent-kill':
  said=ending['payload'].get('reason_given') or ''
  assert parent in said and 'the operator gave this reason' in said,'a child ended by its parent\'s kill reads as killed directly: '+json.dumps(ending['payload'])
 if daemon.poll() is None:
  wait(lambda:all(r['session_id']!=child for r in operator.request({'type':'list','all':False})['data']['sessions']),'completed child stayed registered')
  closed=watcher.frame('closed')
  assert closed['state']==expected,'watcher closure disagrees with durable ending'
  if MODE not in ['orphan-permission','parent-kill']:
   wait(lambda:any(f.get('type')=='closed' and f.get('session_id')==child for f in parent_watch.frames),'parent watcher did not learn child ended')
 if MODE=='owner-restore':
  ask=wait(lambda:next((f for f in parent_watch.frames if f.get('type')=='perm.request' and f.get('session_id')==parent and str(f.get('call_id','')).split(':question:')[0]=='parent_tool'),None),'resumed parent never asked to run its tool')
  operator.request({'type':'perm.decide','session_id':parent,'call_id':ask['call_id'],'answer':'y'})
  wait(lambda:marker.exists() and marker.read_text().strip(),'resumed parent tool never ran');tool_identity=identity(int(marker.read_text()))
  assert tool_identity and tool_identity['state']!='Z','resumed parent tool was not alive'
  reply=operator.request({'type':'kill','session_id':parent,'force':True})
  assert reply['type']=='reply','resumed parent did not settle'
  wait(lambda:identity(tool_identity['pid']) is None or identity(tool_identity['pid'])['state']=='Z','inline child failed to restore parent process ownership')
 result=dict(mode=MODE,root=str(root),parent=parent,child=child,events=events(child),frames=watcher.frames,tool_identity=tool_identity,counts=counts)
 (root/'result.json').write_text(json.dumps(result,indent=2));print(json.dumps(result),flush=True)
finally:
 release.set();(project/'release-second').write_text('release')
 for w in wires:
  try:w.sock.shutdown(socket.SHUT_RDWR)
  except OSError:pass
  w.sock.close()
 if daemon.poll() is None:
  daemon.terminate()
  try:daemon.wait(timeout=8)
  except subprocess.TimeoutExpired:daemon.kill();daemon.wait()
 if marker.exists() and tool_identity is None:tool_identity=identity(int(marker.read_text()))
 if tool_identity:
  now=identity(tool_identity['pid'])
  if now and now['start']==tool_identity['start'] and now['state']!='Z':os.kill(tool_identity['pid'],signal.SIGKILL)
 server.shutdown();out.close();print('fixture '+str(root),flush=True)
