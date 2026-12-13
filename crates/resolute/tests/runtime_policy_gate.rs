mod common;
use common::Fixture;
use serde_json::json;
use resolute::storage::{Layout, perms::Policy};
use std::os::unix::fs::PermissionsExt;
use std::time::Duration;
const SECRET: &str = "orchard-river-private-credential";

fn drive(case: &str) {
    let fixture=Fixture::new(case);
    fixture.write_config(&format!("file_permissions = \"0640\"\n[model]\nbackend = \"custom\"\nid = \"test-model\"\nbase_url = \"https://endpoint.example/v1\"\napi_key = \"{SECRET}\"\n"));
    let result=std::process::Command::new("timeout").args(["30",std::env::current_exe().unwrap().to_str().unwrap(),"--exact","runtime_driver","--ignored","--nocapture"])
        .env("RUNTIME_POLICY_CASE",case).env("RESOLUTE_HOME",fixture.home()).env("RUNTIME_POLICY_PROJECT",fixture.project())
        .stdin(std::process::Stdio::null()).output().unwrap();
    assert!(result.status.success(),"{}\n{}",String::from_utf8_lossy(&result.stdout),String::from_utf8_lossy(&result.stderr));
    assert!(String::from_utf8_lossy(&result.stdout).contains("test result: ok. 1 passed"),"the case `{case}` ran no driver, so it measured nothing:\n{}",String::from_utf8_lossy(&result.stdout));
}
#[test]
fn secondary_writers_use_the_configured_redactor_and_data_mode(){drive("copies");}
#[test]
fn socket_model_admission_names_unknown_models_and_accepts_configuration(){drive("models");}
#[test]
fn both_timeout_placements_bound_the_first_response(){drive("timeout");}

fn clean_at(path: &std::path::Path, mode: u32) {
    let text=std::fs::read_to_string(path).unwrap();
    assert!(!text.contains(SECRET),"the configured credential was copied to {}",path.display());
    assert_eq!(std::fs::metadata(path).unwrap().permissions().mode() & 0o777,mode,"the copy must use the data mode it was given: {}",path.display());
}
fn clean(path: &std::path::Path) { clean_at(path,0o640); }
fn clean_as_configured(path: &std::path::Path, configured: Policy) { clean_at(path,configured.mode_for(resolute::storage::perms::Class::Data)); }

