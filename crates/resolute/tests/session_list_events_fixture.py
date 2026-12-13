import sys,os,json,pathlib,threading,time,subprocess,socket,signal,tempfile,http.server,urllib.request,urllib.parse,urllib.error
BIN=sys.argv[1]
class Wire:
    def __init__(self, path, name, record):
        self.name, self.record, self.frames = name, record, []
        self.sock = socket.socket(socket.AF_UNIX)
        self.sock.connect(str(path))
        threading.Thread(target=self.read, daemon=True).start()
    def read(self):
        try:
            for line in self.sock.makefile():
                value=json.loads(line)
                self.frames.append(value)
                self.record('wire', connection=self.name, frame=value)
        except (OSError,ValueError) as e:
            self.record('wire_end', connection=self.name, reason=str(e))
    def send(self,value):
        self.record('send',connection=self.name,frame=value)
        self.sock.sendall((json.dumps(value)+'\n').encode())
    def wait(self,predicate,timeout=25,start=0):
        until=time.monotonic()+timeout
        while time.monotonic()<until:
            found=next((v for v in self.frames[start:] if predicate(v)),None)
            if found is not None:return found
            time.sleep(.01)
        raise AssertionError(f'{self.name}: bounded frame missing')
    def request(self,value,predicate=lambda v:v.get('type') in ('reply','error')):
        start=len(self.frames);self.send(value);return self.wait(predicate,start=start)
    def close(self):
        try:self.sock.shutdown(socket.SHUT_RDWR)
        except OSError:pass
        self.sock.close()

def tool(name,args,call):
    return {'role':'assistant','tool_calls':[{'id':call,'type':'function','function':{'name':name,'arguments':json.dumps(args)}}]}

def serve_provider(handler):
    class Provider(http.server.BaseHTTPRequestHandler):
        def log_message(self,*args):pass
        def do_GET(self):
            body=json.dumps({'data':[{'id':'test/model','context_length':8192}]}).encode()
            self.send_response(200);self.send_header('Content-Length',str(len(body)));self.end_headers();self.wfile.write(body)
        def do_POST(self):
            request=json.loads(self.rfile.read(int(self.headers['Content-Length'])))
            response=handler(request)
            finish='tool_calls' if 'tool_calls' in response else 'stop'
            if request.get('stream'):
                delta=dict(response)
                if 'tool_calls' in delta:
                    delta['tool_calls']=[dict(c,index=i) for i,c in enumerate(delta['tool_calls'])]
                frames=[{'choices':[{'index':0,'delta':delta}]},{'choices':[{'index':0,'delta':{},'finish_reason':finish}],'usage':{'prompt_tokens':90,'completion_tokens':10}}]
                body=(''.join('data: '+json.dumps(f)+'\n\n' for f in frames)+'data: [DONE]\n\n').encode();ctype='text/event-stream'
            else:
                body=json.dumps({'choices':[{'message':response,'finish_reason':finish}],'usage':{'prompt_tokens':90,'completion_tokens':10}}).encode();ctype='application/json'
            try:
                self.send_response(200);self.send_header('Content-Type',ctype);self.send_header('Content-Length',str(len(body)));self.end_headers();self.wfile.write(body)
            except (BrokenPipeError,ConnectionResetError):pass
    server=http.server.ThreadingHTTPServer(('127.0.0.1',0),Provider)
    threading.Thread(target=server.serve_forever,daemon=True).start()
    return server

def wait_for(predicate,timeout=20):
    until=time.monotonic()+timeout
    while time.monotonic()<until:
        value=predicate()
        if value:return value
        time.sleep(.02)
    raise AssertionError('bounded fixture condition missing')

