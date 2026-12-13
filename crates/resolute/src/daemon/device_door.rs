use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};
use std::collections::HashMap;
use serde_json::{Value, json};
use crate::storage::{Layout, atomic, perms::{Policy, Class}};

std::thread_local! { static DEVICE_SOURCE: std::cell::Cell<Option<bool>> = const { std::cell::Cell::new(None) }; }

pub(crate) fn source_is_at_home() -> bool {
    DEVICE_SOURCE.with(|source| source.get()).unwrap_or(false)
}

pub(crate) fn with_device_source<T>(at_home:bool,run:impl FnOnce()->T)->T {
    DEVICE_SOURCE.with(|source|{let prior=source.replace(Some(at_home));let result=run();source.set(prior);result})
}

pub const CONTRACT: &str = "resolute-device/1";
pub const DETAIL_MAX: usize = 4096;
pub const BODY_MAX: usize = 8192;
pub const RATE: usize = 30;
pub const QUEUE_MAX: usize = 64;
pub(crate) const QUEUED_EXPIRY_SECS: u64 = 15 * 60;
const PAGE: usize = 64;

struct EventPosition {
    home:PathBuf,
    key:String,
    cursor:u64,
    offset:u64,
    inode:u64,
}

fn device_event_positions()->&'static Mutex<std::collections::VecDeque<EventPosition>> {
    static POSITIONS: OnceLock<Mutex<std::collections::VecDeque<EventPosition>>> = OnceLock::new();
    POSITIONS.get_or_init(||Mutex::new(std::collections::VecDeque::new()))
}

fn remember_device_position(home:&Path,key:&str,cursor:u64,offset:u64,inode:u64) {
    let mut positions=device_event_positions().lock().unwrap_or_else(|error|error.into_inner());
    positions.retain(|position|position.home!=home||position.key!=key||position.cursor!=cursor);
    positions.push_back(EventPosition {home:home.into(),key:key.into(),cursor,offset,inode});
    while positions.len()>1024 {positions.pop_front();}
}


fn now() -> u64 { crate::agents::wake::epoch_now() }
fn mutex(home: &Path) -> Arc<Mutex<()>> {
    static LOCKS: OnceLock<Mutex<HashMap<PathBuf, Arc<Mutex<()>>>>> = OnceLock::new();
    LOCKS.get_or_init(|| Mutex::new(HashMap::new())).lock().unwrap_or_else(|e| e.into_inner()).entry(home.into()).or_insert_with(|| Arc::new(Mutex::new(()))).clone()
}
fn read_device_book(path: &Path, fallback: Value) -> Result<Value, String> {
    match crate::storage::atomic::read_regular(path) { Ok(bytes) => serde_json::from_slice(&bytes).map_err(|error| error.to_string()), Err(error) if error.kind()==std::io::ErrorKind::NotFound => Ok(fallback), Err(error)=>Err(error.to_string()) }
}
fn save_device_book(path: &Path, value: &Value) -> Result<(), String> {
    atomic::write_replace(path,&serde_json::to_vec(value).map_err(|e|e.to_string())?,Policy::default(),Class::Private).map_err(|e|e.to_string())
}
fn locked<T>(home: &Path, run: impl FnOnce()->Result<T,String>) -> Result<T,String> {
    use std::os::unix::fs::OpenOptionsExt;
    use std::os::fd::AsRawFd;
    std::fs::create_dir_all(home).map_err(|e|e.to_string())?;
    let lock=atomic::open_regular_for_write(std::fs::OpenOptions::new().create(true).truncate(false).read(true).write(true).mode(0o600), libc::O_NOFOLLOW, &home.join(crate::storage::lock::lock_name_of("device_keys"))).map_err(|e|e.to_string())?;
    // SAFETY: flock receives an open file descriptor held for the entire operation.
    if unsafe { libc::flock(lock.as_raw_fd(),libc::LOCK_EX) } != 0 {return Err(std::io::Error::last_os_error().to_string());}
    run()
}

pub const KEYS_FILE: &str = "device_keys.json";
pub const WAKES_FILE: &str = "device_wakes.json";

pub fn keys_path(home: &std::path::Path) -> std::path::PathBuf {
    home.join(KEYS_FILE)
}

pub fn revoke_agent(home: &Path, agent: &str) -> Result<usize, String> {
    locked(home, || {
        let path = keys_path(home);
        let mut book = read_device_book(&path, json!([]))?;
        let rows = book.as_array_mut().ok_or("The device key file is not a list.")?;
        let mut changed = Vec::new();
        for row in rows {
            let agents = row["agents"].as_array_mut().ok_or("A device key's agents are not a list.")?;
            let before = agents.len();
            agents.retain(|held| held.as_str() != Some(agent));
            if agents.len() != before {
                changed.push(row["name"].as_str().unwrap_or_default().to_string());
            }
        }
        if !changed.is_empty() {
            save_device_book(&path, &book)?;
            for name in &changed {
                audit(home, name, json!({"type": "agent_uninstalled", "agent": agent}))?;
            }
        }
        Ok(changed.len())
    })
}

pub fn keys_command(home: &Path, args: &[&str], cwd: &Path) -> Result<String,String> {
    if matches!(args, ["add" | "revoke", ..]) { crate::cli::operator_act::outside_a_tool_tree("resolute devices keys")?; }
    locked(home,|| {
        let path=keys_path(home);let mut book=read_device_book(&path,json!([]))?;
        let rows=book.as_array_mut().ok_or("The device key file is not a list.")?;
        match args {
            ["add",name,tail @ ..] => {
                if name.is_empty()||name.len()>64||!name.chars().all(|c|c.is_ascii_alphanumeric()||c=='-'||c=='_') {return Err("Device key name must be 1 through 64 letters, digits, hyphens or underscores.".into());}
                let mut agents=Vec::new();let mut rest=tail;
                while let ["--agent",agent,next @ ..]=rest { if agent.is_empty()||agent.len()>128 {return Err("--agent needs an agent name.".into());}agents.push(*agent);rest=next; }
                if !rest.is_empty()||agents.is_empty(){return Err("usage: resolute devices keys add <name> --agent <agent> [--agent <agent>]".into());}
                if rows.iter().any(|row|row["name"]==*name){return Err("A device key already has that name. Use a new name for a new key.".into());}
                let key=super::browser::mint()?;
                rows.push(json!({"name":name,"agents":agents,"sha256":crate::events::log::sha256_hex(key.as_bytes()),"project":cwd.canonicalize().map_err(|e|e.to_string())?,"revoked":false,"made_at":now()}));
                save_device_book(&path,&book)?;audit(home,name,json!({"type":"key_added"}))?;
                Ok(format!("{key}\n"))
            }
            ["list"]|[] => Ok(rows.iter().map(|row|format!("{}  {}  {}\n",row["name"].as_str().unwrap_or_default(),if row["revoked"]==true{"revoked"}else{"active"},row["agents"].as_array().unwrap_or(&Vec::new()).iter().filter_map(Value::as_str).collect::<Vec<_>>().join(", "))).collect()),
            ["revoke",name] => {
                let row=rows.iter_mut().find(|row|row["name"]==*name).ok_or("No device key has that name.")?;row["revoked"]=json!(true);save_device_book(&path,&book)?;audit(home,name,json!({"type":"key_revoked"}))?;Ok(format!("Device key {name} revoked.\n"))
            }
            _=>Err("usage: resolute devices keys add <name> --agent <agent> | list | revoke <name>".into()),
        }
    })
}

