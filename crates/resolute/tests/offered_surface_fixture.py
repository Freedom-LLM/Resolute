import http.server,json,os,pathlib,signal,socket,subprocess,sys,tempfile,threading,time
BIN=sys.argv[1];MODE=sys.argv[2];seen=[]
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
 def do_GET(self):self.send_json({'data':[{'id':'test/model'}]})
 def send_json(self,value):
  body=json.dumps(value).encode();self.send_response(200);self.send_header('Content-Length',str(len(body)));self.end_headers();self.wfile.write(body)
 def do_POST(self):
  request=json.loads(self.rfile.read(int(self.headers['Content-Length'])))
  real=any(m.get('role')=='user' and m.get('content')=='SURFACE_TURN' for m in request.get('messages',[]))
  if real:
   seen.append(request);record('provider_request',request=request);arrived.set()
   if len(seen)==1:
    release.wait(15);response=tool('Read',{'path':str(project/'proof.txt')},'read_control')
   else:response={'role':'assistant','content':'Read complete'}
  else:response={'role':'assistant','content':'read'}
  finish='tool_calls' if 'tool_calls' in response else 'stop'
  if request.get('stream'):
   delta=dict(response)
   if 'tool_calls' in delta:delta['tool_calls']=[dict(c,index=i) for i,c in enumerate(delta['tool_calls'])]
   body=('data: '+json.dumps({'choices':[{'index':0,'delta':delta}]})+'\n\ndata: '+json.dumps({'choices':[{'index':0,'delta':{},'finish_reason':finish}]})+'\n\ndata: [DONE]\n\n').encode()
   try:self.send_response(200);self.send_header('Content-Type','text/event-stream');self.send_header('Content-Length',str(len(body)));self.end_headers();self.wfile.write(body)
   except (BrokenPipeError,ConnectionResetError):pass
  else:self.send_json({'choices':[{'message':response,'finish_reason':finish}]})
server=http.server.ThreadingHTTPServer(('127.0.0.1',0),Provider);threading.Thread(target=server.serve_forever,daemon=True).start()
floor=lambda held:'disallowed_tools=['+','.join('"'+name+'"' for name in held+(['Bash'] if MODE=='forbidden' else []))+']\n'
settings=f'[dashboard]\nenabled=false\n[daemon]\nshutdown_grace_secs=0\n[web.search]\nprovider="none"\n[model]\nbackend="custom"\nid="test/model"\nbase_url="http://127.0.0.1:{server.server_port}/v1"\napi_key="test-key-unique-token"\n'
config=floor(['WebSearch'])+settings
(home/'config.toml').write_text(config);(project/'proof.txt').write_text('surface control content')
out=open(root/'daemon-output.log','w');daemon=subprocess.Popen([BIN,'daemon','start'],cwd=project,env=dict(os.environ,RESOLUTE_HOME=str(home)),stdin=subprocess.DEVNULL,stdout=out,stderr=out)
try:
 wait(lambda:(home/'resolute.sock').exists(),'daemon socket missing')
 operator=Wire('operator');worker=Wire('worker')
 reply=worker.request({'type':'session.start','project_path':str(project),'model':'test/model','detach':False});sid=reply['data']['session_id']
 before=operator.request({'type':'status','session_id':sid})['data'];record('prepared',status=before)
 assert 'WebSearch' not in before['tool_list'] and 'Read' in before['tool_list'],'preparation did not use configured tools'
 (home/'config.toml').write_text(floor([])+settings)
 worker.send({'type':'input','session_id':sid,'text':'SURFACE_TURN'})
 assert arrived.wait(10),'no actual provider turn was driven'
 actual=[t['function']['name'] for t in seen[0]['tools']]
 after=operator.request({'type':'status','session_id':sid})['data'];record('offered',status=after,actual=actual)
 assert 'WebSearch' not in actual and 'Read' in actual,'a configuration edited mid-session reached the running session'
 assert ('Bash' in actual)==(MODE!='forbidden'),'provider request ignored the tool floor or its control'
 assert sorted(after['tool_list'])==sorted(actual),'reported tools differ from tools sent to the provider'
 assert after['tool_count']==len(actual),'reported count differs from provider request'
 assert sorted(before['tool_list'])==sorted(actual),'prepared tools differ from the driven surface'
 assert before['tool_count']==len(actual),'prepared count differs from the driven surface'
 release.set()
 def events():return [json.loads(l) for l in (home/'sessions'/sid/'events.jsonl').read_text().splitlines()]
 wait(lambda:any(e['type']=='tool_result' and e['payload'].get('success') for e in events()),'offered Read never executed')
 wait(lambda:len(seen)>=2,'provider did not receive the actual tool result')
 assert any(m.get('role')=='tool' and 'surface control content' in str(m.get('content')) for m in seen[1]['messages']),'provider never saw the real Read result'
 print(json.dumps({'mode':MODE,'before':before,'after':after,'requests':seen,'events':events()}),flush=True)
finally:
 release.set()
 for w in wires:
  try:w.sock.shutdown(socket.SHUT_RDWR)
  except OSError:pass
  w.sock.close()
 if daemon.poll() is None:
  daemon.terminate()
  try:daemon.wait(timeout=10)
  except subprocess.TimeoutExpired:daemon.kill();daemon.wait()
 server.shutdown();out.close();print('fixture '+str(root),flush=True)