class HTTPStream:
 def __init__(self,root,url,record):
  self.root=root;root.mkdir();self.record=record;self.name=root.name;self.messages=[];self.eof=False
  parsed=urllib.parse.urlsplit(url);self.origin=parsed.scheme+'://'+parsed.netloc
  launch=urllib.parse.parse_qs(parsed.fragment)['t'][0]
  request=urllib.request.Request(self.origin+'/api/hello',data=json.dumps({'launch':launch}).encode(),headers={'Content-Type':'application/json','Origin':self.origin})
  with urllib.request.urlopen(request,timeout=10) as response:hello=json.load(response)
  self.token=hello['token']
  if hello.get('password_required'):
   action='unlock' if hello.get('password_set') else 'password_setup'
   request=urllib.request.Request(self.origin+'/api/devices',data=json.dumps({'action':action,'password':'correct horse battery'}).encode(),headers={'Content-Type':'application/json','Origin':self.origin,'x-resolute-token':self.token})
   with urllib.request.urlopen(request,timeout=10) as response:assert response.status==200,'fixture password unlock failed'
  request=urllib.request.Request(self.origin+'/api/stream',headers={'x-resolute-token':self.token})
  self.response=urllib.request.urlopen(request,timeout=35)
  self.record('http_stream_open',client=self.name,status=self.response.status)
  self.thread=threading.Thread(target=self.read,daemon=True);self.thread.start()
 def read(self):
  try:
   for line in self.response:
    if line.strip():
     frame=json.loads(line);self.messages.append(frame);self.record('http_frame',client=self.name,frame=frame)
  except Exception as e:self.record('http_stream_error',client=self.name,error=repr(e))
  finally:self.eof=True;self.record('http_stream_eof',client=self.name)
 def frames(self):return self.messages[:]
 def select(self,label,sid):
  before=len(self.messages);self.call({'type':'session.attach','session_id':sid,'view':'events'})
  wait(lambda:any(f.get('type')=='attached' and f.get('session_id')==sid for f in self.messages[before:]),'HTTP stream did not attach to '+label)
 def call(self,msg):
  self.record('http_send',client=self.name,frame=msg)
  request=urllib.request.Request(self.origin+'/api/call',data=json.dumps(msg).encode(),headers={'Content-Type':'application/json','Origin':self.origin,'x-resolute-token':self.token})
  try:
   with urllib.request.urlopen(request,timeout=28) as response:value={'status':response.status,'body':response.read().decode()}
  except urllib.error.HTTPError as e:value={'status':e.code,'body':e.read().decode()}
  self.record('http_reply',client=self.name,request=msg,reply=value);return value
 def save(self):
  (self.root/'transport.json').write_text(json.dumps({'frames':self.frames(),'eof':self.eof},indent=2))
 def close(self):
  self.save()
  try:self.response.fp.raw._sock.shutdown(socket.SHUT_RDWR)
  except (AttributeError,OSError):pass
  self.thread.join(2)
  try:self.response.close()
  except Exception:pass


root=pathlib.Path(tempfile.mkdtemp(prefix='session-list-events-',dir=os.environ.get('RESOLUTE_GATE_SCRATCH')))
home=root/'home';project=root/'project';home.mkdir();project.mkdir()
raw=open(root/'raw.jsonl','w',buffering=1);lock=threading.Lock();wires=[];pages=[];release=threading.Event();arrived=threading.Event();counts={}
def record(kind,**values):
 with lock:raw.write(json.dumps(dict(t=time.monotonic(),kind=kind,**values))+'\n')
def wait(pred,what,seconds=15):
 try:return wait_for(pred,seconds)
 except AssertionError:raise AssertionError(what)
def wire(name):
 w=Wire(home/'resolute.sock',name,record);wires.append(w);return w
def events(sid):return [json.loads(l) for l in (home/'sessions'/sid/'events.jsonl').read_text().splitlines()]
def handler(request):
 users=[m.get('content') for m in request.get('messages',[]) if m.get('role')=='user']
 who='CHILD' if 'CHILD' in users else 'PARENT'
 counts[who]=counts.get(who,0)+1;record('provider',who=who,count=counts[who])
 if who=='CHILD':arrived.set();release.wait(20);return {'role':'assistant','content':'REPORT: child completed'}
 if counts[who]==1:return tool('Spawn',{'goal':'CHILD','wait':False,'canary':{'expected_sec':60}},'spawn_one')
 return {'role':'assistant','content':'parent completed'}