fn authenticate(home: &Path, authorization: Option<&str>) -> Result<(String,Option<Value>),String> {
    let key=authorization.and_then(|value|value.strip_prefix("Device ")).unwrap_or_default();
    let digest=crate::events::log::sha256_hex(key.as_bytes());
    let book=read_device_book(&keys_path(home),json!([]))?;
    let mut found=None;
    for row in book.as_array().ok_or("The device key file is not a list.")? {
        if super::webhook::constant_time_eq(row["sha256"].as_str().unwrap_or_default().as_bytes(),digest.as_bytes()) {found=Some(row.clone());}
    }
    let name=found.as_ref().and_then(|row|row["name"].as_str()).unwrap_or("<unauthenticated>").to_string();
    Ok((name,found.filter(|row|row["revoked"]!=true)))
}

pub(crate) fn failure(code: &str, message: impl Into<String>) -> (u16,Value) {
    let status=match code {"bad_key"=>401,"not_allowed"=>403,"unknown_agent"=>404,"too_large"=>413,"rate_limited"=>429,"not_armed"|"over_budget"=>409,"unavailable"=>503,_=>400};
    let mut body=json!({"code":code,"message":message.into()});
    if matches!(code,"rate_limited"|"unavailable"){body["retry_after"]=json!(60);}
    (status,body)
}

struct RefusalWindow {
    at:u64,
    count:u64,
    at_home:bool,
    error:Value,
}

fn refusal_windows() -> &'static Mutex<HashMap<(PathBuf,String),RefusalWindow>> {
    static WINDOWS: OnceLock<Mutex<HashMap<(PathBuf,String),RefusalWindow>>> = OnceLock::new();
    WINDOWS.get_or_init(||Mutex::new(HashMap::new()))
}

fn summarize_refusals(home: &Path, even_within_the_minute: bool) {
    let mut windows=refusal_windows().lock().unwrap_or_else(|e|e.into_inner());
    for ((root,name),window) in windows.iter_mut() {
        if root!=home||window.count==0||(!even_within_the_minute&&window.at+60>now()){continue;}
        let event=json!({"type":"refusal_summary","count":window.count,"error":window.error});
        if super::device_record::append_an_entry(root,&super::device_record::Entry {device:name,label:name,level:"none",action:"device.refusals",session_id:None,outcome:&event.to_string(),at_home:window.at_home}).is_ok(){window.at=now();window.count=0;window.at_home=true;}
    }
}

pub(crate) fn summarize_refusals_before_the_stop(home: &Path) {
    summarize_refusals(home, true);
}

fn audit(home: &Path, name: &str, mut event: Value) -> Result<(),String> {
    let unauthenticated=event.as_object_mut().and_then(|fields|fields.remove("_unauthenticated")).and_then(|value|value.as_bool()).unwrap_or(false);
    let at_home=DEVICE_SOURCE.with(|source|source.get()).unwrap_or_else(||matches!(event["type"].as_str(),Some("key_added"|"key_revoked")));
    if name == "<unauthenticated>" || unauthenticated {
        static WORKERS: OnceLock<Mutex<std::collections::HashSet<PathBuf>>> = OnceLock::new();
        let mut windows=refusal_windows().lock().unwrap_or_else(|e|e.into_inner());
        let mut workers=WORKERS.get_or_init(||Mutex::new(std::collections::HashSet::new())).lock().unwrap_or_else(|e|e.into_inner());
        if workers.insert(home.into()) {
            let worker_home=home.to_path_buf();
            let spawned=std::thread::Builder::new().name("device-refusal-summary".into()).spawn(move||loop {
                std::thread::sleep(std::time::Duration::from_secs(60));
                summarize_refusals(&worker_home, false);
            });
            if let Err(error)=spawned{workers.remove(home);return Err(error.to_string());}
        }
        drop(workers);
        let window=windows.entry((home.into(),name.into())).or_insert(RefusalWindow {at:0,count:0,at_home:true,error:Value::Null});
        window.count=window.count.saturating_add(1);window.at_home&=at_home;window.error=event["error"].clone();
        if window.at+60>now(){return Ok(());}
        let event=json!({"type":"refusal_summary","count":window.count,"error":window.error});
        super::device_record::append_an_entry(home,&super::device_record::Entry {device:name,label:name,level:"none",action:"device.refusals",session_id:None,outcome:&event.to_string(),at_home:window.at_home})?;
        window.at=now();window.count=0;window.at_home=true;return Ok(());
    }
    super::device_record::append_an_entry(home,&super::device_record::Entry {device:name,label:name,level:"none",action:event["type"].as_str().unwrap_or("device"),session_id:event["session_id"].as_str(),outcome:&event.to_string(),at_home})
}

fn device_wake_state(home:&Path)->Result<Value,String>{read_device_book(&home.join(WAKES_FILE),json!([]))}
fn update_device_wake(home:&Path,id:&str,body:Value)->Result<(),String>{
    let held=mutex(home);let _held=held.lock().unwrap_or_else(|e|e.into_inner());
    let mut states=device_wake_state(home)?;let row=states.as_array_mut().ok_or("The device wake file is not a list.")?.iter_mut().find(|row|row["wake_id"]==id).ok_or("The admitted wake is missing.")?;
    for (key,value) in body.as_object().ok_or("The wake update is not an object.")? {row[key]=value.clone();}
    let by=row["by"].as_str().unwrap_or("<unauthenticated>").to_string();let at_home=row["at_home"].as_bool().unwrap_or(false);let event=wake_status_event(row);save_device_book(&home.join(WAKES_FILE),&states)?;with_device_source(at_home,||audit(home,&by,event))
}

fn wake_status_event(row:&Value)->Value{
    let mut wake=json!({"wake_id":row["wake_id"],"status":row["status"]});
    for field in ["session_id","reason"]{if let Some(value)=row.get(field).filter(|value|!value.is_null()){wake[field]=value.clone();}}
    json!({"type":"wake_status","wake":wake})
}

fn device_string_field<'a>(body:&'a Value,key:&str)->Result<&'a str,(u16,Value)>{body.get(key).and_then(Value::as_str).ok_or_else(||failure("bad_request",format!("{key} must be a string.")))}
fn outcome(outcome:&crate::agents::wake::Outcome)->(u16,Value){
    use crate::agents::wake::Outcome;
    match outcome{Outcome::NotArmed{..}=>failure("not_armed","The agent is not in service."),Outcome::OverBudget{message}=>failure("over_budget",message),Outcome::NoManifest{detail}=>failure("unknown_agent",detail),Outcome::Refused{why}=>failure("not_allowed",why),_=>failure("unavailable","The agent could not admit this wake.")}
}

pub(crate) fn refuse(home:&Path,authorization:Option<&str>,code:&str,message:&str)->(u16,Value){
    let response=failure(code,message);
    let (name,key)=authenticate(home,authorization).unwrap_or_else(|_|("<unauthenticated>".into(),None));
    match audit(home,&name,json!({"type":"refusal","error":response.1,"_unauthenticated":key.is_none()})){Ok(())=>response,Err(_)=>failure("unavailable","The device refusal could not be recorded.")}
}

fn away_during_lockdown(home: &Path) -> bool {
    !source_is_at_home() && super::devices::locked_down(home)
}

