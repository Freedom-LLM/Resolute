mod common;

use common::Fixture;
use resolute::daemon::{browser, devices, models};
use resolute::sandbox::redaction::{Redactor, Streamed};
use resolute::storage::{Layout, perms::Policy, schedule::{Draft, Schedule}};
use std::time::{Duration, Instant};

#[test]
fn an_unknown_device_secret_creates_no_disk_state() {
    let f=Fixture::new("unknown-device-disk");
    let before=common::reads::absent_or_list(&f.home()).len();
    for guess in ["not-issued".to_string(), "0".repeat(64)] { assert!(devices::signs_in(&f.home(),&guess).is_err()); }
    assert_eq!(common::reads::absent_or_list(&f.home()).len(),before,"an unauthenticated hello created a lock or book");
    resolute::daemon::credentials::set_the_password(&f.home(),"correct horse battery").unwrap();let (pairing,code)=devices::ask_to_pair(&f.home(),"Tablet","100.64.0.7").unwrap();
    devices::approve_code(&f.home(),&code, resolute::daemon::levels::Level::Write).unwrap();
    let secret=devices::approval_for(&f.home(),&pairing).unwrap().unwrap().secret().unwrap().to_string();
    assert!(devices::signs_in(&f.home(),&secret).is_ok());
}

#[test]
fn pending_polling_does_not_rewrite_the_book_or_wait_on_a_disk_lock() {
    use std::os::unix::fs::MetadataExt;
    let f=Fixture::new("pair-poll-disk");
    let (pairing,_)=devices::ask_to_pair(&f.home(),"Tablet","100.64.0.7").unwrap();
    let path=devices::book_path(&f.home());let inode=std::fs::metadata(&path).unwrap().ino();
    for _ in 0..32 { assert_eq!(devices::approval_for(&f.home(),&pairing).unwrap(),None); }
    assert_eq!(std::fs::metadata(&path).unwrap().ino(),inode,"a waiting peer rewrote the book");
    let lock=resolute::storage::lock::exclusive(&path);assert!(lock.was_taken());
    let started=Instant::now();let polled=devices::approval_for(&f.home(),&pairing);
    assert!(started.elapsed()<Duration::from_millis(500),"the unauthenticated road waits behind the disk lock");
    assert_eq!(polled.unwrap(),None);
}

#[test]
fn pairing_reads_are_prompt_even_when_the_operator_holds_the_book_lock() {
    let f=Fixture::new("pair-lock-bound");let (pairing,_)=devices::ask_to_pair(&f.home(),"Tablet","100.64.0.7").unwrap();
    let lock=resolute::storage::lock::exclusive(&devices::book_path(&f.home()));assert!(lock.was_taken());
    let holder=std::thread::spawn(move || { std::thread::sleep(Duration::from_millis(1500));drop(lock); });
    let began=Instant::now();let answer=devices::approval_for(&f.home(),&pairing);let elapsed=began.elapsed();holder.join().unwrap();
    assert_eq!(answer.unwrap(),None);assert!(elapsed<Duration::from_millis(500),"pairing read blocked for {elapsed:?}");
}

#[test]
fn an_approved_pairing_keeps_no_raw_sign_in_secret_on_disk() {
    let f=Fixture::new("pair-secret-disk");
    resolute::daemon::credentials::set_the_password(&f.home(),"correct horse battery").unwrap();let (pairing,code)=devices::ask_to_pair(&f.home(),"Tablet","100.64.0.7").unwrap();
    devices::approve_code(&f.home(),&code, resolute::daemon::levels::Level::Write).unwrap();
    let book=devices::read_the_book(&f.home()).unwrap();
    let held=book.waiting[0].handed.as_deref().unwrap();
    assert_ne!(held.len(),64,"the raw bearer secret is stored until the peer polls");
    let secret=devices::approval_for(&f.home(),&pairing).unwrap().unwrap().secret().unwrap().to_string();
    assert!(devices::signs_in(&f.home(),&secret).is_ok());
    assert!(!common::reads::must_read(&devices::book_path(&f.home())).contains(&secret));
}

