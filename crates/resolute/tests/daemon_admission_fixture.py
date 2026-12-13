import http.server,json,os,pathlib,signal,socket,subprocess,sys,tempfile,threading,time
BIN=sys.argv[1];MODE="control";LIMIT=int(sys.argv[2])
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
    n=2 if any(m.get('role')=='tool' for m in request.get('messages',[])) else 1
    if n==1:response=tool('Spawn',{'goal':'CHILD_GOAL','wait':'inline' in sys.argv[3:],**({} if 'inline' in sys.argv[3:] else {'canary':{'expected_sec':60}})},'spawn_one')
    elif MODE=='admission' and n==2:response=tool('Spawn',{'goal':'SECOND_CHILD','wait':'inline' in sys.argv[3:],**({} if 'inline' in sys.argv[3:] else {'canary':{'expected_sec':60}})},'spawn_two')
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
(home/'config.toml').write_text(f'max_concurrent_children=4\n[dashboard]\nenabled=false\n[daemon]\nmax_concurrent_sessions={LIMIT}\nshutdown_grace_secs=0\n[model]\nbackend="custom"\nid="test/model"\nbase_url="http://127.0.0.1:{server.server_port}/v1"\napi_key="test-key-unique-token"\n[[grants]]\ntool="Spawn"\nscope="neutral:**"\n')
out=open(root/'daemon-output.log','w');daemon=subprocess.Popen([BIN,'daemon','start'],cwd=project,env=dict(os.environ,RESOLUTE_HOME=str(home)),stdin=subprocess.DEVNULL,stdout=out,stderr=out)
def events(sid):return [json.loads(l) for l in (home/'sessions'/sid/'events.jsonl').read_text().splitlines()]
def identity(pid):
 try:
  f=pathlib.Path(f'/proc/{pid}/stat').read_text().rsplit(')',1)[1].split();return dict(pid=pid,start=f[19],state=f[0])
 except FileNotFoundError:return None
try:
 wait(lambda:(home/'resolute.sock').exists(),'daemon socket missing')
 operator=Wire('operator');parents=[];queued=[];ahead={}
 def start_parent(n):
  w=Wire('parent-'+str(n));reply=w.request({'type':'session.start','project_path':str(project),'model':'test/model','detach':False})
  record('admission',reply=reply)
  assert reply['type']=='reply','a full daemon refused a new session instead of queueing it: '+json.dumps(reply)
  if 'queued_behind' in reply['data']:
   queued.append((w,reply['data']['session_id']));ahead[reply['data']['session_id']]=reply['data']['queued_behind'];return False
  parents.append((w,reply['data']['session_id']));return True
 def states(sid):return [(e['payload']['to_state'],e['payload']['reason']) for e in events(sid) if e['type']=='session_state_change']
 if "concurrent" in sys.argv[3:]:
  barrier=threading.Barrier(12)
  def compete(n):barrier.wait();start_parent(n)
  threads=[threading.Thread(target=compete,args=(n,)) for n in range(12)]
  for t in threads:t.start()
  for t in threads:t.join(timeout=15)
  assert all(not t.is_alive() for t in threads),'admission did not settle'
  assert sum(row['kind']=='admission' for row in records)==12,'a concurrent start failed outside the admission protocol'
 else:
  for n in range(LIMIT+1):
   if not start_parent(n):break
 assert parents,'control parent was not admitted'
 first,parent=parents[0];first.send({'type':'input','session_id':parent,'text':'PARENT_GOAL'})
 if LIMIT==1:
  wait(lambda:any(e['type']=='tool_result' for e in events(parent)),'single-slot parent never attempted spawn')
  assert not arrived.is_set(),'one-slot daemon admitted a second execution'
  results=[e for e in events(parent) if e['type']=='tool_result']
  assert any(not e['payload'].get('success',True) for e in results),'single-slot spawn was not explicitly refused'
  print(json.dumps({'limit':LIMIT,'parents':len(parents),'results':results}),flush=True)
 else:
  reached=wait(lambda:arrived.is_set() or any(e['type']=='tool_result' and not e['payload'].get('success',True) for e in events(parent)),'the parent neither started a child nor was refused one') and arrived.is_set()
  record('child_capacity',reached=reached,parent_events=events(parent))
  assert reached,'parents consumed every slot and no child could be admitted'
  assert len(parents)==LIMIT-1,'child reservation did not bound top-level admission'
  rows=operator.request({'type':'list','all':False})['data']['sessions']
  holding=[r for r in rows if r.get('state')!='queued']
  assert len(holding)==LIMIT and all(r['live'] for r in holding),'daemon-wide count omitted an executing child: '+json.dumps(rows)
  assert len(rows)-len(holding)==len(queued),'a queued session is missing from the list or shown as holding a slot: '+json.dumps(rows)
  refused=operator.request({'type':'session.start','project_path':str(project),'model':'test/model','detach':True})
  assert refused['type']=='reply' and isinstance(refused['data'].get('queued_behind'),int),'a full daemon did not queue the next session: '+json.dumps(refused)
  late=refused['data']['session_id']
  wait(lambda:('queued','resource_limit') in states(late),'the queued session never logged its queued state')
  assert not any(to=='running' for to,_ in states(late)),'a queued session ran while the daemon was full'
  if len(parents)>1:
   other,pid=parents[1];other.send({'type':'input','session_id':pid,'text':'PARENT_GOAL'})
   wait(lambda:any(e['type']=='tool_result' for e in events(pid)),'second parent never attempted spawn')
   assert any(not e['payload'].get('success',True) for e in events(pid) if e['type']=='tool_result'),'full daemon admitted another child'
  if queued:
   queued.sort(key=lambda waiting:ahead[waiting[1]])
   _,first_waiting=queued[0]
   assert ('queued','resource_limit') in states(first_waiting),'the parent past the limit was not queued'
   _,holder=parents[0]
   release.set()
   killed=operator.request({'type':'kill','session_id':holder,'force':True})
   assert killed['type']=='reply',json.dumps(killed)
   wait(lambda:('running','slot_available') in states(first_waiting),'a queued session did not start when a slot opened',30)
   if len(queued)>1:
    _,withdrawn=queued[-1]
    gone=operator.request({'type':'kill','session_id':withdrawn,'force':True})
    assert gone['type']=='reply',json.dumps(gone)
    wait(lambda:any(to=='killed' for to,_ in states(withdrawn)),'a queued session could not be killed',15)
    assert not any(to=='running' for to,_ in states(withdrawn)),'a withdrawn queued session ran'
  print(json.dumps({'limit':LIMIT,'parents':len(parents),'queued':len(queued),'rows':rows,'refused':refused}),flush=True)
finally:
 release.set()
 for w in wires:
  try:w.sock.shutdown(socket.SHUT_RDWR)
  except OSError:pass
  w.sock.close()
 if daemon.poll() is None:
  daemon.terminate()
  try:daemon.wait(timeout=12)
  except subprocess.TimeoutExpired:daemon.kill();daemon.wait()
 server.shutdown();out.close()
 print('fixture '+str(root),flush=True)
