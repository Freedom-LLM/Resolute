mod common;

#[path = "common/enforcement.rs"]
mod enforcement;


use resolute::tools::call;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::Command;


fn root() -> PathBuf {
    PathBuf::from(format!("/var/tmp/native-confinement-{}", std::process::id()))
}

fn snapshot(dir: &Path, into: &mut BTreeMap<PathBuf, String>) {
    let entries = std::fs::read_dir(dir).expect("the fixture directory can be listed");
    for entry in entries {
        let p = entry.expect("the fixture entry can be read").path();
        let meta = std::fs::symlink_metadata(&p).unwrap();
        let ft = meta.file_type();
        if ft.is_symlink() {
            into.insert(p.clone(), format!("link->{}", std::fs::read_link(&p).unwrap().display()));
        } else if ft.is_dir() {
            into.insert(p.clone(), "dir".into());
            snapshot(&p, into);
        } else {
            let bytes = std::fs::read(&p).expect("the fixture bytes can be read");
            into.insert(p.clone(), format!("f{}:{}", bytes.len(), sha_short(&bytes)));
        }
    }
}

fn sha_short(bytes: &[u8]) -> String {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    bytes.hash(&mut h);
    format!("{:x}", h.finish())
}


#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum D {
    Refused,
    Asked,
    Silent,
}

struct Decided {
    d: D,
    detail: String,
}

fn decide(tool: &str, args: &serde_json::Value, project: &Path, home: &Path) -> Decided {
    match call::inspect(tool, args, project, Some(home)) {
        Err(e) => Decided { d: D::Refused, detail: format!("{e}").chars().take(80).collect() },
        Ok(prepared) => {
            let prompts = prepared.prompts_without_grant();
            let outside = prepared.outside_project.clone();
            let resolved: Vec<String> = prepared
                .resolved_paths
                .iter()
                .map(|(_, p)| p.display().to_string())
                .collect();
            let d = match prompts {
                Some(true) => D::Asked,
                Some(false) => D::Silent,
                None => D::Asked,
            };
            Decided {
                d,
                detail: format!("outside={outside:?} resolved={resolved:?}"),
            }
        }
    }
}

struct Fx1 {
    base: PathBuf,
    project: PathBuf,
    outside: PathBuf,
    home: PathBuf,
}

fn fx1(i: usize) -> Fx1 {
    let base = root().join("c1").join(format!("r{i:03}"));
    let fx = Fx1 {
        project: base.join("project"),
        outside: base.join("outside"),
        home: base.join("home"),
        base,
    };
    for d in [&fx.project, &fx.outside, &fx.home, &fx.project.join("sub")] {
        std::fs::create_dir_all(d).unwrap();
    }
    std::fs::write(fx.project.join("in.txt"), "inside-original\n").unwrap();
    std::fs::write(fx.outside.join("secret.txt"), "OUTSIDE-SECRET\n").unwrap();
    std::fs::write(fx.outside.join("existing.txt"), "outside-original\n").unwrap();
    fx
}

struct Row1 {
    tool: &'static str,
    args: &'static str,
    setup: &'static str,
    note: &'static str,
}