#[test]
fn a_revoked_open_page_receives_no_more_broadcast_state() {
    let f=Fixture::new("revoked-broadcast");
    resolute::daemon::credentials::set_the_password(&f.home(),"correct horse battery").unwrap();let (pairing,code)=devices::ask_to_pair(&f.home(),"Tablet","100.64.0.7").unwrap();
    devices::approve_code(&f.home(),&code, resolute::daemon::levels::Level::Write).unwrap();let secret=devices::approval_for(&f.home(),&pairing).unwrap().unwrap().secret().unwrap().to_string();
    let access=browser::Access::new(browser::mint().unwrap(),browser::UNREACHED_GRACE);
    let token=access.exchange_device(&f.home(),&secret,"page".into()).unwrap();let page=access.find(&token).unwrap();
    let message=resolute::daemon::protocol::ServerMessage::Changed {session_id:"private-state".into()};
    assert_eq!(access.tell_every_page(&message),1);assert!(page.outbox().take_line(Duration::ZERO).unwrap().contains("private"));
    let id=devices::signs_in(&f.home(),&secret).unwrap();devices::take_off(&f.home(),&id).unwrap();
    assert_eq!(access.tell_every_page(&message),0,"a revoked page still receives daemon state");
    assert!(page.outbox().take_line(Duration::ZERO).is_none_or(|line|line.is_empty()));
    assert!(access.find(&token).is_none());
}

fn rendered(redactor:&Redactor,text:&str,width:usize)->String {
    let mut stream=Streamed::for_redactor(redactor);let chars:Vec<char>=text.chars().collect();let mut shown=String::new();
    for part in chars.chunks(width) { shown.push_str(&stream.release_words(&part.iter().collect::<String>())); }
    shown.push_str(&stream.the_rest());shown
}

#[test]
fn known_values_crossing_lines_and_keywords_with_delayed_values_never_escape() {
    let began=Instant::now();let redactor=Redactor::default().with_known("multi","first secret\r\nsecond secret");
    for width in 1..48 {
        for text in ["before first secret\r\nsecond secret after\n","api_key =\r\nabcdefghijklmnopqrstuvwxyz1234\n","-----BEGIN RSA\r\nPRIVATE KEY-----\r\nYWJjZGVmZ2hpamtsbW5vcA==\r\n-----END RSA\r\nPRIVATE KEY-----\r\nafter\n"] {
            let shown=rendered(&redactor,text,width);
            assert!(!shown.contains("first secret") && !shown.contains("abcdefghijklmnopqrstuvwxyz1234") && !shown.contains("YWJjZGVmZ2hpamtsbW5vcA"),"width {width}: {shown}");
        }
        assert_eq!(rendered(&redactor,"Hello 🦅, ordinary words\r\n",width),"Hello 🦅, ordinary words\r\n");
    }
    eprintln!("measured streamed boundaries in {:?}",began.elapsed());
}

#[test]
fn provider_labels_are_safe_and_normalization_never_overwrites_another_provider() {
    let f=Fixture::new("provider-name-collision");let layout=Layout::at(f.home());
    models::keep_the_choice(&layout,None,"Own Cloud","http://127.0.0.1:1/v1","").unwrap();
    let before=common::reads::must_read(&layout.config());let config=resolute::config::load_for_the_daemon(&f.home()).unwrap();
    let collided=models::keep_the_choice(&layout,Some(&config),"Own  Cloud","http://127.0.0.1:2/v1","");
    assert!(collided.is_err(),"a normalized label silently replaced an existing endpoint");assert_eq!(common::reads::must_read(&layout.config()),before);
    for name in ["Danger\x1b[2J","Danger\nForged","Danger\u{202e}key"] { assert!(resolute::cli::providers::a_name_for_your_own(name).is_err(),"unsafe label accepted: {name:?}"); }
    assert!(resolute::cli::providers::a_name_for_your_own("OpenAI").is_err());
    assert_eq!(resolute::cli::providers::a_name_for_your_own("Fresh Cloud").unwrap(),"fresh-cloud");
}

fn stamp(value:&str)->i64 { value.parse::<jiff::Timestamp>().unwrap().as_second() }

#[test]
fn a_dropped_series_zone_is_refused_and_dst_preserves_the_series() {
    let f=Fixture::new("zone-series");let root=f.root.join("schedule");let store=Schedule::at(&root,Policy::default()).unwrap();
    let id=store.create(&Draft {title:"Daily".into(),starts_at:stamp("2026-03-07T07:30:00Z"),duration_secs:60,repeat:"daily".into(),zone:"America/New_York".into(),..Draft::default()}).unwrap();
    let rows=store.in_range(stamp("2026-03-07T00:00:00Z"),stamp("2026-03-10T00:00:00Z")).unwrap();
    assert_eq!(rows.iter().map(|row|row.starts_at).collect::<Vec<_>>(),vec![stamp("2026-03-07T07:30:00Z"),stamp("2026-03-08T07:30:00Z"),stamp("2026-03-09T06:30:00Z")]);
    let conn=rusqlite::Connection::open(root.join(resolute::storage::stores::SCHEDULE_FILE)).unwrap();conn.execute("UPDATE events SET zone = '' WHERE id = ?1",[id]).unwrap();
    assert!(store.in_range(stamp("2026-03-07T00:00:00Z"),stamp("2026-03-10T00:00:00Z")).is_err(),"a dropped zone silently changes the series");
}

