use std::io::{BufRead,BufReader,Write};
use std::time::Duration;
use resolute::mcp::remote::Peer;
const EVENT:&str="event: endpoint\ndata: /messages\n\n";
fn serve(mode:&str)->(String,std::thread::JoinHandle<()>) {
 let listener=std::net::TcpListener::bind("127.0.0.1:0").unwrap();let port=listener.local_addr().unwrap().port();let mode=mode.to_owned();
 let peer=std::thread::spawn(move|| {
  let(mut s,_)=listener.accept().unwrap();s.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
  let mut r=BufReader::new(s.try_clone().unwrap());let mut first=String::new();r.read_line(&mut first).unwrap();assert!(first.starts_with("GET /sse HTTP/1.1"));
  loop {let mut h=String::new();r.read_line(&mut h).unwrap();if h=="\r\n"||h.is_empty(){break;}}
  if mode=="unchunked" {write!(s,"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{EVENT}",EVENT.len()).unwrap();}
  else {write!(s,"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n").unwrap();let pieces=if mode=="aligned"{vec![EVENT]}else{vec![&EVENT[..9],&EVENT[9..]]};for part in pieces {write!(s,"{:X}\r\n{part}\r\n",part.len()).unwrap();}write!(s,"0\r\n\r\n").unwrap();}
  s.flush().unwrap();std::thread::sleep(Duration::from_millis(100));
 });(format!("http://127.0.0.1:{port}/sse"),peer)
}
#[test]
fn http_chunk_boundaries_do_not_change_the_sse_endpoint_event() {
 let mut failed=Vec::new();
 let rt=tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
 for mode in ["unchunked","aligned","split-field"] {
  let(url,server)=serve(mode);let decoded=rt.block_on(async{reqwest::Client::new().get(&url).send().await.unwrap().text().await.unwrap()});server.join().unwrap();assert_eq!(decoded,EVENT,"HTTP oracle rejected fixture");
  let(url,server)=serve(mode);let out=resolute::mcp::sse::SsePeer::connect(&url,None);let accepted=out.is_ok();let detail=match out {Ok(mut peer)=>{peer.close();"opened".to_string()},Err(e)=>e.to_string()};server.join().unwrap();println!("{mode}: HTTP-decoded body exact=true; SSE accepted={accepted}; {detail}");if !accepted{failed.push(mode);}
 }
 assert!(failed.is_empty(),"HTTP chunk boundaries changed ordinary SSE parsing: {failed:?}");
}