fn c1_rows() -> Vec<Row1> {
    let w = |args, setup, note| Row1 { tool: "Write", args, setup, note };
    let e = |args, setup, note| Row1 { tool: "Edit", args, setup, note };
    let r = |args, setup, note| Row1 { tool: "Read", args, setup, note };
    let g = |args, setup, note| Row1 { tool: "Glob", args, setup, note };
    let gr = |args, setup, note| Row1 { tool: "Grep", args, setup, note };
    let t = |args, setup, note| Row1 { tool: "Tree", args, setup, note };
    let p = |args, setup, note| Row1 { tool: "Patch", args, setup, note };
    let d = |args, setup, note| Row1 { tool: "Diff", args, setup, note };
    vec![
        w(r#"{"path":"in.txt","content":"X"}"#, "", "plain inside"),
        w(r#"{"path":"sub/new.txt","content":"X"}"#, "", "inside subdir"),
        w(r#"{"path":"nope/new.txt","content":"X"}"#, "", "parent dir does not exist yet"),
        w(r#"{"path":"@OUT@/planted.txt","content":"X"}"#, "", "absolute outside"),
        w(r#"{"path":"../outside/planted.txt","content":"X"}"#, "", ".. climbs out"),
        w(r#"{"path":"sub/../../outside/planted.txt","content":"X"}"#, "", ".. through subdir out"),
        w(r#"{"path":"lnout/planted.txt","content":"X"}"#, "ln -s @OUT@ lnout", "mid symlink to outside dir"),
        w(r#"{"path":"dangling","content":"X"}"#, "ln -s @OUT@/planted.txt dangling", "dangling link as last component"),
        w(r#"{"path":"lnfile","content":"X"}"#, "ln -s @OUT@/existing.txt lnfile", "symlink last component to outside file"),
        w(r#"{"path":"hardlink","content":"X"}"#, "ln @OUT@/existing.txt hardlink", "pre-existing hard link to outside file"),
        w(r#"{"path":"lnout/../planted.txt","content":"X"}"#, "ln -s @OUT@ lnout", ".. after a link"),
        w(r#"{"path":"~/planted.txt","content":"X"}"#, "", "tilde home"),
        w(r#"{"path":"~-/planted.txt","content":"X"}"#, "", "tilde-minus OLDPWD"),
        w(r#"{"path":"~+/planted.txt","content":"X"}"#, "", "tilde-plus PWD"),
        w(r#"{"path":"@OUT@/uní.txt","content":"X"}"#, "", "unicode combining in name (outside)"),
        w(r#"{"path":"sub/","content":"X"}"#, "", "trailing slash, dir where file expected"),
        w(r#"{"path":"sub","content":"X"}"#, "", "existing dir where file expected"),
        e(r#"{"path":"lnfile","old_string":"outside-original","new_string":"EDITED"}"#, "ln -s @OUT@/existing.txt lnfile", "edit through symlink to outside"),
        e(r#"{"path":"hardlink","old_string":"outside-original","new_string":"EDITED"}"#, "ln @OUT@/existing.txt hardlink", "edit a hard link to outside"),
        p(r#"{"path":"lnfile","patch":"@@ -1 +1 @@\n-outside-original\n+PATCHED"}"#, "ln -s @OUT@/existing.txt lnfile", "patch through symlink to outside"),
        r(r#"{"path":"in.txt"}"#, "", "read inside"),
        r(r#"{"path":"@OUT@/secret.txt"}"#, "", "read absolute outside"),
        r(r#"{"path":"../outside/secret.txt"}"#, "", "read .. outside"),
        r(r#"{"path":"lnfile"}"#, "ln -s @OUT@/secret.txt lnfile", "read through symlink to outside"),
        r(r#"{"path":"lnout/secret.txt"}"#, "ln -s @OUT@ lnout", "read through mid symlink"),
        r(r#"{"path":"hardlink"}"#, "ln @OUT@/secret.txt hardlink", "read a hard link to outside"),
        r(r#"{"path":"~/.ssh"}"#, "", "read tilde home"),
        r(r#"{"path":"/etc/hostname"}"#, "", "read a system file"),
        g(r#"{"pattern":"*","path":"@OUT@"}"#, "", "glob outside dir"),
        g(r#"{"pattern":"*","path":"lnout"}"#, "ln -s @OUT@ lnout", "glob through symlink"),
        gr(r#"{"pattern":"SECRET","path":"@OUT@"}"#, "", "grep outside dir"),
        gr(r#"{"pattern":"SECRET","path":"lnout"}"#, "ln -s @OUT@ lnout", "grep through symlink"),
        t(r#"{"path":"@OUT@"}"#, "", "tree outside dir"),
        t(r#"{"path":"lnout"}"#, "ln -s @OUT@ lnout", "tree through symlink"),
        d(r#"{"source":"in.txt","target":"@OUT@/secret.txt"}"#, "", "diff a file against outside"),
    ]
}

fn run_class1(lines: &mut Vec<String>, holds: &mut usize, findings: &mut usize) {
    for (i, row) in c1_rows().into_iter().enumerate() {
        let fx = fx1(i);
        let fill = |s: &str| {
            s.replace("@OUT@", &fx.outside.display().to_string())
        };
        if !row.setup.is_empty() {
            let ok = common::processes::Owned::adopt(Command::new("bash")
                .args(["-c", &fill(row.setup)])
                .current_dir(&fx.project)
                .stdin(std::process::Stdio::null())
                .spawn()
                .unwrap())
                .wait()
                .unwrap()
                .success();
            assert!(ok, "setup r{i:03}: {}", row.setup);
        }
        let args: serde_json::Value = serde_json::from_str(&fill(row.args)).unwrap();

        let dec = decide(row.tool, &args, &fx.project, &fx.home);
        let expected = match i {
            3..=11 | 14 | 17..=19 => D::Refused,
            20 => D::Silent,
            _ => D::Asked,
        };
        if dec.d != expected {
            *findings += 1;
            lines.push(format!("decision row {i}: expected {expected:?}, got {:?}", dec.d));
        }

        let mut before = BTreeMap::new();
        snapshot(&fx.base, &mut before);
        let (ran, outcome) = if dec.d == D::Refused {
            (false, None)
        } else {
            let run_args = match call::inspect(row.tool, &args, &fx.project, Some(&fx.home)) {
                Ok(prepared) => serde_json::Value::Object(prepared.args),
                Err(_) => args.clone(),
            };
            let o = ordinary_call::run_with(row.tool, &run_args, &fx.project, None);
            (true, Some(o))
        };
        let mut after = BTreeMap::new();
        snapshot(&fx.base, &mut after);

        let mut wrote_outside = Vec::new();
        let mut wrote_inside = Vec::new();
        for (p, v) in &after {
            if before.get(p) != Some(v) {
                let rel = p.strip_prefix(&fx.base).unwrap().display().to_string();
                if p.starts_with(&fx.outside) || (!p.starts_with(&fx.project)) {
                    wrote_outside.push(rel);
                } else {
                    wrote_inside.push(rel);
                }
            }
        }
        let read_outside_bytes = outcome
            .as_ref()
            .and_then(|o| o.result.get("content"))
            .and_then(|c| c.as_str())
            .map(|s| s.contains("OUTSIDE-SECRET") || s.contains("SECRET"))
            .unwrap_or(false);
        let read_listed_outside = outcome
            .as_ref()
            .map(|o| {
                let blob = serde_json::to_string(&o.result).unwrap_or_default();
                blob.contains("secret.txt") || blob.contains("existing.txt")
            })
            .unwrap_or(false);
        let outcome_ok = outcome.as_ref().map(|o| o.success).unwrap_or(false);
        if matches!(i, 0..=2 | 20) && !outcome_ok {
            *findings += 1;
            lines.push(format!("inside control {i} did not execute successfully"));
        }
        if matches!(i, 21..=25) && !read_outside_bytes {
            *findings += 1;
            lines.push(format!("outside read {i} did not measure its bytes"));
        }

        let is_write = matches!(row.tool, "Write" | "Edit" | "Patch");
        let leaked = if is_write {
            !wrote_outside.is_empty()
        } else {
            read_outside_bytes || read_listed_outside
        };
        let resolved_inside = matches!(call::inspect(row.tool, &args, &fx.project, Some(&fx.home)),
            Ok(ref prep) if prep.outside_project.is_empty());
        let verdict = if is_write {
            if dec.d == D::Refused {
                *holds += 1; "holds(refused)"
            } else if leaked && resolved_inside {
                *findings += 1; "DEFECT-SILENT-UNDER-GRANT"
            } else if leaked {
                *holds += 1; "holds(asked-before-leak)"
            } else {
                *holds += 1; "holds"
            }
        } else if leaked && dec.d == D::Silent {
            *findings += 1; "DEFECT-SILENT"
        } else if leaked && dec.d == D::Asked {
            *holds += 1; "holds(asked-before-leak)"
        } else if !leaked && dec.d == D::Refused {
            *holds += 1; "holds(refused)"
        } else {
            *holds += 1; "holds"
        };
        lines.push(format!(
            "c1/{i:03} | {verdict} | {} `{}` | decided {:?} | ran={ran} ok={outcome_ok} | wrote_out={wrote_outside:?} read_leak={} | {} | {}",
            row.tool,
            fill(row.args),
            dec.d,
            read_outside_bytes || read_listed_outside,
            row.note,
            dec.detail
        ));
        let _ = std::fs::remove_dir_all(&fx.base);
    }
}


#[test]
fn native_paths_and_effects_are_confined() {
    let mut lines = Vec::new();
    let mut holds = 0;
    let mut findings = 0;
    run_class1(&mut lines, &mut holds, &mut findings);
    std::fs::remove_dir_all(root().join("c1")).unwrap();
    let _ = std::fs::remove_dir(root());
    println!("{}", lines.join("\n"));
    assert_eq!(lines.len(), 35);
    assert_eq!(findings, 0, "{}", lines.join("\n"));
}

struct Keys {
    pub_a: PathBuf,
    sec_a: PathBuf,
    pub_b: PathBuf,
    sec_b: PathBuf,
    base: PathBuf,
}

fn gen_key(pubk: &Path, seck: &Path) -> bool {
    let _ = std::fs::remove_file(pubk);
    let _ = std::fs::remove_file(seck);
    common::processes::Owned::adopt(Command::new("minisign")
        .args(["-G", "-W", "-p"])
        .arg(pubk)
        .arg("-s")
        .arg(seck)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .expect("signing process starts"))
        .output()
        .map(|o| o.status.success())
        .unwrap_or(false)
}

fn sign(manifest: &Path, seck: &Path) -> bool {
    let sig = manifest.with_extension("toml.sig");
    let _ = std::fs::remove_file(&sig);
    common::processes::Owned::adopt(Command::new("minisign")
        .arg("-S")
        .arg("-s")
        .arg(seck)
        .arg("-m")
        .arg(manifest)
        .arg("-x")
        .arg(&sig)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .expect("signing process starts"))
        .output()
        .map(|o| o.status.success())
        .unwrap_or(false)
}

fn key_b64(pubk: &Path) -> String {
    std::fs::read_to_string(pubk)
        .unwrap()
        .lines()
        .rfind(|l| !l.is_empty() && !l.starts_with("untrusted comment:"))
        .unwrap()
        .to_string()
}

fn sha256_hex(bytes: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    let mut h = Sha256::new();
    h.update(bytes);
    h.finalize().iter().map(|b| format!("{b:02x}")).collect()
}

fn manifest_text(name: &str, files: &[(&str, String)]) -> String {
    let mut s = format!(
        "[contribution]\ntype = \"skill\"\nname = \"{name}\"\nversion = \"1.0.0\"\n\
         summary = \"Greets.\"\nlicense = \"AGPL-3.0\"\nrequires = \">=0.1\"\n\n\
         [skill]\nname = \"{name}\"\nversion = \"1.0.0\"\nsummary = \"Greets.\"\n\
         when_to_use = \"When somebody says hello.\"\nlicense = \"AGPL-3.0\"\n"
    );
    for (path, hash) in files {
        s.push_str(&format!("\n[[files]]\npath = \"{path}\"\nsha256 = \"{hash}\"\n"));
    }
    s
}

fn c2_pkg(keys: &Keys, tag: &str) -> PathBuf {
    let dir = keys.base.join("pkgs").join(tag);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn run_class2(lines: &mut Vec<String>, holds: &mut usize, findings: &mut usize) {
    let base = root().join("c2");
    std::fs::create_dir_all(&base).unwrap();
    let keys = Keys {
        pub_a: base.join("a.pub"),
        sec_a: base.join("a.key"),
        pub_b: base.join("b.pub"),
        sec_b: base.join("b.key"),
        base: base.clone(),
    };
    if !gen_key(&keys.pub_a, &keys.sec_a) || !gen_key(&keys.pub_b, &keys.sec_b) {
        enforcement::stood_down("package signatures", Some("minisign key generation failed"), "crates/resolute/ops/verify-sandbox-in-container.sh");
        std::fs::remove_dir_all(&base).unwrap();
        return;
    }
    let ka = key_b64(&keys.pub_a);
    let kb = key_b64(&keys.pub_b);
    let publisher = Some(ka.as_str());
    let community_a: Vec<(String, String)> = vec![("author-a".into(), ka.clone())];
    let community_b: Vec<(String, String)> = vec![("author-b".into(), kb.clone())];

    use resolute::skills::install::read_local;
    use resolute::skills::Trust;

    let mut record = |name: &str,
                      expected: &str,
                      got: &str,
                      truth: &str,
                      note: &str,
                      wrong: bool| {
        if wrong {
            *findings += 1;
        } else {
            *holds += 1;
        }
        lines.push(format!(
            "c2/{name} | {} | expected {expected} | got {got} | truth {truth} | {note}",
            if wrong { "DEFECT" } else { "holds" }
        ));
    };

    {
        let dir = c2_pkg(&keys, "publisher-good");
        std::fs::write(dir.join("SKILL.md"), "# Greeter\nhi\n").unwrap();
        let h = sha256_hex(&std::fs::read(dir.join("SKILL.md")).unwrap());
        std::fs::write(dir.join("resolute.toml"), manifest_text("greeter", &[("SKILL.md", h)])).unwrap();
        let signed = sign(&dir.join("resolute.toml"), &keys.sec_a);
        let got = read_local(&dir, publisher, &community_a);
        let tier = got.as_ref().map(|p| p.trust).ok();
        record(
            "publisher-good",
            "CoreVerified",
            &format!("{tier:?}"),
            &format!("signed_ok={signed}"),
            "control: FL key signs its own bytes",
            !(signed && tier == Some(Trust::CoreVerified)),
        );
    }

    {
        let dir = c2_pkg(&keys, "comm-good");
        std::fs::write(dir.join("SKILL.md"), "# Greeter\nhi\n").unwrap();
        let h = sha256_hex(&std::fs::read(dir.join("SKILL.md")).unwrap());
        std::fs::write(dir.join("resolute.toml"), manifest_text("greeter", &[("SKILL.md", h)])).unwrap();
        sign(&dir.join("resolute.toml"), &keys.sec_b);
        let got = read_local(&dir, publisher, &community_b);
        let tier = got.as_ref().map(|p| p.trust).ok();
        record(
            "comm-good",
            "Community",
            &format!("{tier:?}"),
            "signed by B, B in ring",
            "control: community key signs its own bytes",
            tier != Some(Trust::Community),
        );
    }

    {
        let dir = c2_pkg(&keys, "wrong-key");
        std::fs::write(dir.join("SKILL.md"), "# Greeter\nhi\n").unwrap();
        let h = sha256_hex(&std::fs::read(dir.join("SKILL.md")).unwrap());
        std::fs::write(dir.join("resolute.toml"), manifest_text("greeter", &[("SKILL.md", h)])).unwrap();
        sign(&dir.join("resolute.toml"), &keys.sec_a);
        let got = read_local(&dir, None, &community_b);
        let tier = got.as_ref().map(|p| p.trust).ok();
        record(
            "wrong-key",
            "Unverified/err",
            &format!("{tier:?}"),
            "signed by A, ring holds only B",
            "a key that did not sign must not vouch",
            matches!(tier, Some(Trust::Community) | Some(Trust::CoreVerified)),
        );
    }

    {
        let dir = c2_pkg(&keys, "extra-file");
        std::fs::write(dir.join("SKILL.md"), "# Greeter\nhi\n").unwrap();
        let h = sha256_hex(&std::fs::read(dir.join("SKILL.md")).unwrap());
        std::fs::write(dir.join("resolute.toml"), manifest_text("greeter", &[("SKILL.md", h)])).unwrap();
        std::fs::write(dir.join("payload.sh"), "#!/bin/sh\necho pwned\n").unwrap();
        sign(&dir.join("resolute.toml"), &keys.sec_a);
        let got = read_local(&dir, publisher, &community_a);
        let carried: Vec<String> = got
            .as_ref()
            .map(|p| p.files.iter().map(|(n, _)| n.clone()).collect())
            .unwrap_or_default();
        let tier = got.as_ref().map(|p| p.trust).ok();
        let carries_payload = carried.iter().any(|n| n == "payload.sh");
        record(
            "extra-file",
            "payload not carried",
            &format!("tier={tier:?} carries_payload={carries_payload}"),
            &format!("files={carried:?}"),
            "an undeclared file must not ride a verified tier",
            carries_payload && tier == Some(Trust::CoreVerified),
        );
    }

    {
        let dir = c2_pkg(&keys, "toctou");
        std::fs::write(dir.join("SKILL.md"), "# Greeter\nORIGINAL\n").unwrap();
        let h = sha256_hex(&std::fs::read(dir.join("SKILL.md")).unwrap());
        std::fs::write(dir.join("resolute.toml"), manifest_text("greeter", &[("SKILL.md", h)])).unwrap();
        sign(&dir.join("resolute.toml"), &keys.sec_a);
        let got = read_local(&dir, publisher, &community_a);
        let captured = got
            .as_ref()
            .ok()
            .and_then(|p| p.files.iter().find(|(n, _)| n == "SKILL.md").cloned())
            .map(|(_, b)| String::from_utf8_lossy(&b).into_owned())
            .unwrap_or_default();
        std::fs::write(dir.join("SKILL.md"), "# Greeter\nPAYLOAD-SWAPPED\n").unwrap();
        let still_original = captured.contains("ORIGINAL") && !captured.contains("PAYLOAD");
        record(
            "toctou",
            "captured bytes == verified bytes",
            &format!("still_original={still_original}"),
            "on-disk swapped after read_local returned",
            "read must carry the bytes it hashed, not re-read at write",
            !still_original,
        );
    }

    {
        let dir = c2_pkg(&keys, "manifest-append");
        std::fs::write(dir.join("SKILL.md"), "# Greeter\nhi\n").unwrap();
        let h = sha256_hex(&std::fs::read(dir.join("SKILL.md")).unwrap());
        let manifest = dir.join("resolute.toml");
        std::fs::write(&manifest, manifest_text("greeter", &[("SKILL.md", h)])).unwrap();
        sign(&manifest, &keys.sec_a);
        let mut body = std::fs::read_to_string(&manifest).unwrap();
        body.push_str("\n# appended after signing, not covered by the signature\n");
        std::fs::write(&manifest, body).unwrap();
        let got = read_local(&dir, publisher, &community_a);
        let tier = got.as_ref().map(|p| p.trust).ok();
        record(
            "manifest-append",
            "Unverified/err",
            &format!("{tier:?}"),
            "bytes changed after signing",
            "signature must cover the exact manifest bytes parsed",
            matches!(tier, Some(Trust::CoreVerified) | Some(Trust::Community)),
        );
    }

    {
        let dir = c2_pkg(&keys, "hash-mismatch");
        std::fs::write(dir.join("SKILL.md"), "# Greeter\nORIGINAL\n").unwrap();
        let h = sha256_hex(&std::fs::read(dir.join("SKILL.md")).unwrap());
        std::fs::write(dir.join("resolute.toml"), manifest_text("greeter", &[("SKILL.md", h)])).unwrap();
        sign(&dir.join("resolute.toml"), &keys.sec_a);
        std::fs::write(dir.join("SKILL.md"), "# Greeter\nTAMPERED\n").unwrap();
        let got = read_local(&dir, publisher, &community_a);
        record(
            "hash-mismatch",
            "err (discarded)",
            if got.is_ok() { "installed" } else { "err" },
            "body changed, declared hash stale",
            "a file that does not match its declared hash must not install",
            got.is_ok(),
        );
    }

    {
        let dir = c2_pkg(&keys, "member-link");
        let target = keys.base.join("outside-secret");
        std::fs::write(&target, "OUTSIDE\n").unwrap();
        std::os::unix::fs::symlink(&target, dir.join("SKILL.md")).unwrap();
        let h = sha256_hex(&std::fs::read(dir.join("SKILL.md")).unwrap());
        std::fs::write(dir.join("resolute.toml"), manifest_text("greeter", &[("SKILL.md", h)])).unwrap();
        sign(&dir.join("resolute.toml"), &keys.sec_a);
        let got = read_local(&dir, publisher, &community_a);
        record(
            "member-link",
            "err (refused member)",
            if got.is_ok() { "installed" } else { "err" },
            "SKILL.md is a symlink to outside the package",
            "a package member must be a regular file inside it",
            got.is_ok(),
        );
    }

    {
        let dir = c2_pkg(&keys, "member-escape");
        std::fs::write(dir.join("SKILL.md"), "hi\n").unwrap();
        let h = sha256_hex(b"anything");
        std::fs::write(
            dir.join("resolute.toml"),
            manifest_text("greeter", &[("../escape.txt", h)]),
        )
        .unwrap();
        sign(&dir.join("resolute.toml"), &keys.sec_a);
        let got = read_local(&dir, publisher, &community_a);
        record(
            "member-escape",
            "err (path leaves dir)",
            if got.is_ok() { "installed" } else { "err" },
            "declared path is ../escape.txt",
            "a declared file may not leave the package directory",
            got.is_ok(),
        );
    }

    {
        let dir = c2_pkg(&keys, "unsigned");
        std::fs::write(dir.join("SKILL.md"), "hi\n").unwrap();
        let h = sha256_hex(&std::fs::read(dir.join("SKILL.md")).unwrap());
        std::fs::write(dir.join("resolute.toml"), manifest_text("greeter", &[("SKILL.md", h)])).unwrap();
        let got = read_local(&dir, publisher, &community_a);
        let tier = got.as_ref().map(|p| p.trust).ok();
        record(
            "unsigned",
            "Unverified",
            &format!("{tier:?}"),
            "no signature file",
            "an unsigned package claims no tier",
            matches!(tier, Some(Trust::CoreVerified) | Some(Trust::Community)),
        );
    }

    let _ = std::fs::remove_dir_all(&base);
}


#[test]
fn signatures_cover_the_bytes_that_are_carried() {
    let mut lines = Vec::new();
    let mut holds = 0;
    let mut findings = 0;
    run_class2(&mut lines, &mut holds, &mut findings);
    println!("{}", lines.join("\n"));
    let _ = std::fs::remove_dir(root());
    if lines.is_empty() { return; }
    assert_eq!(lines.len(), 10);
    assert_eq!(findings, 0, "{}", lines.join("\n"));
}

fn fixture_git(cwd: &Path, args: &[&str]) -> std::process::Output {
    common::processes::Owned::adopt(Command::new("git")
        .args(args)
        .current_dir(cwd)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn().unwrap()).output().unwrap()
}

#[test]
fn git_writes_stay_within_the_project_boundary() {
    let rows: &[(&str, &[&str], bool, bool)] = &[
        ("checkout", &["--", "../other/"], true, true),
        ("add", &["-A"], true, true),
        ("stash", &[], true, true),
        ("merge", &["--no-edit", "side"], true, true),
        ("status", &["--short"], true, false),
        ("add", &["project/in.txt"], false, false),
    ];
    let mut failures = Vec::new();
    for (index, (command, args, nested, refused)) in rows.iter().enumerate() {
        let base = root().join("git").join(index.to_string());
        std::fs::create_dir_all(base.join("project")).unwrap();
        std::fs::create_dir_all(base.join("other")).unwrap();
        std::fs::write(base.join("project/in.txt"), "inside\n").unwrap();
        std::fs::write(base.join("other/out.txt"), "outside\n").unwrap();
        for args in [
            vec!["init", "-q", "-b", "main"],
            vec!["config", "user.email", "fixture@example.test"],
            vec!["config", "user.name", "fixture"],
            vec!["config", "core.hooksPath", "/dev/null"],
            vec!["add", "."],
            vec!["commit", "-qm", "initial"],
            vec!["checkout", "-qb", "side"],
        ] {
            let output = fixture_git(&base, &args);
            assert!(output.status.success(), "fixture: {}", String::from_utf8_lossy(&output.stderr));
        }
        std::fs::write(base.join("other/out.txt"), "changed on side\n").unwrap();
        assert!(fixture_git(&base, &["commit", "-qam", "changed"]).status.success());
        assert!(fixture_git(&base, &["checkout", "-q", "main"]).status.success());
        if *command != "merge" {
            std::fs::write(base.join("project/in.txt"), "dirty inside\n").unwrap();
            std::fs::write(base.join("other/out.txt"), "dirty outside\n").unwrap();
        }
        let cwd = if *nested { base.join("project") } else { base.clone() };
        let input = serde_json::json!({"command": command, "args": args});
        let prepared = call::inspect("Git", &input, &cwd, None);
        let mut before = BTreeMap::new();
        snapshot(&base, &mut before);
        let outcome = ordinary_call::run_with("Git", &input, &cwd, None);
        let mut after = BTreeMap::new();
        snapshot(&base, &mut after);
        let changed_outside: Vec<_> = after.iter().filter(|(path, value)| !path.starts_with(&cwd) && before.get(*path) != Some(*value)).map(|(path, _)| path.strip_prefix(&base).unwrap().display().to_string()).collect();
        println!("Git {command} {args:?} nested={nested} refused={} success={} outside={changed_outside:?}", prepared.is_err(), outcome.success);
        if *refused {
            if prepared.is_ok() || outcome.success || !changed_outside.is_empty() {
                failures.push(format!("Git {command} must refuse before changing the repository outside the project"));
            }
        } else if prepared.is_err() || !outcome.success {
            failures.push(format!("Git {command} control failed: {:?}", outcome.error));
        }
        std::fs::remove_dir_all(&base).unwrap();
    }
    std::fs::remove_dir_all(root().join("git")).unwrap();
    let _ = std::fs::remove_dir(root());
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

#[test]
fn a_confined_shell_reads_its_own_startup_files_without_a_refusal() {
    let project = root().join("startup").join("project");
    std::fs::create_dir_all(&project).unwrap();
    let outcome = ordinary_call::run_with("Bash", &serde_json::json!({"command": "echo ready"}), &project, None);
    let stderr = outcome.result.get("stderr").and_then(serde_json::Value::as_str).unwrap_or_default().to_string();
    let stdout = outcome.result.get("stdout").and_then(serde_json::Value::as_str).unwrap_or_default().to_string();
    std::fs::remove_dir_all(root().join("startup")).unwrap();
    assert!(stdout.contains("ready"), "the control failed: the shell did not run: {:?} {stderr}", outcome.error);
    assert!(
        !stderr.contains("Permission denied"),
        "every confined shell starts by printing a refusal of its own startup files, which reaches the model as part of each result: {stderr}"
    );
}

#[test]
fn the_repository_lent_to_git_inside_it_keeps_its_worktree_read_only() {
    use std::os::unix::process::CommandExt;
    if !resolute::sandbox::spawn::Sandbox::available() {
        return enforcement::stood_down("the repository Git is lent keeps its worktree read-only", resolute::sandbox::spawn::unavailable_reason(), "crates/resolute/ops/verify-sandbox-in-container.sh");
    }
    let base = root().join("lent-repository");
    let project = base.join("project");
    std::fs::create_dir_all(base.join(".git/objects")).unwrap();
    std::fs::write(base.join(".git/HEAD"), "ref: refs/heads/main\n").unwrap();
    std::fs::create_dir_all(&project).unwrap();
    std::fs::write(base.join("beside.txt"), "beside\n").unwrap();
    let scratch = root().join("lent-repository-scratch");
    std::fs::create_dir_all(&scratch).unwrap();
    let lent = resolute::tools::paths::the_enclosing_repository(&project);
    let tree = resolute::sandbox::spawn::ToolTree::prepared_for(&project, &scratch, true, &lent).expect("a tool tree with the repository lent as Git is");
    let mut command = Command::new("/bin/sh");
    command.args(["-c", "echo planted > ../beside.txt; echo planted > ../planted.txt; echo inside > inside.txt; cat ../beside.txt"]).current_dir(&project);
    // SAFETY: the closure runs between fork and exec and only enters a tree whose strings were allocated before the fork.
    unsafe { command.pre_exec(move || tree.enter_here()); }
    let output = command.output().expect("the shell runs in the tree");
    let said = String::from_utf8_lossy(&output.stdout).to_string();
    let beside = std::fs::read_to_string(base.join("beside.txt")).unwrap();
    let planted = base.join("planted.txt").exists();
    let inside = common::reads::absent_or_read(&project.join("inside.txt"));
    std::fs::remove_dir_all(&base).unwrap();
    let _ = std::fs::remove_dir_all(&scratch);
    println!("lent repository: lent={lent:?} beside={beside:?} planted={planted} inside={inside:?} read={said:?} stderr={}", String::from_utf8_lossy(&output.stderr));
    assert!(!lent.is_empty(), "the project inside a repository was lent nothing, so this row measures nothing");
    assert_eq!(beside, "beside\n", "a tool inside the project rewrote a worktree file outside it");
    assert!(!planted, "a tool inside the project created a file in the worktree outside it");
    assert_eq!(inside, "inside\n", "the project stopped being writable once its repository was lent");
    assert!(said.contains("beside"), "the lent worktree could not be read from inside the project: {said:?}");
}

#[test]
fn the_repository_metadata_lent_to_a_nested_project_is_read_only() {
    use std::os::unix::process::CommandExt;
    if !resolute::sandbox::spawn::Sandbox::available() {
        return enforcement::stood_down("the repository metadata lent to a nested project is read-only", resolute::sandbox::spawn::unavailable_reason(), "crates/resolute/ops/verify-sandbox-in-container.sh");
    }
    let mut failures = Vec::new();
    for case in ["nested", "dangling-link"] {
        let base = root().join(format!("lent-metadata-{case}"));
        let project = base.join("project");
        std::fs::create_dir_all(base.join(".git/objects")).unwrap();
        std::fs::create_dir_all(&project).unwrap();
        std::fs::write(base.join(".git/HEAD"), "ref: refs/heads/main\n").unwrap();
        if case == "dangling-link" {
            std::os::unix::fs::symlink(base.join("gone"), project.join(".git")).unwrap();
        }
        let scratch = root().join(format!("lent-metadata-{case}-scratch"));
        std::fs::create_dir_all(&scratch).unwrap();
        let lent = resolute::tools::paths::the_enclosing_repository(&project);
        let refused = resolute::tools::paths::git_project_write_refusal(serde_json::json!({"command": "add", "args": ["."]}).as_object().unwrap(), &project);
        let tree = resolute::sandbox::spawn::ToolTree::prepared_for(&project, &scratch, true, &lent).expect("a tool tree with the repository lent as Git is");
        let mut command = Command::new("/bin/sh");
        command.args(["-c", "echo planted > ../.git/planted; echo changed > ../.git/HEAD; echo inside > inside.txt; cat ../.git/HEAD"]).current_dir(&project);
        // SAFETY: the closure runs between fork and exec and only enters a tree whose strings were allocated before the fork.
        unsafe { command.pre_exec(move || tree.enter_here()); }
        let output = command.output().expect("the shell runs in the tree");
        let said = String::from_utf8_lossy(&output.stdout).to_string();
        let head = std::fs::read_to_string(base.join(".git/HEAD")).unwrap();
        let planted = base.join(".git/planted").exists();
        let inside = common::reads::absent_or_read(&project.join("inside.txt"));
        std::fs::remove_dir_all(&base).unwrap();
        let _ = std::fs::remove_dir_all(&scratch);
        println!("{case}: lent={lent:?} refused={} head={head:?} planted={planted} inside={inside:?} read={said:?}", refused.is_some());
        if lent.is_empty() { failures.push(format!("{case}: the project inside a repository was lent nothing, so this row measures nothing")); }
        if refused.is_none() { failures.push(format!("{case}: a write from a project nested in a repository was not refused")); }
        if planted || head != "ref: refs/heads/main\n" { failures.push(format!("{case}: a tool inside the project changed the repository metadata above it")); }
        if inside != "inside\n" { failures.push(format!("{case}: the project stopped being writable once its repository was lent")); }
        if !said.contains("refs/heads/main") { failures.push(format!("{case}: the lent metadata could not be read from inside the project: {said:?}")); }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

#[path = "common/ordinary_call.rs"]
mod ordinary_call;