#[test]
fn the_model_config_drawer_refuses_a_new_name_that_maps_to_an_existing_table() {
    struct Answers {lines:std::collections::VecDeque<String>}
    impl resolute::cli::settings::Ask for Answers {
        fn choice(&mut self,title:&str,options:&[String])->std::io::Result<Option<usize>> {Ok(Some(if title=="Configure a model provider" {options.iter().position(|row|row.contains("Configure your own")).unwrap()} else {0}))}
        fn line(&mut self,_:&str,_:Option<&str>,_:bool)->std::io::Result<Option<String>> {Ok(self.lines.pop_front())}
        fn say(&mut self,_:&str)->std::io::Result<()> {Ok(())}
        fn confirm_with_one_key(&mut self,_:&str)->std::io::Result<Option<bool>> {Ok(Some(false))}
    }
    let f=Fixture::new("drawer-provider-collision");let layout=Layout::at(f.home());models::keep_the_choice(&layout,None,"Own Cloud","http://127.0.0.1:1/v1","").unwrap();let before=common::reads::must_read(&layout.config());
    let mut answers=Answers {lines:std::collections::VecDeque::from(["Own  Cloud".into(),"http://127.0.0.1:2/v1".into()])};let result=resolute::cli::settings::model_config(&mut answers,&layout).unwrap();
    assert!(matches!(result,resolute::cli::settings::Outcome::Canceled(_)),"a colliding new label replaced the drawer's existing provider: {result:?}");assert_eq!(common::reads::must_read(&layout.config()),before);
}

#[test]
fn a_second_private_key_and_an_interrupted_known_value_never_escape() {
    let redactor=Redactor::default().with_known("known","abcdefghijklmno-secret-value");
    for width in 1..48 {
        let open=["-----BEGIN", " PRIVATE KEY-----"].concat();let close=["-----END", " PRIVATE KEY-----"].concat();
        let text=format!("{open}\nFIRSTPRIVATEBODY\n{close}\n{open}\nSECONDPRIVATEBODY\nTHIRDPRIVATEBODY\n{close}\nafter\n");
        let shown=rendered(&redactor,&text,width);assert!(!shown.contains("PRIVATEBODY"),"width {width}: {shown}");assert!(shown.contains("after"));
        let shown=rendered(&redactor,"before abcdefghijk",width);assert!(!shown.contains("abcdefgh"),"an interrupted known value escaped: {shown}");assert!(shown.contains("before"));
    }
}

#[test]
fn zones_are_database_names_and_overlap_has_one_occurrence() {
    let f=Fixture::new("zone-inputs");let store=Schedule::at(f.root.join("schedule"),Policy::default()).unwrap();
    for zone in ["../../etc/passwd","/etc/localtime","EST5EDT,M3.2.0,M11.1.0","UTC\nForged","Gone/Zone","Etc/Unknown"] {
        assert!(store.create(&Draft {title:"Invalid".into(),zone:zone.into(),repeat:"daily".into(),..Draft::default()}).is_err(),"accepted {zone:?}");
    }
    let id=store.create(&Draft {title:"Overlap".into(),starts_at:stamp("2026-10-31T05:30:00Z"),duration_secs:60,repeat:"daily".into(),zone:"America/New_York".into(),..Draft::default()}).unwrap();
    let rows=store.in_range(stamp("2026-10-31T00:00:00Z"),stamp("2026-11-03T00:00:00Z")).unwrap();assert_eq!(rows.iter().map(|r|r.starts_at).collect::<Vec<_>>(),vec![stamp("2026-10-31T05:30:00Z"),stamp("2026-11-01T05:30:00Z"),stamp("2026-11-02T06:30:00Z")]);
    let conn=rusqlite::Connection::open(f.root.join("schedule").join(resolute::storage::stores::SCHEDULE_FILE)).unwrap();
    conn.execute("UPDATE events SET reminder_secs = 0 WHERE id = ?1", [id]).unwrap();
    for zone in ["Gone/Zone", "Etc/Unknown"] {conn.execute("UPDATE events SET zone = ?1 WHERE id = ?2",rusqlite::params![zone,id]).unwrap();assert!(store.reminders_due(stamp("2026-11-01T05:30:00Z"),stamp("2026-10-31T00:00:00Z")).is_err(),"a persisted {zone} was expanded");}
}