provider=serve_provider(handler)
(home/'config.toml').write_text(f'[dashboard]\nenabled=true\nport=0\n[daemon]\nshutdown_grace_secs=0\n[model]\nbackend="custom"\nid="test/model"\nbase_url="http://127.0.0.1:{provider.server_port}/v1"\napi_key="test-key"\n[[grants]]\ntool="Spawn"\nscope="neutral:**"\n')
out=open(root/'daemon.log','w');daemon=subprocess.Popen([BIN,'daemon','start'],cwd=project,env=dict(os.environ,RESOLUTE_HOME=str(home)),stdin=subprocess.DEVNULL,stdout=out,stderr=out)
def notifications(page):return sum(f.get('type')=='sessions.changed' for f in page.frames())
def changed(before,why):
 for i,page in enumerate(pages):
  wait(lambda:notifications(page)>before[i],why+' did not invalidate idle page '+str(i))
  assert not any(f.get('type')=='attached' for f in page.frames()),'the list watcher attached to a session'
  assert all(set(f)=={'type'} for f in page.frames() if f.get('type')=='sessions.changed'),'list invalidation exposed session data'
def current(page):return json.loads(page.call({'type':'list','all':True})['body'])['messages'][0]['data']['sessions']
try:
 wait(lambda:(home/'resolute.sock').exists(),'socket absent');op=wire('operator')
 for i in range(2):
  url=op.request({'type':'dashboard'})['data']['url']
  page=HTTPStream(root/('http'+str(i)),url,record);pages.append(page)
  assert current(page)==[],'initial list was not empty'
 before=[notifications(p) for p in pages]
 op.request({'type':'version'});time.sleep(.05)
 assert [notifications(p) for p in pages]==before,'a read-only command emitted a list change'
 holder=wire('holder');sid=holder.request({'type':'session.start','project_path':str(project),'model':'test/model','detach':False})['data']['session_id']
 changed(before,'top-level registration')
 for p in pages:assert any(r['session_id']==sid and r['live'] for r in current(p)),'notification arrived without the new live session'
 before=[notifications(p) for p in pages]
 holder.send({'type':'input','session_id':sid,'text':'PARENT'})
 assert arrived.wait(12),'child provider turn never started'
 child=wait(lambda:next((e['payload']['child_session'] for e in events(sid) if e['type']=='subagent_spawn'),None),'child spawn absent')
 changed(before,'child registration')
 for p in pages:assert any(r['session_id']==child and r['live'] for r in current(p)),'child notification did not correspond to live work'
 before=[notifications(p) for p in pages];release.set()
 changed(before,'child removal')
 for p in pages:assert any(r['session_id']==child and not r['live'] for r in current(p)),'child removal notification preceded registry removal'
 assert any(e['type']=='session_end' for e in events(child)),'child did not durably end'
 before=[notifications(p) for p in pages];op.request({'type':'end','session_id':sid})
 changed(before,'parent ending')
 for p in pages:assert any(r['session_id']==sid and not r['live'] for r in current(p)),'ending notification preceded settled state'
 assert any(e['type']=='session_end' for e in events(sid)),'parent did not durably end'
 before=[notifications(p) for p in pages];op.request({'type':'session.rename','session_id':sid,'label':'a name an operator gave it'})
 changed(before,'a rename')
 for p in pages:assert any(r['session_id']==sid and r.get('label')=='a name an operator gave it' for r in current(p)),'the rename notification arrived before the new label was readable'
 before=[notifications(p) for p in pages];op.request({'type':'session.pin','session_id':sid,'pinned':True})
 changed(before,'a pin')
 for p in pages:assert any(r['session_id']==sid and r.get('pinned') for r in current(p)),'the pin notification arrived before the pin was readable'
 before=[notifications(p) for p in pages];removed=op.request({'type':'session.forget','session_id':sid})['data']['removed']
 assert sorted(removed)==sorted([sid,child]),'removing a session took something other than it and its family: '+str(removed)
 changed(before,'a forget')
 for p in pages:assert not any(r['session_id']==sid for r in current(p)),'a page still lists a session the daemon has deleted'
 print(json.dumps({'root':str(root),'notifications':[notifications(p) for p in pages],'provider_counts':counts}),flush=True)
finally:
 release.set()
 for p in pages:p.close()
 for w in wires:w.close()
 daemon.terminate()
 try:daemon.wait(10)
 except subprocess.TimeoutExpired:daemon.kill();daemon.wait()
 provider.shutdown();out.close();raw.close()
