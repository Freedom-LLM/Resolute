import http.server,json,os,pathlib,socket,subprocess,sys,tempfile,threading,time
binary=sys.argv[1];inline=False
root=pathlib.Path(tempfile.mkdtemp(prefix='child-grant-',dir=os.environ.get('RESOLUTE_GATE_SCRATCH')))
home=root/'home';project=root/'project';home.mkdir();project.mkdir()
counts={};wires=[];release=threading.Event(); next_call=threading.Event(); parent_call=threading.Event()
def wait(pred,why):
 deadline=time.monotonic()+8
 while time.monotonic()<deadline:
  found=pred()
  if found:return found
  time.sleep(.01)
 raise AssertionError(why)
class Wire:
 def __init__(self):
  self.frames=[];self.sock=socket.socket(socket.AF_UNIX);self.sock.connect(str(home/'resolute.sock'));wires.append(self)
  threading.Thread(target=self.read,daemon=True).start()
 def read(self):
  try:
   for line in self.sock.makefile():self.frames.append(json.loads(line))
  except (ValueError,OSError):pass
 def send(self,value):self.sock.sendall((json.dumps(value)+'\n').encode())
 def request(self,value):
  start=len(self.frames);self.send(value)
  return wait(lambda:next((f for f in self.frames[start:] if f['type'] in ['reply','error']),None),'request did not finish')
def tool(name,args,call):return {'role':'assistant','tool_calls':[{'id':call,'type':'function','function':{'name':name,'arguments':json.dumps(args)}}]}
class Provider(http.server.BaseHTTPRequestHandler):
 def log_message(self,*args):pass
 def do_GET(self):self.respond({'data':[{'id':'test/model'}]})
 def respond(self,body):
  body=json.dumps(body).encode();self.send_response(200);self.send_header('Content-Length',str(len(body)));self.end_headers();self.wfile.write(body)
 def do_POST(self):
  request=json.loads(self.rfile.read(int(self.headers['Content-Length'])))
  users=[m.get('content') for m in request.get('messages',[]) if m.get('role')=='user']
  who='child' if 'CHILD_GOAL' in users else 'parent' if 'PARENT_GOAL' in users else 'classifier'
  n=counts[who]=counts.get(who,0)+1
  if who=='parent' and n==1:response=tool('Write',{'path':str(project/'parent.txt'),'content':'parent'},'parent_write')
  elif who=='parent' and n==2:response=tool('Spawn',{'goal':'CHILD_GOAL','wait':inline,**({} if inline else {'canary':{'expected_sec':60}})},'spawn')
  elif who=='parent' and n==3:
   parent_call.wait(20);response=tool('Write',{'path':str(project/'parent-check.txt'),'content':'parent'},'parent_check')
  elif who=='child' and n==1:
   release.wait(20);response=tool('Write',{'path':str(project/'child.txt'),'content':'child'},'child_write')
  elif who=='child' and n==2:
   next_call.wait(20);response=tool('Write',{'path':str(project/'after-revoke.txt'),'content':'child'},'child_next')
  else:response={'role':'assistant','content':'write' if who=='classifier' else 'REPORT: complete'}
  finish='tool_calls' if 'tool_calls' in response else 'stop'
  if request.get('stream'):
   delta=dict(response)
   if 'tool_calls' in delta:delta['tool_calls']=[dict(c,index=i) for i,c in enumerate(delta['tool_calls'])]
   body=('data: '+json.dumps({'choices':[{'index':0,'delta':delta}]})+'\n\ndata: '+json.dumps({'choices':[{'index':0,'delta':{},'finish_reason':finish}]})+'\n\ndata: [DONE]\n\n').encode()
   self.send_response(200);self.send_header('Content-Type','text/event-stream');self.send_header('Content-Length',str(len(body)));self.end_headers();self.wfile.write(body)
  else:self.respond({'choices':[{'message':response,'finish_reason':finish}],'usage':{'prompt_tokens':10,'completion_tokens':10}})