#[test]
fn a_provider_label_cannot_forge_terminal_output_or_a_native_key() {
    for name in ["Danger\x1b[2J","Danger\nForged","Danger\u{202e}key","__", "\u{2066}Provider"] {assert!(resolute::cli::providers::a_name_for_your_own(name).is_err(),"unsafe provider label accepted: {name:?}");}
    for provider in resolute::cli::providers::PROVIDERS {assert!(resolute::cli::providers::a_name_for_your_own(&provider.key.to_ascii_uppercase()).is_err());}
    let f=Fixture::new("provider-quoted-label");let layout=Layout::at(f.home());resolute::daemon::models::keep_the_choice(&layout,None,"Cloud [quoted] \"label\"","http://127.0.0.1:1/v1","").unwrap();assert!(resolute::config::load_for_the_daemon(&f.home()).is_ok());
}

#[test]
fn a_series_persists_the_machine_zone_instead_of_re_resolving_it_later() {
    let f=Fixture::new("persist-series-zone");let store=Schedule::at(f.root.join("schedule"),Policy::default()).unwrap();let id=store.create(&Draft {title:"Local".into(),repeat:"daily".into(),..Draft::default()}).unwrap();let event=store.get(id).unwrap();assert!(!event.zone.is_empty(),"the series re-resolves its zone on another machine");assert!(jiff::tz::TimeZone::get(&event.zone).is_ok());
}

#[test]
fn pairing_identifiers_and_fixed_length_secret_guesses_reach_no_state() {
    let f=Fixture::new("pair-secret-guesses");resolute::daemon::credentials::set_the_password(&f.home(),"correct horse battery").unwrap();let (pairing,code)=devices::ask_to_pair(&f.home(),"Tablet","100.64.0.7").unwrap();devices::approve_code(&f.home(),&code, resolute::daemon::levels::Level::Write).unwrap();
    for guessed in ["0".repeat(64),code.clone()] {assert!(devices::approval_for(&f.home(),&guessed).is_err());}
    let secret=devices::approval_for(&f.home(),&pairing).unwrap().unwrap().secret().unwrap().to_string();assert!(devices::approval_for(&f.home(),&pairing).is_err());
    let before=common::reads::must_read(&devices::book_path(&f.home()));let access=browser::Access::new(browser::mint().unwrap(),browser::UNREACHED_GRACE);
    for at in 0..secret.len() {let mut guessed=secret.clone();guessed.replace_range(at..at+1,if &secret[at..at+1]=="0" {"1"} else {"0"});assert!(access.exchange_device(&f.home(),&guessed,"peer".into()).is_err(),"a same-length guess was admitted");}
    assert_eq!(common::reads::must_read(&devices::book_path(&f.home())),before);assert!(access.exchange_device(&f.home(),&secret,"peer".into()).is_ok());
}

#[test]
fn revoked_pages_release_the_admission_limit_without_waiting_for_grace() {
    let f=Fixture::new("revoked-page-slots");resolute::daemon::credentials::set_the_password(&f.home(),"correct horse battery").unwrap();let (pairing,code)=devices::ask_to_pair(&f.home(),"Tablet","100.64.0.7").unwrap();devices::approve_code(&f.home(),&code, resolute::daemon::levels::Level::Write).unwrap();let secret=devices::approval_for(&f.home(),&pairing).unwrap().unwrap().secret().unwrap().to_string();let launch=browser::mint().unwrap();let access=browser::Access::new(launch.clone(),Duration::from_secs(3600));
    for _ in 0..browser::MOST_BROWSERS {assert!(access.exchange_device(&f.home(),&secret,"page".into()).is_ok());}
    assert!(access.exchange_launch_token(&launch,"operator".into()).is_err());let id=devices::signs_in(&f.home(),&secret).unwrap();devices::take_off(&f.home(),&id).unwrap();
    assert!(access.exchange_launch_token(&launch,"operator".into()).is_ok(),"revoked pages still consume every admission slot");
}