fn expire_queued_locked(home: &Path) -> Result<(), String> {
    let mut states=device_wake_state(home)?;
    let rows=states.as_array_mut().ok_or("The device wake file is not a list.")?;
    let mut expired=Vec::new();
    let mut changed=false;
    for row in rows.iter_mut() {
        let made = row["made_at"].as_u64().unwrap_or(0);
        let at = now();
        if row["status"]=="queued" && (at < made || at >= made.saturating_add(QUEUED_EXPIRY_SECS)) {
            let id=row["wake_id"].as_str().ok_or("An expired device wake has no id.")?;
            let agent=row["agent"].as_str().ok_or("An expired device wake has no agent.")?;
            crate::agents::waiting::discard_device(&Layout::at(home),agent,id,Policy::default())?;
            row["status"]=json!("refused");row["reason"]=json!(if at < made { "The machine clock moved back past this held device wake, so its fifteen-minute expiry cannot be verified. Send another id to retry." } else { "The device wake was held too long (15 minutes)." });expired.push(row.clone());
        }
        if made > at { row["made_at"]=json!(at); changed=true; }
    }
    if expired.is_empty() && !changed { return Ok(()); }
    save_device_book(&home.join(WAKES_FILE),&states)?;
    for row in expired {with_device_source(row["at_home"].as_bool().unwrap_or(false),||audit(home,row["by"].as_str().unwrap_or("<unauthenticated>"),wake_status_event(&row)))?;}
    Ok(())
}

pub(crate) fn expire_queued(home: &Path) -> Result<(), String> {
    let held=mutex(home);let _lock=held.lock().unwrap_or_else(|e|e.into_inner());expire_queued_locked(home)
}

pub(crate) fn dispatch(home:&Path,method:&str,path:&str,authorization:Option<&str>,body:Value)->(u16,Value){
    let held=mutex(home);let lock=held.lock().unwrap_or_else(|e|e.into_inner());
    let (name,key)=match authenticate(home,authorization){Ok(value)=>value,Err(_)=>return refuse(home,authorization,"unavailable","The device key file could not be read.")};
    let unauthenticated=key.is_none();
    let result=(||->Result<(u16,Value),(u16,Value)>{
        if away_during_lockdown(home) { return Err(failure("not_allowed","Resolute is locked down; device keys work only from home until it is lifted.")); }
        let key=key.ok_or_else(||failure("bad_key","The device key is absent, unknown or revoked."))?;
        if !body.is_object(){return Err(failure("bad_request","body must be an object."));}
        if device_string_field(&body,"contract")? != CONTRACT{return Err(failure("unsupported_contract",format!("Supported contract: {CONTRACT}.")));}
        let route=path.split('?').next().unwrap_or(path);
        if route=="/device/v1/hello"&&method=="POST" {return Ok((200,json!({"contract":CONTRACT,"daemon_version":env!("CARGO_PKG_VERSION"),"agents":key["agents"],"limits":{"wakes_per_minute":RATE,"detail_max_bytes":DETAIL_MAX,"body_max_bytes":BODY_MAX,"queue_max":QUEUE_MAX,"queue_scope":"agent","queue_expiry_secs":QUEUED_EXPIRY_SECS}})));}
        if matches!(route,"/device/v1/status"|"/device/v1/wake") { expire_queued_locked(home).map_err(|_|failure("unavailable","Held device wakes could not be expired safely."))?; }
        if route=="/device/v1/status"&&method=="POST" {
            let id=device_string_field(&body,"wake_id")?;let states=device_wake_state(home).map_err(|_|failure("unavailable","The wake record could not be read."))?;
            return states.as_array().ok_or_else(||failure("unavailable","The wake record is not a list."))?.iter().find(|row|row["wake_id"]==id&&row["by"]==name).map(|row|{let mut reply=json!({"status":row["status"]});for field in ["session_id","answer","reason"]{if let Some(value)=row.get(field).filter(|value|!value.is_null()){reply[field]=value.clone();}}(200,reply)}).ok_or_else(||failure("bad_request","wake_id is not a wake belonging to this key."));
        }
        if route!="/device/v1/wake"||method!="POST"{return Err(failure("bad_request","method and path must name a device message."));}
        for field in ["contract","id","agent","event","detail","at"]{if body.get(field).is_some_and(|value|!value.is_string()){return Err(failure("bad_request",format!("{field} must be a string.")));}}
        let id=device_string_field(&body,"id")?;let agent_name=device_string_field(&body,"agent")?;let event=device_string_field(&body,"event")?;let at=device_string_field(&body,"at")?;let detail=body["detail"].as_str().unwrap_or_default();
        if id.is_empty()||id.chars().count()>64{return Err(failure("bad_request","id must contain 1 through 64 characters."));}
        let mut states=device_wake_state(home).map_err(|_|failure("unavailable","The wake record could not be read."))?;
        let rows=states.as_array_mut().ok_or_else(||failure("unavailable","The wake record is not a list."))?;
        if let Some(prior)=rows.iter().find(|row|row["by"]==name&&row["id"]==id&&row["made_at"].as_u64().unwrap_or(0)+86400>=now()) {
            let mut reply=prior["reply"].clone();reply["duplicate"]=json!(true);audit(home,&name,json!({"type":"wake_duplicate","wake_id":prior["wake_id"],"id":id})).map_err(|_|failure("unavailable","The duplicate could not be audited."))?;return Ok((202,reply));
        }
        if event.is_empty()||event.len()>64||!event.chars().all(|c|c.is_ascii_alphanumeric()||c=='_'||c=='-'){return Err(failure("bad_request","event must be a short word of at most 64 bytes."));}
        if detail.len()>DETAIL_MAX{return Err(failure("too_large","detail must be at most 4096 bytes."));}
        let timestamp=super::device_door::timestamp(at).ok_or_else(||failure("bad_request","at must be an RFC 3339 timestamp."))?;
        if (timestamp-now() as i64).unsigned_abs()>300{return Err(failure("bad_request","at must be within five minutes."));}
        if !key["agents"].as_array().ok_or_else(||failure("unavailable","The key agent list could not be read."))?.iter().any(|allowed|allowed==agent_name){return Err(failure("not_allowed","This key may not wake that agent."));}
        let layout=Layout::at(home);let agent=crate::agents::builtin::agent(&layout,agent_name).ok_or_else(||failure("unknown_agent","No such agent is installed."))?;
        if let Some(prior)=rows.iter().find(|row|row["by"]==name&&row["status"]=="queued") { return Err(failure("unavailable",format!("An earlier wake for `{}` is held: {}.",prior["agent"].as_str().unwrap_or("its agent"),prior["reason"].as_str().unwrap_or("the agent has no free session")))); }
        if rows.iter().filter(|row|row["by"]==name&&row["made_at"].as_u64().unwrap_or(0)+60>now()).count()>=RATE{return Err(failure("rate_limited","This key has reached its wake rate."));}
        if rows.iter().filter(|row|row["agent"]==agent_name&&matches!(row["status"].as_str(),Some("queued"|"running"))).count()>=QUEUE_MAX{return Err(failure("rate_limited","This agent's device wake queue is full."));}
        let cwd=PathBuf::from(key["project"].as_str().ok_or_else(||failure("unavailable","The device key has no project."))?);
        let producer=format!("{name}:{event}");
        let wake_id=crate::session::live::new_id();
        let prepared=crate::agents::wake::prepare_device(&layout,&cwd,&agent,&producer,detail,&wake_id).map_err(|value|outcome(&value))?;
        let status=if prepared.queued{"queued"}else{"accepted"};let reply=json!({"status":status,"wake_id":wake_id});
        rows.retain(|row|row["made_at"].as_u64().unwrap_or(0)+86400>=now()||matches!(row["status"].as_str(),Some("running"|"queued")));
        rows.push(json!({"wake_id":wake_id,"id":id,"by":name,"agent":agent_name,"project":cwd,"made_at":now(),"at_home":DEVICE_SOURCE.with(|source|source.get()).unwrap_or(false),"status":if prepared.queued{"queued"}else{"running"},"reason":prepared.held_reason.clone(),"reply":reply}));
        save_device_book(&home.join(WAKES_FILE),&states).map_err(|_|failure("unavailable","The admitted wake could not be recorded."))?;
        if audit(home,&name,json!({"type":"wake_admitted","wake_id":wake_id,"id":id,"agent":agent_name})).is_err() {
            states.as_array_mut().unwrap().retain(|row|row["wake_id"]!=wake_id);let _=save_device_book(&home.join(WAKES_FILE),&states);
            return Err(failure("unavailable","The admitted wake could not be audited."));
        }
        if prepared.held { return Ok((202,reply)); }
        let worker_home=home.to_path_buf();let running_home=worker_home.clone();let running_id=wake_id.clone();let worker_id=wake_id.clone();let detail=detail.to_string();
        let spawned=std::thread::Builder::new().name("device-wake".into()).spawn(move|| {
            let (finished,answer)=crate::agents::wake::run_device(&layout,prepared,&producer,&detail,||{let _=update_device_wake(&running_home,&running_id,json!({"status":"running"}));});
            use crate::agents::wake::Outcome;
            let result=match finished{Outcome::Woke{session}=>json!({"status":"answered","session_id":session,"answer":answer}),Outcome::Unworked{session,reason}=>json!({"status":"unanswered","session_id":session,"reason":reason}),other=>json!({"status":"refused","reason":outcome(&other).1["message"]})};
            if let Err(error)=update_device_wake(&worker_home,&worker_id,result){crate::daemon::log::fault(&layout,&error);}
        });
        if spawned.is_err() {
            states.as_array_mut().unwrap().retain(|row|row["wake_id"]!=wake_id);save_device_book(&home.join(WAKES_FILE),&states).map_err(|_|failure("unavailable","The failed admission could not be restored."))?;
            return Err(failure("unavailable","The wake worker could not start."));
        }
        Ok((202,reply))
    })();
    let reply=match result{Ok(reply)=>reply,Err(reply)=>{if audit(home,&name,json!({"type":"refusal","error":reply.1,"_unauthenticated":unauthenticated})).is_err(){failure("unavailable","The refusal could not be audited.")}else{reply}}};
    drop(lock);reply
}