server=http.server.ThreadingHTTPServer(('127.0.0.1',0),Provider);threading.Thread(target=server.serve_forever,daemon=True).start()
(home/'config.toml').write_text(f'[dashboard]\nenabled=false\n[model]\nbackend="custom"\nid="test/model"\nbase_url="http://127.0.0.1:{server.server_port}/v1"\napi_key="test-key"\n[[grants]]\ntool="Spawn"\nscope="neutral:**"\n')
output=open(root/'daemon.log','w');daemon=subprocess.Popen([binary,'daemon','start'],cwd=project,env=dict(os.environ,RESOLUTE_HOME=str(home)),stdin=subprocess.DEVNULL,stdout=output,stderr=output)
def events(sid):return [json.loads(line) for line in (home/'sessions'/sid/'events.jsonl').read_text().splitlines()]
try:
 wait(lambda:(home/'resolute.sock').exists(),'daemon did not start')
 parent=Wire();operator=Wire()
 sid=parent.request({'type':'session.start','project_path':str(project),'model':'test/model','detach':False})['data']['session_id']
 parent.send({'type':'input','session_id':sid,'text':'PARENT_GOAL'})
 ask=wait(lambda:next((f for f in parent.frames if f['type']=='perm.request' and str(f.get('call_id','')).split(':question:')[0]=='parent_write'),None),'parent write did not ask')
 assert operator.request({'type':'perm.decide','session_id':sid,'call_id':ask['call_id'],'answer':'folder'})['type']=='reply'
 wait(lambda:(project/'parent.txt').exists(),'parent grant control did not write')
 wait(lambda:counts.get('child',0)==1,'child did not start')
 assert any(e['type']=='perm_grant' and e['payload'].get('decision')=='granted_session' for e in events(sid)),'parent has no session grant'
 spawn=wait(lambda:next((e for e in events(sid) if e['type']=='subagent_spawn'),None),'child was not recorded')
 child=spawn['payload']['child_session'];watch=Wire();watch.send({'type':'session.attach','session_id':child,'view':'events'})
 release.set()
 wait(lambda:(project/'child.txt').exists(),'the live parent grant did not cover the child control')
 granted=next(e for e in events(sid) if e['type']=='perm_grant' and e['payload'].get('decision')=='granted_session')
 operator.send({'type':'grant.revoke','session_id':sid,'grant_id':str(granted['seq'])})
 parent_call.set()
 wait(lambda:any(e['type']=='grant_revoked' for e in events(sid)),'the parent revocation was not applied')
 acknowledged=wait(lambda:next((f for f in operator.frames if f['type']=='reply' and f.get('data',{}).get('revoked')==str(granted['seq'])),None),'the parent revoke was recorded but not acknowledged as applied')
 assert acknowledged['type']=='reply'
 parent_ask=next((f for f in parent.frames if f['type']=='perm.request' and str(f.get('call_id','')).split(':question:')[0]=='parent_check'),None)
 if parent_ask:assert watch.request({'type':'perm.decide','session_id':sid,'call_id':parent_ask['call_id'],'answer':'n'})['type']=='reply'
 next_call.set()
 child_result=wait(lambda:next((f for f in watch.frames if f['type']=='perm.request' and str(f.get('call_id','')).split(':question:')[0]=='child_next'),None) or (project/'after-revoke.txt').exists(),'the child next call did not finish its permission check')
 later_write=(project/'after-revoke.txt').exists()
 print(json.dumps({'child_first_write':True,'parent_revoke_recorded':True,'parent_revoke_acknowledged':True,'child_next_write':later_write,'child_next_asked':isinstance(child_result,dict)}),flush=True)
 assert not later_write,'child wrote after the parent grant was revoked'
 child_ask=child_result
 assert watch.request({'type':'perm.decide','session_id':child,'call_id':child_ask['call_id'],'answer':'n'})['type']=='reply'
 wait(lambda:any(e['type']=='session_end' for e in events(child)),'child did not finish')
 assert not (project/'after-revoke.txt').exists(),'denied child wrote'
 print(json.dumps({'parent_grant_applied':True,'child_first_write':True,'parent_revoke_recorded':True,'parent_revoke_acknowledged':True,'child_next_asked':True,'child_next_write':False}),flush=True)

finally:
 release.set();next_call.set();parent_call.set()
 for wire in wires:
  try:wire.sock.shutdown(socket.SHUT_RDWR)
  except OSError:pass
  wire.sock.close()
 if daemon.poll() is None:
  daemon.terminate()
  try:daemon.wait(timeout=8)
  except subprocess.TimeoutExpired:daemon.kill();daemon.wait()
 server.shutdown();output.close()
 import shutil
 shutil.rmtree(root)