#[test]
#[ignore = "invoked once per case by the gates above"]
fn runtime_driver(){
    let case=std::env::var("RUNTIME_POLICY_CASE").expect("a case must be named");
    let layout=Layout::at(std::env::var_os("RESOLUTE_HOME").unwrap());
    let project=std::path::PathBuf::from(std::env::var_os("RUNTIME_POLICY_PROJECT").unwrap());
    let policy=Policy::new(0o640);
    match case.as_str(){
        "copies"=>{
            let session=resolute::session::live::LiveSession::start(&layout,policy,4096,project.to_str().unwrap(),"test-model",Default::default(),None,None,None,None).unwrap();
            let id=session.id();
            let config=resolute::config::load_for_cwd(&project).unwrap();
            let configured=Policy::from_config(config.get("file_permissions").and_then(|entry| entry.node.as_str())).unwrap();
            assert_ne!(configured.mode_for(resolute::storage::perms::Class::Data),0o640,"a data mode set outside the system configuration must not be in force");
            resolute::tools::todo::run(&layout,id,json!({"action":"create","tasks":[{"content":SECRET}]}).as_object().unwrap()).unwrap();
            clean_as_configured(&layout.session(id).join("todo.json"),configured);
            let report_path = resolute::tools::canary::state::reports_path(&layout,"canary-test");
            std::fs::create_dir_all(report_path.parent().unwrap()).unwrap();
            std::fs::write(resolute::tools::canary::state::state_path(&layout,"canary-test"), json!({"canary_id":"canary-test","name":"canary-test","session":id,"target_type":"file","target":project.join("watched.log").display().to_string(),"interval_sec":5,"status":"active","created_at":"2030-01-01T00:00:00Z"}).to_string()).unwrap();
            std::fs::write(&report_path, "").unwrap();
            std::fs::set_permissions(&report_path, std::fs::Permissions::from_mode(0o644)).unwrap();
            resolute::tools::canary::state::append_report(&layout,policy,"canary-test",&json!({"message":SECRET})).unwrap();
            clean(&resolute::tools::canary::state::reports_path(&layout,"canary-test"));
            let path=resolute::daemon::marks::marks_file(&layout);
            let mut marks=resolute::daemon::marks::Marks::load(&path);
            marks.set_label(id,SECRET,policy).unwrap();clean(&path);
            resolute::session::detached::deliver(&layout,policy,id,"call","child",&resolute::session::subagent::Report::completed("child",SECRET)).unwrap();
            clean(&resolute::session::detached::inbox(&layout,id).join("call.json"));
            let manifest="[project]\nname = \"garden\"\nsummary = \"Progress\"\n[[metric]]\nname = \"status\"\nreporter = \"worker\"\ntype = \"text\"\nsummary = \"Status\"\n[[metric]]\nname = \"detail\"\nreporter = \"worker\"\ntype = \"text\"\nsummary = \"Details\"\n";
            let definition=resolute::reporting::project::load(manifest).unwrap();
            resolute::tools::report::run(&project,Some(&definition),Some("worker"),id,1,json!({"metric":"status","value":SECRET}).as_object().unwrap()).unwrap();
            std::fs::write(resolute::reporting::project_file(&project),manifest).unwrap();
            let history = resolute::reporting::history_file(&project);
            clean_as_configured(&history,configured);clean_as_configured(&resolute::reporting::scoreboard_file(&project),configured);
            let entry=resolute::reporting::history::HistoryEntry {metric:"detail".into(),value:SECRET.into(),reporter:"worker".into(),project:"garden".into(),session:id.into(),seq:2,ts:resolute::events::clock::now_iso8601(),task_id:None};
            use std::io::Write;
            writeln!(std::fs::OpenOptions::new().append(true).open(&history).unwrap(),"{}",entry.to_line()).unwrap();
            resolute::tools::report::run(&project,Some(&definition),Some("worker"),id,3,json!({"metric":"status","value":"ready"}).as_object().unwrap()).unwrap();
            clean_as_configured(&resolute::reporting::scoreboard_file(&project),configured);
            writeln!(std::fs::OpenOptions::new().append(true).open(&history).unwrap(),"unread {SECRET}").unwrap();
            let aside = history.with_extension("jsonl.unread");
            std::fs::write(&aside, "").unwrap();
            std::fs::set_permissions(&aside, std::fs::Permissions::from_mode(0o644)).unwrap();
            assert_eq!(resolute::cli::team_cmd::scoreboard(&["history","status",project.to_str().unwrap()],layout.root().to_path_buf()),std::process::ExitCode::SUCCESS);
            clean_as_configured(&history,configured);clean_as_configured(&history.with_extension("jsonl.unread"),configured);
        }
        "models"=>{
            use std::io::{BufRead,Write};
            let registry=resolute::daemon::registry::Registry::new(layout.root().to_path_buf(),resolute::daemon::perm::Broker::new());
            let (mut client,server)=std::os::unix::net::UnixStream::pair().unwrap();
            client.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
            let held=registry.clone();
            let mcp=std::sync::Arc::new(resolute::mcp::listen::Control::new(held.clone(),layout.clone(),Default::default(),policy));
            let thread=std::thread::spawn(move||resolute::daemon::conn::serve(server,held,mcp));
            let mut reader=std::io::BufReader::new(client.try_clone().unwrap());
            resolute::cli::models::run(&layout,None,&["add","--backend","custom","--id","manifest-model","--name","Manifest model","--window","4096"]).unwrap();
            for model in ["missing-model","test-model","manifest-model"]{
                writeln!(client,"{}",json!({"type":"session.start","project_path":project,"model":model,"detach":true})).unwrap();
                let mut line=String::new();reader.read_line(&mut line).unwrap();let frame:serde_json::Value=serde_json::from_str(&line).unwrap();
                if model=="missing-model"{assert_eq!(frame["type"],"error");assert!(frame["message"].as_str().unwrap().contains(model)&&frame["message"].as_str().unwrap().contains("test-model"));}
                else {let id=frame["data"]["session_id"].as_str().expect("a configured model must start");assert_eq!(resolute::session::Meta::read(&layout,id).unwrap().model_id,model);registry.kill(id,true).unwrap();}
            }
            client.shutdown(std::net::Shutdown::Both).unwrap();thread.join().unwrap();
        }
        "timeout"=>{
            use tokio_stream::StreamExt;
            {
                let nested = false;
                let listener=std::net::TcpListener::bind((std::net::Ipv4Addr::LOCALHOST,0)).unwrap();let address=listener.local_addr().unwrap();
                let server=std::thread::spawn(move||{let (_stream,_)=listener.accept().unwrap();std::thread::sleep(Duration::from_secs(3));});
                let root=if nested{""}else{"model_timeout_sec = 1\n"};let table=if nested{"model_timeout_sec = 1\n"}else{""};
                std::fs::write(layout.root().join("config.toml"),format!("{root}[model]\n{table}backend = \"custom\"\nid = \"test-model\"\nbase_url = \"http://{address}/v1\"\napi_key = \"{SECRET}\"\n")).unwrap();
                let cfg=resolute::config::load_for_cwd(&project).unwrap();
                assert_eq!(cfg.get("model_timeout_sec").unwrap().node.as_integer(),Some(1),"the declared key must select the timeout");
                let adapter=resolute::cli::agent::connect_to("test-model",Some(&cfg),&[]).unwrap();
                let runtime=tokio::runtime::Runtime::new().unwrap();runtime.block_on(async{
                    let mut stream=adapter.complete(resolute::gateway::CompletionRequest::new("test-model",vec![]));
                    let answer=tokio::time::timeout(Duration::from_secs(2),stream.next()).await.expect("the configured idle timeout must bound the first answer");assert!(answer.unwrap().is_err());
                });server.join().unwrap();
            }
            std::fs::write(layout.root().join("config.toml"),"model_timeout_sec = 1\n[model]\nmodel_timeout_sec = 2\n").unwrap();
            assert!(resolute::config::load_for_cwd(&project).is_err(),"one layer must not supply two values for the same key");
        }
        _=>panic!("unknown test case"),
    }
}