fn timestamp(text:&str)->Option<i64>{
    let (local,offset)=if let Some(local)=text.strip_suffix('Z').or_else(||text.strip_suffix('z')){(local,0)}else{
        let (local,zone)=text.rsplit_once(['+','-'])?;
        let (hours,minutes)=zone.split_once(':')?;
        if hours.len()!=2||minutes.len()!=2||!hours.chars().chain(minutes.chars()).all(|c|c.is_ascii_digit()){return None;}
        let hours=hours.parse::<i64>().ok()?;let minutes=minutes.parse::<i64>().ok()?;if hours>23||minutes>59{return None;}
        let sign=if text.chars().rev().nth(5)?=='+'{1}else{-1};(local,sign*(hours*3600+minutes*60))
    };
    let local=if let Some((base,fraction))=local.split_once('.') {if fraction.is_empty()||!fraction.chars().all(|c|c.is_ascii_digit()){return None;}base}else{local};
    let canonical=format!("{}Z",local.replace('t',"T"));
    let epoch=crate::events::clock::epoch_from_iso8601(&canonical)?;
    if crate::events::clock::iso8601(epoch)!=canonical{return None;}
    Some(epoch-offset)
}

pub(crate) fn events(home:&Path,authorization:Option<&str>,contract:&str,cursor:&str,within:std::time::Duration)->(u16,Value){
    use std::io::{BufRead,Seek};
    use std::os::unix::fs::MetadataExt;
    let (name,key)=match authenticate(home,authorization){Ok(value)=>value,Err(_)=>return refuse(home,authorization,"unavailable","The key file could not be read.")};
    if key.is_none(){return refuse(home,authorization,"bad_key","The device key is absent, unknown or revoked.");}
    if contract!=CONTRACT{return refuse(home,authorization,"unsupported_contract","Supported contract: resolute-device/1.");}
    let Some(after)=cursor.strip_prefix("replay:").unwrap_or(cursor).parse::<u64>().ok() else{return refuse(home,authorization,"bad_request","after must be a cursor returned by this door.");};
    let deadline=std::time::Instant::now()+within;
    let mut warnings=Vec::new();let mut skipped_outcomes=0usize;let mut consumed_cursor=None;
    let (mut offset,mut inode)=device_event_positions().lock().unwrap_or_else(|error|error.into_inner()).iter().rev().find(|position|position.home==home&&position.key==name&&position.cursor==after).map(|position|(position.offset,position.inode)).unwrap_or((0,0));
    loop {
        let current_key=match authenticate(home,authorization){Ok(value)=>value.1,Err(_)=>return refuse(home,authorization,"unavailable","The device key file could not be read.")};
        if away_during_lockdown(home) { return refuse(home,authorization,"not_allowed","Resolute is locked down; device keys work only from home until it is lifted."); }
        if current_key.is_none(){return refuse(home,authorization,"bad_key","The device key was revoked.");}
        let mut records=Vec::new();let mut delivered_offset=offset;
        let read=(||->std::io::Result<()> {
            let mut file=match atomic::open_regular_file(&super::device_record::record_path(home), false){Ok(file)=>file,Err(error) if error.kind()==std::io::ErrorKind::NotFound=>return Ok(()),Err(error)=>return Err(error)};
            let metadata=file.metadata()?;if inode!=metadata.ino()||metadata.len()<offset{offset=0;inode=metadata.ino();}
            file.seek(std::io::SeekFrom::Start(offset))?;
            let mut reader=std::io::BufReader::new(file);
            loop {let mut line=String::new();let read=reader.read_line(&mut line)?;if read==0{break;}
                if !line.ends_with('\n'){break;}offset+=read as u64;
                if let Ok(row)=serde_json::from_str::<Value>(&line) {
                    let position=row["cursor"].as_u64().unwrap_or(0);
                    if position>after&&row["device"]==name&&matches!(row["action"].as_str(),Some("key_added"|"key_revoked"|"wake_admitted"|"wake_status"|"wake_duplicate"|"refusal"|"device.refusals"))
                        && let Some(payload)=row["outcome"].as_str().and_then(|text|serde_json::from_str::<Value>(text).ok()) {
                            if !payload.is_object() {
                                skipped_outcomes+=1;consumed_cursor=Some(position);delivered_offset=offset;
                                if warnings.len()<PAGE {warnings.push(format!("Device event {position} was skipped: its outcome must be an object."));}
                                continue;
                            }
                            let mut event=payload;event["by"]=json!(name);event["at"]=row["ts"].clone();event["cursor"]=json!(position.to_string());records.push(event);
                            if records.len()<=PAGE {delivered_offset=offset;consumed_cursor=Some(position);}
                            if records.len()>PAGE{break;}
                        }
                }
            }Ok(())
        })();
        if read.is_err(){return refuse(home,authorization,"unavailable","The device events could not be read.");}
        if !records.is_empty()||std::time::Instant::now()>=deadline {
            let overflow=records.len()>PAGE;records.truncate(PAGE);
            let next=consumed_cursor.map(|position|position.to_string()).unwrap_or_else(||cursor.to_string());
            let next_offset=if records.is_empty(){offset}else{delivered_offset};
            remember_device_position(home,&name,next.parse::<u64>().unwrap_or(after),next_offset,inode);
            let mut reply=json!({"events":records,"cursor":next});if !warnings.is_empty(){reply["warnings"]=json!(warnings);reply["skipped_events"]=json!(skipped_outcomes);}
    if overflow{reply["gap"]=json!({"from_cursor":next});}
            return (200,reply);
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
}

fn claim_waiting(layout: &Layout) -> Option<crate::storage::lock::Guard> {
    let claim = crate::storage::lock::exclusive_within(&layout.root().join("device-wake-delivery.claim"), std::time::Duration::ZERO);
    if !claim.was_taken() {
        if claim.refused_kind() != std::io::ErrorKind::TimedOut {
            crate::daemon::log::fault(layout, "The held device wake remains queued because its delivery claim could not be opened. Repair the data root permissions before retrying.");
        }
        return None;
    }
    Some(claim)
}

pub(crate) fn replay_waiting(layout: &Layout, agent: &crate::agents::identity::Agent, waiting: &crate::agents::waiting::Waiting) -> Option<crate::agents::wake::Outcome> {
    let Some(_claim) = claim_waiting(layout) else {
        if let Err(why) = crate::agents::waiting::hold_wake(layout, &agent.name, waiting.clone(), Policy::default()) {
            crate::daemon::log::fault(layout, &format!("The device wake remains queued, but its held wake could not be restored: {why}"));
        }
        return None;
    };
    let crate::agents::waiting::Replay::Device { reason, wake_id } = &waiting.replay else { return None; };
    run_waiting_claimed(layout, agent, &waiting.cwd, reason, wake_id)
}

#[cfg(test)]
pub(crate) fn run_waiting(layout: &Layout, agent: &crate::agents::identity::Agent, cwd: &Path, reason: &str, wake_id: &str) -> Option<crate::agents::wake::Outcome> {
    let _claim = claim_waiting(layout)?;
    run_waiting_claimed(layout, agent, cwd, reason, wake_id)
}

fn run_waiting_claimed(layout:&Layout,agent:&crate::agents::identity::Agent,cwd:&Path,reason:&str,wake_id:&str)->Option<crate::agents::wake::Outcome> {
    if let Err(why)=expire_queued(layout.root()) { return Some(crate::agents::wake::Outcome::Refused { why }); }
    let states=match device_wake_state(layout.root()){Ok(states)=>states,Err(why)=>return Some(crate::agents::wake::Outcome::Refused{why:format!("the record of device wakes cannot be read, so the held device wake {wake_id} was not run and its device is told the door is unavailable until the operator repairs or removes {}: {why}", layout.root().join(WAKES_FILE).display())})};
    let row=states.as_array()?.iter().find(|row|row["wake_id"]==wake_id&&row["status"]=="queued")?;
    if !row["at_home"].as_bool().unwrap_or(false) && super::devices::locked_down(layout.root()) {
        let outcome=crate::agents::wake::Outcome::Refused {why:"Resolute is locked down; a held device wake from away cannot start work until it is lifted.".into()};
        finish_device_wake(layout.root(),wake_id,&outcome,None);
        return Some(outcome);
    }
    let producer=reason;let mut prepared=match with_device_source(row["at_home"].as_bool().unwrap_or(false),||crate::agents::wake::prepare_held_device(layout,cwd,agent,reason,"device",wake_id)){Ok(prepared)=>prepared,Err(outcome)=>{finish_device_wake(layout.root(),wake_id,&outcome,None);return Some(*outcome)}};
    if prepared.held{return None;}
    prepared.queued_at=row["made_at"].as_u64().unwrap_or(0);
    let (outcome,answer)=crate::agents::wake::run_device(layout,prepared,producer,"",||{let _=update_device_wake(layout.root(),wake_id,json!({"status":"running"}));});
    finish_device_wake(layout.root(),wake_id,&outcome,answer);Some(outcome)
}

fn finish_device_wake(home:&Path,wake_id:&str,finished:&crate::agents::wake::Outcome,answer:Option<String>){
    use crate::agents::wake::Outcome;
    let result=match finished{Outcome::Woke{session}=>json!({"status":"answered","session_id":session,"answer":answer}),Outcome::Unworked{session,reason}=>json!({"status":"unanswered","session_id":session,"reason":reason}),other=>json!({"status":"refused","reason":outcome(other).1["message"]})};
    let _=update_device_wake(home,wake_id,result);
}

fn no_waiting_record_for(home: &Path, row: &Value) -> bool {
    let layout = Layout::at(home);
    let (Some(agent), Some(id)) = (row["agent"].as_str(), row["wake_id"].as_str()) else {
        crate::daemon::log::fault(&layout, "A queued device wake in device_wakes.json names no agent or no id, so it was left queued at start.");
        return false;
    };
    match crate::agents::waiting::has_device(&layout, agent, id) {
        Ok(held) => !held,
        Err(why) => {
            crate::daemon::log::fault(
                &layout,
                &format!(
                    "Device wake {id} for `{agent}` was left queued at start: whether its waiting record is still there cannot be read ({why}). Repair or remove that agent's waiting file."
                ),
            );
            false
        }
    }
}

pub(crate) fn recover(home:&Path)->Result<(),String>{
    let held = mutex(home);
    let _lock = held.lock().unwrap_or_else(|error| error.into_inner());
    expire_queued_locked(home)?;
    let mut states=device_wake_state(home)?;
    #[cfg(test)]
    tests::pause_after_recovery_read();
    for row in states.as_array_mut().ok_or("The device wake file is not a list.")? {
        let orphan = row["status"] == "queued" && no_waiting_record_for(home, row);
        if row["status"] == "running" || orphan {
            row["status"]=json!("refused");row["reason"]=json!(if orphan { "The daemon restarted without a waiting record for this wake. Send another id to retry." } else { "The daemon restarted before this wake finished. Inspect its session before sending another id." });
            with_device_source(row["at_home"].as_bool().unwrap_or(false),||audit(home,row["by"].as_str().unwrap_or("<unauthenticated>"),wake_status_event(row)))?;
        }
    }
    states.as_array_mut().unwrap().retain(|row| row["made_at"].as_u64().is_none_or(|made| made.saturating_add(86400) >= now()) || matches!(row["status"].as_str(), Some("running" | "queued")));
    save_device_book(&home.join(WAKES_FILE),&states)
}

#[cfg(test)]
mod tests {

    fn operator_keys_command(home: &std::path::Path, args: &[&str], cwd: &std::path::Path) -> Result<String, String> {
        let _held_root = crate::storage::Layout::hold_for_this_thread(home);
        super::keys_command(home, args, cwd)
    }

    #[test]
    fn refusals_held_in_the_open_minute_are_summarized_before_the_daemon_stops() {
        let home = crate::storage::scratch::root().join(format!("device-refusals-stop-{}-{:?}", std::process::id(), std::thread::current().id()));
        let _ = std::fs::remove_dir_all(&home);
        std::fs::create_dir_all(&home).unwrap();
        let summaries = || crate::storage::atomic::read_regular_text(super::super::device_record::record_path(&home)).unwrap_or_default().lines().filter(|line| line.contains("device.refusals")).map(str::to_string).collect::<Vec<_>>();
        for _ in 0..3 {
            super::refuse(&home, Some("Device not-a-key"), "bad_key", "The device key is not known.");
        }
        let within_the_minute = summaries();
        super::summarize_refusals_before_the_stop(&home);
        let at_the_stop = summaries();
        super::summarize_refusals_before_the_stop(&home);
        let again = summaries();
        let _ = std::fs::remove_dir_all(&home);
        assert_eq!(within_the_minute.len(), 1, "the control failed: the first refusal was not summarized at once, or the next two were not held for the minute: {within_the_minute:?}");
        assert_eq!(at_the_stop.len(), 2, "two device refusals held in the open minute were lost at the stop: {at_the_stop:?}");
        assert!(within_the_minute[0].contains(r#"\"count\":1"#) && at_the_stop[1].contains(r#"\"count\":2"#), "the summary at the stop does not count the two held refusals: {}", at_the_stop[1]);
        assert_eq!(again.len(), 2, "a second stop summary repeated refusals already said: {again:?}");
        let daemon = crate::storage::atomic::read_regular_text(std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src/daemon/mod.rs")).unwrap();
        let stop = &daemon[daemon.find("async fn shutdown_sequence(").expect("the daemon's stop")..];
        let stop = &stop[..stop.find("\n    }\n").expect("the stop ends")];
        assert!(stop.contains("device_door::summarize_refusals_before_the_stop("), "the daemon's stop does not summarize the device door's held refusals");
    }

    #[test]
    fn write_paths_refuse_pipes_at_the_device_key_lock() {
        crate::storage::atomic::regular_file_tests::check(b"", |path| {
            let home = path.with_file_name("home");
            let lock = home.join(crate::storage::lock::lock_name_of("device_keys"));
            crate::storage::atomic::regular_file_tests::relocated(path, &lock, || super::locked(&home, || Ok(())))
        });
    }



    #[test]
    fn authenticated_event_replay_refuses_a_pipe() {
        use super::*;
        let body = json!({"cursor":7,"device":"phone","action":"wake_status","outcome":json!({"type":"wake_status"}).to_string()}).to_string() + "\n";
        crate::storage::atomic::regular_file_tests::check_outcome(body.as_bytes(), |fixture, fifo| {
            let home = fixture.parent().unwrap().join("device-home");
            std::fs::create_dir_all(&home).unwrap();
            let key = operator_keys_command(&home, &["add", "phone", "--agent", "scout"], &home).unwrap();
            let authorization = format!("Device {}", key.trim());
            assert_eq!(dispatch(&home, "POST", "/device/v1/hello", Some(&authorization), json!({"contract":CONTRACT})).0, 200);
            let record = super::super::device_record::record_path(&home);
            std::fs::rename(fixture, &record).unwrap();
            let (status, reply) = events(&home, Some(&authorization), CONTRACT, "0", std::time::Duration::ZERO);
            if fifo {
                assert_eq!(status, 503, "{reply}");
                assert_eq!(reply["code"], "unavailable", "{reply}");
            } else {
                assert_eq!(status, 200, "{reply}");
                assert_eq!(reply["events"].as_array().unwrap().len(), 1);
                assert_eq!(reply["events"][0]["cursor"], "7");
            }
            std::fs::rename(&record, fixture).unwrap();
            std::fs::remove_dir_all(&home).unwrap();
        });
    }

    #[test]
    fn acknowledging_a_skipped_row_keeps_the_next_page_deliverable() {
        use super::*;
        let home=crate::storage::scratch::root().join(format!("device-skipped-page-{}",crate::session::live::new_id()));
        std::fs::create_dir_all(&home).unwrap();
        let key=operator_keys_command(&home,&["add","phone","--agent","scout"],&home).unwrap();
        let mut lines=String::new();
        for cursor in 1..=PAGE+2 {
            let outcome=if cursor==PAGE+1 {"true"} else {"{\"type\":\"wake_status\"}"};
            lines.push_str(&json!({"cursor":cursor,"device":"phone","action":"wake_admitted","outcome":outcome}).to_string());lines.push('\n');
        }
        std::fs::write(super::super::device_record::record_path(&home),lines).unwrap();
        let authorization=format!("Device {}",key.trim());
        let (_,first)=events(&home,Some(&authorization),CONTRACT,"0",std::time::Duration::ZERO);
        let (_,next)=events(&home,Some(&authorization),CONTRACT,first["cursor"].as_str().unwrap(),std::time::Duration::ZERO);
        std::fs::remove_dir_all(home).unwrap();
        assert_eq!(first["events"].as_array().unwrap().len(),PAGE);
        assert_eq!(first["cursor"],(PAGE+1).to_string());
        assert_eq!(first["gap"]["from_cursor"],first["cursor"]);
        assert_eq!(next["events"].as_array().unwrap().len(),1);
        assert_eq!(next["events"][0]["cursor"],(PAGE+2).to_string());
        assert!(next.get("warnings").is_none(),"{next}");
    }


    #[test]
    fn a_skipped_outcome_is_warned_about_once_even_after_a_good_event() {
        use super::*;
        let home=crate::storage::scratch::root().join(format!("device-warning-once-{}",crate::session::live::new_id()));
        std::fs::create_dir_all(&home).unwrap();
        let key=operator_keys_command(&home,&["add","phone","--agent","scout"],&home).unwrap();
        let row=|cursor,outcome:&str|json!({"cursor":cursor,"device":"phone","action":"wake_admitted","outcome":outcome}).to_string()+"\n";
        let original=row(1,"{\"type\":\"wake_status\"}")+&row(2,"true");
        let path=super::super::device_record::record_path(&home);std::fs::write(&path,&original).unwrap();
        let authorization=format!("Device {}",key.trim());
        let (_,first)=events(&home,Some(&authorization),CONTRACT,"0",std::time::Duration::ZERO);
        assert_eq!(first["events"].as_array().unwrap().len(),1);
        assert_eq!(first["warnings"].as_array().unwrap().len(),1);
        let (_,next)=events(&home,Some(&authorization),CONTRACT,first["cursor"].as_str().unwrap(),std::time::Duration::ZERO);
        let repeated=next.get("warnings").is_some();
        std::fs::remove_dir_all(home).unwrap();
        assert!(!repeated,"a row already named in the last reply was named again: {next}");
        assert!(next["events"].as_array().unwrap().is_empty());
    }

    #[test]
    fn device_event_reply_extensions_are_named_in_the_contract() {
        let contract=include_str!("../../docs/devices.md");
        assert!(contract.contains("warnings?"),"the device contract omits warnings");
        assert!(contract.contains("skipped_events?"),"the device contract omits skipped_events");
    }

    #[test]
    fn malformed_event_outcomes_do_not_hide_the_next_event() {
        use super::*;
        let home=crate::storage::scratch::root().join(format!("device-outcome-{}",crate::session::live::new_id()));
        std::fs::create_dir_all(&home).unwrap();
        let key=operator_keys_command(&home,&["add","phone","--agent","scout"],&home).unwrap();
        let mut lines=String::new();
        for (index,outcome) in ["true","null","[]","1","{\"type\":\"wake_status\"}"].iter().enumerate() {
            lines.push_str(&json!({"cursor":index+1,"device":"phone","action":"wake_admitted","outcome":outcome}).to_string());lines.push('\n');
        }
        std::fs::write(super::super::device_record::record_path(&home),lines).unwrap();
        let authorization=format!("Device {}",key.trim());
        let (status,reply)=events(&home,Some(&authorization),CONTRACT,"0",std::time::Duration::ZERO);
        assert_eq!(status,200);
        assert_eq!(reply["events"].as_array().unwrap().len(),1,"{reply}");
        assert_eq!(reply["cursor"],"5");
        assert_eq!(reply["warnings"].as_array().unwrap().len(),4,"{reply}");
        assert_eq!(reply["skipped_events"],4);
        assert!(reply["warnings"].as_array().unwrap().iter().all(|warning| warning.as_str().unwrap().contains("must be an object")));
        let (_,next)=events(&home,Some(&authorization),CONTRACT,"5",std::time::Duration::ZERO);
        assert!(next["events"].as_array().unwrap().is_empty());
        std::fs::remove_dir_all(home).unwrap();
    }


    std::thread_local! {
        static RECOVERY_READ: std::cell::RefCell<Option<(std::sync::mpsc::Sender<()>, std::sync::mpsc::Receiver<()>)>> = const { std::cell::RefCell::new(None) };
    }

    pub(super) fn pause_after_recovery_read() {
        RECOVERY_READ.with(|held| {
            if let Some((loaded, release)) = held.borrow_mut().take() {
                loaded.send(()).unwrap();
                release.recv().unwrap();
            }
        });
    }

    #[test]
    fn a_second_device_reader_cannot_act_on_a_claimed_queued_wake() {
        use super::*;
        let home = crate::storage::scratch::root().join(format!("device-reader-42-{}-{:?}",std::process::id(),std::thread::current().id()));
        std::fs::create_dir_all(&home).unwrap();
        let layout=Layout::at(&home);let agent=crate::agents::identity::load("scout", "[agent]\nname=\"scout\"\nversion=\"1.0.0\"\nsummary=\"Queued wake gate\"\nlicense=\"AGPL-3.0\"\n[identity]\nrole=\"researcher\"\npersona=\"Check sources\"\n[memory]\nscope=\"agent\"\n[schedule]\ntype=\"event-driven\"\n").unwrap();
        save_device_book(&home.join("device_wakes.json"), &json!([{"wake_id":"held","status":"queued","at_home":false,"made_at":now()}])).unwrap();
        crate::daemon::devices::lock_down(&home).unwrap();
        let claim = crate::storage::lock::exclusive(&home.join("device-wake-delivery.claim"));
        assert!(claim.was_taken());
        assert!(run_waiting(&layout,&agent,&home,"held","held").is_none(), "two readers can act on queued status before it changes");
        assert_eq!(device_wake_state(&home).unwrap()[0]["status"], "queued");
        let waiting = crate::agents::waiting::Waiting { causal_depth:0, wake:crate::agents::schedule::Wake::ExternalEvent {producer:"device".into()},cwd:home.clone(),replay:crate::agents::waiting::Replay::Device {reason:"held".into(),wake_id:"held".into()},priority:0 };
        assert!(replay_waiting(&layout,&agent,&waiting).is_none());
        assert!(replay_waiting(&layout,&agent,&waiting).is_none());
        assert_eq!(crate::agents::waiting::waiting_for(&layout,"scout").unwrap().waiting.len(),1,"a busy claim lost or duplicated the popped held wake");
        drop(claim);
        assert!(run_waiting(&layout,&agent,&home,"held","held").is_some());
        assert!(run_waiting(&layout,&agent,&home,"held","held").is_none());
        std::fs::remove_dir_all(home).unwrap();
        eprintln!("device queued wake held against second reader, released and settled once");
    }

    #[test]

    fn lockdown_refuses_an_away_wake_queued_before_it_before_agent_admission() {
        use super::*;
        let home=crate::storage::scratch::root().join(format!("lockdown-queued-{}",crate::session::live::new_id()));
        std::fs::create_dir_all(&home).unwrap();
        let layout=Layout::at(&home);
        let agent=crate::agents::identity::load("scout", "[agent]\nname=\"scout\"\nversion=\"1.0.0\"\nsummary=\"Queued wake gate\"\nlicense=\"AGPL-3.0\"\n[identity]\nrole=\"researcher\"\npersona=\"Check sources\"\n[memory]\nscope=\"agent\"\n[schedule]\ntype=\"event-driven\"\n").unwrap();
        let mut observed=Vec::new();
        for origin in [Some(false),None,Some(true)] {
            let mut row=json!({"wake_id":"held","status":"queued","made_at":now(),"agent":"scout","by":"button"});
            if let Some(at_home)=origin {row["at_home"]=json!(at_home);}
            save_device_book(&home.join("device_wakes.json"),&json!([row])).unwrap();
            crate::daemon::devices::lock_down(&home).unwrap();
            let result=run_waiting(&layout,&agent,&home,"queued before lockdown","held");
            let refused=matches!(&result,Some(crate::agents::wake::Outcome::Refused{why}) if why.contains("locked down"));
            let state=device_wake_state(&home).unwrap();
            observed.push((origin,refused,state[0]["status"].clone()));
        }
        std::fs::remove_dir_all(&home).unwrap();
        eprintln!("queued device wakes after lockdown: {observed:?}");
        for (origin,refused,status) in observed {
            if origin!=Some(true) {assert!(refused,"an away queued wake reached agent admission");assert_eq!(status,"refused");}
            else {assert!(!refused,"home control was blocked by lockdown");}
        }
    }

    #[test]
    fn recovery_settles_only_wakes_that_have_no_work_to_resume() {
        use super::*;
        use crate::agents::waiting::{Waiting, Replay};
        let root = crate::storage::scratch::root().join(format!("device-recovery-rows-{}-{:?}", std::process::id(), std::thread::current().id()));
        std::fs::create_dir_all(&root).unwrap();
        let layout = Layout::at(&root);
        crate::agents::waiting::hold_wake(&layout, "scout", Waiting { causal_depth: 0,
            wake: crate::agents::schedule::Wake::ExternalEvent { producer: "device".into() },
            cwd: root.clone(),
            replay: Replay::Device { reason: "held event".into(), wake_id: "held".into() },
            priority: 0,
        }, Policy::default()).unwrap();
        let states = json!([
            {"wake_id":"running", "status":"running", "made_at":now(), "by":"operator", "at_home":true},
            {"wake_id":"orphan", "status":"queued", "made_at":now(), "by":"operator", "at_home":true, "agent":"scout"},
            {"wake_id":"held", "status":"queued", "made_at":now(), "by":"operator", "at_home":true, "agent":"scout"},
            {"wake_id":"answered", "status":"answered", "made_at":now(), "answer":"kept"},
            {"wake_id":"old", "status":"answered", "made_at":1, "answer":"old"}
        ]);
        save_device_book(&root.join("device_wakes.json"), &states).unwrap();
        recover(&root).unwrap();
        let after = device_wake_state(&root).unwrap();
        let rows = after.as_array().unwrap();
        let status = |id: &str| rows.iter().find(|row| row["wake_id"] == id).map(|row| row["status"].clone());
        assert_eq!(status("running"), Some(json!("refused")));
        assert_eq!(status("orphan"), Some(json!("refused")), "an orphan queued row remained permanently admitted");
        assert_eq!(status("held"), Some(json!("queued")), "a durable waiting wake was discarded");
        assert_eq!(status("answered"), Some(json!("answered")));
        assert_eq!(status("old"), None, "expired wake history was retained indefinitely");
        eprintln!("startup rows: interrupted running and orphan queued settled; durable queued and recent answer kept; expired terminal removed");
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn a_queued_wake_whose_waiting_file_cannot_be_read_stays_queued_and_recovery_goes_on() {
        use super::*;
        let root = crate::storage::scratch::root().join(format!("device-recovery-unreadable-{}-{:?}", std::process::id(), std::thread::current().id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let layout = Layout::at(&root);
        let dir = crate::agents::identity::install_dir(&layout, "scout").unwrap();
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join(crate::agents::waiting::WAITING_FILE), "{ this is not a waiting record\n").unwrap();
        let states = json!([
            {"wake_id":"held", "status":"queued", "made_at":now(), "by":"operator", "at_home":true, "agent":"scout"},
            {"wake_id":"running", "status":"running", "made_at":now(), "by":"operator", "at_home":true}
        ]);
        save_device_book(&root.join("device_wakes.json"), &states).unwrap();
        let recovered = recover(&root);
        let after = device_wake_state(&root).unwrap();
        let _ = std::fs::remove_dir_all(&root);
        assert!(recovered.is_ok(), "one agent's damaged waiting file stopped device wake recovery, and with it the dashboard: {recovered:?}");
        let status = |id: &str| after.as_array().unwrap().iter().find(|row| row["wake_id"] == id).map(|row| row["status"].clone());
        assert_eq!(status("held"), Some(json!("queued")), "a wake whose record could not be checked was settled as if it had none");
        assert_eq!(status("running"), Some(json!("refused")), "the control failed: an interrupted wake was not settled");
    }

    #[test]
    fn recovery_preserves_a_device_wake_answered_while_it_reads() {
        use super::*;
        let root = crate::storage::scratch::root().join(format!("device-recovery-overlap-{}-{:?}", std::process::id(), std::thread::current().id()));
        std::fs::create_dir_all(&root).unwrap();
        let mut lost = Vec::new();
        let mut wrote_early = 0;
        for iteration in 0..32 {
            let home = root.join(iteration.to_string());
            std::fs::create_dir_all(&home).unwrap();
            save_device_book(&home.join("device_wakes.json"), &json!([{"wake_id":"wake-1", "status":"running", "by":"operator", "at_home":true}])).unwrap();
            let (loaded_tx, loaded_rx) = std::sync::mpsc::channel();
            let (release_tx, release_rx) = std::sync::mpsc::channel();
            let recovery = std::thread::spawn({
                let home = home.clone();
                move || {
                    RECOVERY_READ.with(|held| *held.borrow_mut() = Some((loaded_tx, release_rx)));
                    recover(&home).unwrap();
                }
            });
            loaded_rx.recv_timeout(std::time::Duration::from_secs(5)).unwrap();
            let (started_tx, started_rx) = std::sync::mpsc::channel();
            let (done_tx, done_rx) = std::sync::mpsc::channel();
            let updater = std::thread::spawn({
                let home = home.clone();
                move || {
                    started_tx.send(()).unwrap();
                    update_device_wake(&home, "wake-1", json!({"status":"answered", "answer":"complete"})).unwrap();
                    done_tx.send(()).unwrap();
                }
            });
            started_rx.recv().unwrap();
            if done_rx.recv_timeout(std::time::Duration::from_millis(40)).is_ok() { wrote_early += 1; }
            release_tx.send(()).unwrap();
            recovery.join().unwrap();
            updater.join().unwrap();
            let after = device_wake_state(&home).unwrap();
            if after[0]["status"] != "answered" || after[0]["answer"] != "complete" { lost.push(iteration); }
        }
        std::fs::remove_dir_all(root).unwrap();
        eprintln!("32 recovery/live-device-update overlaps; writes before recovery released: {wrote_early}; lost answers: {}", lost.len());
        assert!(lost.is_empty(), "recovery erased answers in {lost:?}");
    }

    #[test]
    fn lockdown_holds_away_keys_and_home_keys_keep_working() {
        let home=crate::storage::scratch::root().join(format!("device-lockdown-{}",crate::session::live::new_id()));std::fs::create_dir_all(&home).unwrap();
        let secret=operator_keys_command(&home,&["add","button","--agent","scout"],&home).unwrap();let authorization=format!("Device {}",secret.trim());
        crate::daemon::devices::lock_down(&home).unwrap();
        for at_home in [true,false] {
            let (status,reply)=super::with_device_source(at_home,||super::dispatch(&home,"POST","/device/v1/hello",Some(&authorization),serde_json::json!({"contract":super::CONTRACT})));
            if at_home {assert_eq!(status,200,"{reply}");}else{assert_eq!(status,403,"{reply}");assert_eq!(reply["code"],"not_allowed");assert!(reply["message"].as_str().unwrap().contains("locked down"));}
            let (status,reply)=super::with_device_source(at_home,||super::events(&home,Some(&authorization),super::CONTRACT,"0",std::time::Duration::ZERO));assert_eq!(status,if at_home {200}else{403},"{reply}");
        }
        crate::daemon::devices::lift_the_lockdown(&home).unwrap();assert_eq!(super::with_device_source(false,||super::dispatch(&home,"POST","/device/v1/hello",Some(&authorization),serde_json::json!({"contract":super::CONTRACT}))).0,200);
        std::fs::remove_dir_all(&home).unwrap();
    }

    #[test]
    fn a_permanent_admission_refusal_has_no_retry_notice() {
        let (status,error)=super::outcome(&crate::agents::wake::Outcome::Refused {why:"The wake count could not be recorded; fix the state directory.".into()});
        assert_eq!(status,403);assert_eq!(error["code"],"not_allowed");assert!(error.get("retry_after").is_none());assert!(error["message"].as_str().unwrap().contains("state directory"));
    }
}

#[cfg(test)]
mod durable_values {
 use super::*;
 #[test]
 fn a_clock_step_back_does_not_make_a_device_rate_window_permanent() {
  let home=crate::storage::scratch::root().join(format!("device-rate-clock-{}",crate::session::live::new_id()));
  std::fs::create_dir_all(&home).unwrap();
  save_device_book(&home.join("device_wakes.json"),&json!([{ "wake_id":"done", "agent":"scout", "by":"button", "status":"answered", "made_at":now()+86400*2 }])).unwrap();
  expire_queued(&home).unwrap();
  let reopened=device_wake_state(&home).unwrap();
  std::fs::remove_dir_all(home).unwrap();
  assert!(reopened[0]["made_at"].as_u64().unwrap()<=now(),"a device rate and deduplication window retained a future clock anchor after reopen");
 }

 #[test]
 fn a_queued_wake_from_before_a_clock_rollback_is_settled() {
  let home=crate::storage::scratch::root().join(format!("queued-clock-{}",crate::session::live::new_id()));
  std::fs::create_dir_all(&home).unwrap();
  save_device_book(&home.join("device_wakes.json"),&json!([{ "wake_id":"held", "agent":"scout", "by":"button", "status":"queued", "made_at":now()+QUEUED_EXPIRY_SECS*2 }])).unwrap();
  expire_queued(&home).unwrap();
  let reopened=device_wake_state(&home).unwrap();
  std::fs::remove_dir_all(home).unwrap();
  assert_eq!(reopened[0]["status"],"refused","a queued wake dated ahead of the clock remained live beyond its fifteen-minute window");
 }
}

#[cfg(test)]
mod regular_file_gate {
    use super::*;
    use crate::storage::atomic::regular_file_tests::check;

    #[test]
    fn device_keys_refuse_a_fifo() {
        check(b"[]", |path| read_device_book(path, json!([])).map(|book| assert_eq!(book, json!([]))));
    }

}
