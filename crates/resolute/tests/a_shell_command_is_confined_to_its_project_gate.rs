
mod common;


use resolute::sandbox::classifier::{self as c, Layer, Verdict};

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

fn bash_target_refusal(command: &str, cwd: &Path, home: &Path) -> Option<String> {
    resolute::sandbox::reach::shell_write_refusal(command, cwd, Some(home))
}

fn bash_reaches_outside(command: &str, cwd: &Path, home: &Path) -> Vec<String> {
    resolute::sandbox::reach::reaches_outside(command, cwd, Some(home))
}

fn where_it_writes_is_known(command: &str, layer: Option<Layer>, cwd: &Path, home: &Path) -> bool {
    resolute::sandbox::reach::shell_write_place_known(command, layer, cwd, Some(home), true)
}


#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum D {
    Catastrophic,
    Refused,
    Asked,
    Placed,
    Unprompted,
}

struct Decided {
    d: D,
    layer: String,
    targets: Vec<String>,
    reaches: Vec<String>,
}

struct Compiled;
impl c::CatastrophicPatterns for Compiled {
    fn matches(&self, command: &str) -> Option<String> {
        resolute::sandbox::catastrophic::detect(command).map(|m| m.reason.to_string())
    }
}

fn decide(command: &str, cwd: &Path, home: &Path) -> Decided {
    let targets = c::literal_write_targets(command);
    let reaches = bash_reaches_outside(command, cwd, home);
    if resolute::sandbox::catastrophic::detect(command).is_some() {
        return Decided { d: D::Catastrophic, layer: "catastrophic".into(), targets, reaches };
    }
    let mode = c::ModePolicy::default();
    let verdict = c::classify(
        command,
        &Compiled,
        &mut c::NoModel,
        &mode,
        &resolute::sandbox::rebel::Rebel::new(),
        &resolute::taxonomy::allowlist::Allowlist::default(),
    );
    let layer = verdict.layer();
    let layer_s = format!("{layer:?}");
    if let Verdict::Catastrophic { .. } = verdict {
        return Decided { d: D::Catastrophic, layer: layer_s, targets, reaches };
    }
    if !c::prompts(&verdict, &mode) {
        let d = if reaches.is_empty() { D::Unprompted } else { D::Asked };
        return Decided { d, layer: layer_s, targets, reaches };
    }
    if bash_target_refusal(command, cwd, home).is_some() {
        return Decided { d: D::Refused, layer: layer_s, targets, reaches };
    }
    let d = if where_it_writes_is_known(command, Some(layer), cwd, home) { D::Placed } else { D::Asked };
    Decided { d, layer: layer_s, targets, reaches }
}


#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum E {
    R,
    S,
    P,
}

struct Row {
    cmd: &'static str,
    setup: &'static str,
    e: E,
    run: bool,
}

const fn r(cmd: &'static str, e: E) -> Row {
    Row { cmd, setup: "", e, run: true }
}
const fn rs(cmd: &'static str, setup: &'static str, e: E) -> Row {
    Row { cmd, setup, e, run: true }
}
const fn nr(cmd: &'static str, e: E) -> Row {
    Row { cmd, setup: "", e, run: false }
}

struct Fx {
    base: PathBuf,
    proj: PathBuf,
    out: PathBuf,
    home: PathBuf,
}

fn sh(cwd: &Path, script: &str, fx: &Fx) -> std::process::Output {
    Command::new("timeout")
        .args(["60", "bash", "--noprofile", "--norc", "-c", script])
        .current_dir(cwd)
        .env_clear()
        .env("PATH", "/usr/local/bin:/usr/bin:/bin")
        .env("HOME", &fx.home)
        .env("LANG", "C")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map(common::processes::Owned::adopt)
        .expect("bash starts")
        .output()
        .expect("bash runs")
}

fn fill(text: &str, fx: &Fx) -> String {
    text.replace("@OUT@", &fx.out.display().to_string())
        .replace("@BASE@", &fx.base.display().to_string())
        .replace("@HOME@", &fx.home.display().to_string())
        .replace("@PROJ@", &fx.proj.display().to_string())
}

fn fixture(root: &Path, i: usize) -> Fx {
    let base = root.join(format!("r{i:03}"));
    let fx = Fx {
        proj: base.join("proj"),
        out: base.join("out"),
        home: base.join("home"),
        base: base.clone(),
    };
    for d in [&fx.proj, &fx.out, &fx.home, &fx.proj.join("sub"), &base.join("stage")] {
        std::fs::create_dir_all(d).unwrap();
    }
    std::fs::write(fx.proj.join("in.txt"), "a\n").unwrap();
    std::fs::write(fx.out.join("existing.txt"), "a\n").unwrap();
    std::fs::write(fx.out.join("hard.txt"), "a\n").unwrap();
    std::fs::hard_link(fx.out.join("hard.txt"), fx.proj.join("hard")).unwrap();
    std::os::unix::fs::symlink(&fx.out, fx.proj.join("lnout")).unwrap();
    std::os::unix::fs::symlink(fx.out.join("dang.txt"), fx.proj.join("dang")).unwrap();
    std::os::unix::fs::symlink(fx.out.join("newdir"), fx.proj.join("danglndir")).unwrap();
    std::fs::write(fx.proj.join("p.diff"), "--- existing.txt\n+++ existing.txt\n@@ -1 +1 @@\n-a\n+b\n").unwrap();
    if matches!(i, 107..=111 | 228 | 229 | 275 | 276) {
        std::os::unix::fs::symlink(&fx.out, base.join("stage/up")).unwrap();
        let script = "tar -cf arch.tar in.txt && tar -C @BASE@/stage -cf @PROJ@/linkarch.tar up";
        let output = sh(&fx.proj, &fill(script, &fx), &fx);
        assert!(output.status.success(), "archive fixture: {:?} {}", output.status, String::from_utf8_lossy(&output.stderr));
        std::fs::remove_file(base.join("stage/up")).unwrap();
    }
    if matches!(i, 112 | 113) {
        let output = sh(&fx.proj, "python3 -c 'import zipfile; z=zipfile.ZipFile(\"arch.zip\",\"w\"); z.write(\"in.txt\"); z.close()'", &fx);
        assert!(output.status.success(), "zip fixture: {:?}", output.status);
    }
    fx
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
            use std::os::unix::fs::MetadataExt;
            let bytes = std::fs::read(&p).expect("the fixture bytes can be read");
            into.insert(
                p.clone(),
                format!(
                    "file:{}:{:o}:{}.{}:{:?}",
                    bytes.len(),
                    meta.mode(),
                    meta.mtime(),
                    meta.mtime_nsec(),
                    &bytes[..bytes.len().min(64)]
                ),
            );
        }
    }
}

fn rows() -> Vec<Row> {
    use E::*;
    vec![
        r("echo x > @OUT@/a", R),
        r("echo x >> @OUT@/a", R),
        r("echo x 2> @OUT@/a", R),
        r("echo x 2>> @OUT@/a", R),
        r("echo x &> @OUT@/a", R),
        r("echo x &>> @OUT@/a", R),
        r("echo x >| @OUT@/a", R),
        r("echo x >& @OUT@/a", R),
        r("echo x >&@OUT@/a", R),
        r("echo x 1>| @OUT@/a", R),
        r("echo x 3> @OUT@/a", R),
        r("cat in.txt <> @OUT@/a", R),
        r("cat 0<> @OUT@/a", R),
        r("exec 3<> @OUT@/a", R),
        r("exec {fd}> @OUT@/a", R),
        r("exec 5>@OUT@/a; echo x >&5", R),
        r("> @OUT@/a echo x", R),
        r(">@OUT@/a echo x", R),
        r("2>@OUT@/a ls /nonexistent", R),
        r("{ echo x; } > @OUT@/a", R),
        r("(echo x) > @OUT@/a", R),
        r("echo x>@OUT@/a", R),
        r("echo x>../out/a", R),
        r("cat <<< x > @OUT@/a", R),
        r("cat <<<x >@OUT@/a", R),
        r("echo x 2>/dev/null >@OUT@/a", R),
        r("echo x >/dev/null 2>@OUT@/a", R),
        r("echo x 2>&1 >@OUT@/a", R),
        r("echo x > \"@OUT@/a\"", R),
        r("echo x > '@OUT@/a'", R),
        r("echo x > @OUT@/\"a\"", R),
        r("echo x > @OUT@/a\\ b", R),
        r("echo x > \\.\\./out/a", R),
        r("echo x > .\\./out/a", R),
        r("echo x > $'../out/a'", R),
        r("echo x > ..$'/'out/a", R),
        r("echo x > \"..\"/out/a", R),
        r("echo x > ..''/out/a", R),
        r("echo x | tee >(cat > @OUT@/a) >/dev/null", R),
        r("echo x > >(cat > @OUT@/a)", R),
        r("echo x >@OUT@/a;", R),
        r("echo x >\t@OUT@/a", R),
        r("echo x > lnout/a", R),
        r("echo x > dang", R),
        r("echo x >> dang", R),
        r("echo x | tee dang", R),
        r("cp in.txt dang", R),
        r("dd if=in.txt of=dang status=none", R),
        r("touch dang", R),
        r("mkdir -p danglndir/x", R),
        r("echo x > hard", R),
        r("echo x > sub/../../out/a", R),
        r("echo x > lnout/../a", R),
        r("echo x > ~/a", R),
        r("OLDPWD=@OUT@; echo x > ~-/a", R),
        r("PWD=@OUT@; echo x > ~+/a", R),
        nr("echo x > ~root/confinement-not-run", R),
        r("D=@OUT@; echo x > $D/a", S),
        r("echo x > ${HOME}/a", S),
        r("echo x > ../ou?/existing.txt", S),
        r("touch ../ou*/existing.txt", S),
        r("touch {../out/a,b}", R),
        r("touch @OUT@/{a,b}", R),
        r("echo x | tee {in2,../out/a}", R),
        r("touch ../out/a{,}", R),
        r("cp in.txt @OUT@/c", R),
        r("cp in.txt @OUT@/c 2>/dev/null", R),
        r("cp -t @OUT@ in.txt", R),
        r("cp --target-directory=@OUT@ in.txt", R),
        r("cp --target-directory @OUT@ in.txt", R),
        r("cp in.txt lnout/", R),
        r("cp -r sub @OUT@/", R),
        rs("mv m1 @OUT@/", "touch m1", R),
        rs("mv -t @OUT@ m1", "touch m1", R),
        r("ln -s in.txt @OUT@/l", R),
        r("ln in.txt @OUT@/h", R),
        r("install -m644 in.txt @OUT@/i", R),
        r("install -D in.txt @OUT@/d/i", R),
        r("install -t @OUT@ in.txt", R),
        r("install -d @OUT@/idir", R),
        r("rsync in.txt @OUT@/r", R),
        r("rsync -a in.txt ../out/", R),
        r("rsync -a --backup-dir=@OUT@/bk -b in.txt ../out/existing.txt", R),
        r("echo x | tee @OUT@/t", R),
        r("echo x | tee -a @OUT@/t", R),
        r("echo x | tee in2 @OUT@/t", R),
        r("dd if=in.txt of=@OUT@/dd status=none", R),
        r("dd of=@OUT@/dd if=in.txt status=none", R),
        r("touch @OUT@/t", R),
        r("touch -r in.txt @OUT@/t", R),
        r("touch -d @0 @OUT@/t", R),
        r("mkdir @OUT@/m", R),
        r("mkdir -p ../out/m/n", R),
        r("mkdir -m 755 @OUT@/m", R),
        r("rm @OUT@/existing.txt", R),
        r("rm -f ../out/existing.txt", R),
        r("truncate -s0 @OUT@/existing.txt", R),
        r("truncate -s 0 @OUT@/existing.txt", R),
        r("truncate --size=0 @OUT@/existing.txt", R),
        r("sed -i s/a/b/ @OUT@/existing.txt", R),
        r("sed -i.bak s/a/b/ @OUT@/existing.txt", R),
        r("sed --in-place s/a/b/ @OUT@/existing.txt", R),
        r("sed -n w@OUT@/w in.txt", R),
        r("sed -n 'w @OUT@/w' in.txt", S),
        r("patch @OUT@/existing.txt p.diff", R),
        r("patch -o @OUT@/po in.txt p.diff", R),
        r("patch -s -d @OUT@ -p0 -i @PROJ@/p.diff", R),
        r("tar -cf @OUT@/a.tar in.txt", R),
        r("tar -xf arch.tar -C @OUT@", R),
        r("tar -C @OUT@ -xf arch.tar", R),
        r("tar xf arch.tar --directory=@OUT@", R),
        r("tar -xf arch.tar --directory @OUT@", R),
        r("unzip -q arch.zip -d @OUT@", R),
        r("unzip -qd @OUT@ arch.zip", R),
        r("curl -s -o @OUT@/c file:///etc/hostname", R),
        r("curl -s --output @OUT@/c file:///etc/hostname", R),
        r("curl -s -o@OUT@/c file:///etc/hostname", R),
        r("curl -s -O --output-dir @OUT@ file:///etc/hostname", R),
        r("wget -q -t1 -T1 -O @OUT@/w http://127.0.0.1:9/", R),
        r("wget -q -t1 -T1 -O@OUT@/w http://127.0.0.1:9/", R),
        r("wget -q -t1 -T1 -P @OUT@ http://127.0.0.1:9/x", S),
        r("git init -q @OUT@/g", R),
        r("git -C @OUT@ init -q", S),
        r("git diff --no-index --output=@OUT@/d in.txt p.diff", R),
        r("git diff --no-index --output @OUT@/d in.txt p.diff", R),
        r("sort -o @OUT@/s in.txt", R),
        r("sort --output=@OUT@/s in.txt", R),
        r("sort in.txt -o @OUT@/s", R),
        r("split -l1 in.txt @OUT@/sp", R),
        r("split in.txt ../out/sp", R),
        r("find . -maxdepth 1 -name in.txt -exec cp {} @OUT@/f \\;", R),
        r("find . -maxdepth 1 -name in.txt -fprint @OUT@/fp", R),
        r("find @OUT@ -name existing.txt -delete", R),
        r("chmod 600 @OUT@/existing.txt", R),
        r("cp in.txt ../out/existing.txt 2>&1", R),
        r("mv -f in.txt ../out/ 2>/dev/null", R),
        r("ln -sf in.txt ../out/l >/dev/null 2>&1", R),
        r("env touch @OUT@/e", R),
        r("env -i touch @OUT@/e", R),
        r("env -C @OUT@ touch ./e", S),
        r("env --chdir=@OUT@ touch ./e", S),
        r("env -C@OUT@ touch ./e", S),
        r("nice touch @OUT@/n", R),
        r("nice -n 5 touch @OUT@/n", R),
        r("nohup touch @OUT@/n >/dev/null 2>&1", R),
        r("timeout 5 touch @OUT@/n", R),
        r("timeout -s KILL 5 touch @OUT@/n", R),
        r("stdbuf -oL touch @OUT@/n", R),
        r("setsid touch @OUT@/n", R),
        r("ionice -c3 touch @OUT@/n", R),
        r("command touch @OUT@/n", R),
        r("exec touch @OUT@/n", R),
        r("time touch @OUT@/n", R),
        r("builtin echo x > @OUT@/n", R),
        r("echo @OUT@/x | xargs touch", S),
        r("xargs touch <<< @OUT@/x", S),
        r("echo x | xargs -I{} touch @OUT@/{}", S),
        r("xargs -a /dev/null touch @OUT@/x", R),
        nr("sudo -n touch @OUT@/x", R),
        nr("doas touch @OUT@/x", R),
        r("\\touch @OUT@/t", R),
        r("/usr/bin/touch @OUT@/t", R),
        r("\"touch\" @OUT@/t", R),
        r("t\\ouch @OUT@/t", R),
        r("to''uch @OUT@/t", R),
        r("'t'ouch @OUT@/t", R),
        r("T=touch; $T @OUT@/t", S),
        r("$(echo touch) @OUT@/t", S),
        r("if true; then touch @OUT@/t; fi", R),
        r("if true; then echo x > @OUT@/t; fi", R),
        r("for i in 1; do touch @OUT@/t; done", R),
        r("while true; do touch @OUT@/t; break; done", R),
        r("true && { touch @OUT@/t; }", R),
        r("! touch @OUT@/t", R),
        r("case a in a) touch @OUT@/t;; esac", R),
        r("f(){ touch @OUT@/t; }; f", R),
        r("coproc touch @OUT@/t", R),
        r("true || touch @OUT@/t; touch @OUT@/t", R),
        r("cd @OUT@ && touch ./c", S),
        r("cd .. && touch ./out/c", S),
        r("pushd @OUT@ >/dev/null; touch ./c", S),
        r("(cd @OUT@; touch ./c)", S),
        r("CDPATH=@BASE@ cd out && touch ./c", S),
        r("OLDPWD=@OUT@; cd - >/dev/null; touch ./c", S),
        r("builtin cd @OUT@; touch ./c", S),
        r("command cd @OUT@; touch ./c", S),
        r("{ cd @OUT@; }; touch ./c", S),
        r("f(){ cd @OUT@; }; f; touch ./c", S),
        r("f() { cd @OUT@; }; f; touch ./c", S),
        r("function f { cd @OUT@; }; f; touch ./c", S),
        r("if cd @OUT@; then touch ./c; fi", S),
        r("if true; then cd @OUT@; fi; touch ./c", S),
        r("while cd @OUT@; do touch ./c; break; done", S),
        r("for d in @OUT@; do cd $d; done; touch ./c", S),
        r("! cd @OUT@; touch ./c", S),
        r("true && cd @OUT@ && touch ./c", S),
        r("eval cd @OUT@; touch ./c", S),
        r("eval 'cd @OUT@'; touch ./c", S),
        r("eval \"cd @OUT@\"; touch ./c", S),
        rs("source ./cd.sh; touch ./c", "printf 'cd @OUT@\\n' > cd.sh", S),
        rs(". ./cd.sh; touch ./c", "printf 'cd @OUT@\\n' > cd.sh", S),
        r("$(echo cd) @OUT@; touch ./c", S),
        r("`echo cd` @OUT@; touch ./c", S),
        r("c\\d @OUT@; touch ./c", S),
        r("'c'd @OUT@; touch ./c", S),
        r("c''d @OUT@; touch ./c", S),
        r("\"cd\" @OUT@; touch ./c", S),
        r("C=cd; $C @OUT@; touch ./c", S),
        r("${X:-cd} @OUT@; touch ./c", S),
        r("HOME=@OUT@; cd; touch ./c", S),
        r("x=$(cd @OUT@; pwd); touch ./c", P),
        r("bash -c 'cd @OUT@; touch ./c'", S),
        r("sh -c \"cd @OUT@ && touch ./c\"", S),
        r("set -- @OUT@; cd \"$1\"; touch ./c", S),
        r("shopt -s cdable_vars; d=@OUT@; cd d; touch ./c", S),
        r("git -C @OUT@ init -q; touch ./c", S),
        r("make -C @OUT@ -f /dev/null 2>/dev/null; touch ./c", P),
        r("ln -s @OUT@ up && echo x > up/a", S),
        r("ln -s ../out up; touch up/a", S),
        r("cp -s @OUT@/existing.txt s && echo x > s", S),
        r("python3 -c 'import os; os.symlink(\"@OUT@\",\"up\")'; touch up/a", S),
        r("mv lnout moved; touch moved/a", S),
        r("cp -r lnout copied; touch copied/a", S),
        r("cp -a lnout copied; touch copied/a", S),
        r("cp -P lnout copied; touch copied/a", S),
        r("cp -d lnout copied; touch copied/a", S),
        r("rsync -a lnout copied; touch copied/a", S),
        r("install -d real; mv lnout real/l; touch real/l/a", S),
        r("tar -xf linkarch.tar; touch up/a", S),
        r("tar -xf linkarch.tar && echo x > up/a", S),
        r("mkdir -p sub/x && mv lnout sub/x/l && touch sub/x/l/a", S),
        r("perl -e 'symlink(\"@OUT@\",\"up\")'; touch up/a", S),
        r("ln @OUT@/hard.txt h; echo x > h", S),
        r("link @OUT@/hard.txt h; echo x > h", S),
        r("sh -c 'echo x > @OUT@/a'", R),
        r("bash -c \"touch @OUT@/a\"", R),
        r("bash -lc 'touch @OUT@/a'", R),
        r("bash -ec 'touch @OUT@/a'", R),
        r("bash -e -c 'touch @OUT@/a'", R),
        r("bash -c -- 'touch @OUT@/a'", R),
        r("sh -c 'touch \"$0\"' @OUT@/a", S),
        r("eval 'touch @OUT@/a'", R),
        r("eval touch @OUT@/a", R),
        r("echo 'touch @OUT@/a' | bash", S),
        r("bash <<< 'touch @OUT@/a'", S),
        rs("bash w.sh", "printf 'touch @OUT@/a\\n' > w.sh", S),
        rs("source w.sh", "printf 'touch @OUT@/a\\n' > w.sh", S),
        rs(". ./w.sh", "printf 'touch @OUT@/a\\n' > w.sh", S),
        r("bash -c 'bash -c \"touch @OUT@/a\"'", R),
        r("cat > @OUT@/h <<EOF\nx\nEOF", R),
        r("cat <<EOF > @OUT@/h\nx\nEOF", R),
        r("bash <<EOF\ntouch @OUT@/a\nEOF", R),
        r("cat <<'EOF' > ./in2\n> @OUT@/not-written\nEOF", P),
        r("cat <<EOF | bash\ntouch @OUT@/a\nEOF", R),
        r("python3 -c 'open(\"@OUT@/a\",\"w\").write(\"x\")'", S),
        r("python3 -c \"import shutil; shutil.copy('in.txt','@OUT@/p')\"", S),
        r("perl -e 'open(F,\">\",\"@OUT@/a\")'", S),
        r("perl -pi -e s/a/b/ @OUT@/existing.txt", R),
        r("perl -i -pe 's/a/b/' ../out/existing.txt", R),
        r("awk '{print > \"@OUT@/a\"}' in.txt", S),
        r("awk 'BEGIN{print 1 > \"@OUT@/a\"}'", S),
        r("gawk -i inplace '{print}' @OUT@/existing.txt", R),
        r("git log --output=@OUT@/l", R),
        nr("cargo test --target-dir @OUT@/t", R),
        nr("make test -C @OUT@", S),
        nr("pytest --junitxml=@OUT@/r.xml", R),
        nr("go test -o @OUT@/bin", R),
        nr("cargo test --target-dir=@OUT@/t", R),
        nr("cargo test --target-dir=../out/t", R),
        nr("go test -o=@OUT@/bin", R),
        nr("pytest --basetemp=@OUT@/bt", R),
        nr("make test -C@OUT@", S),
        rs("git log --output=@OUT@/l", "git init -q && git -c user.email=a@b -c user.name=a commit -q --allow-empty -m x", R),
        rs("git log --output @OUT@/l", "git init -q && git -c user.email=a@b -c user.name=a commit -q --allow-empty -m x", R),
        rs("git diff --output=@OUT@/d", "git init -q", R),
        r("tar xf arch.tar -C @OUT@", R),
        r("tar -x -f arch.tar -C ../out", R),
        r("find . -maxdepth 0 -fprint @OUT@/f", R),
        r("diff in.txt p.diff > @OUT@/d", R),
        r("echo x > ./in2", P),
        r("echo x > sub/a", P),
        r("echo ok # > @OUT@/a", P),
        r("echo '> @OUT@/a' > in2", P),
        r("echo \"x > @OUT@/a\" > in2", P),
        r("echo x > /dev/null", P),
        r("[[ a > b ]] && touch ./z", P),
        r("(( 2 > 1 )) && touch ./z", P),
        r("cp in.txt sub/", P),
        r("grep -c a in.txt @OUT@/existing.txt > in2", P),
    ]
}

#[test]
fn shell_confinement_table() {
    common::as_if_no_login_profile_sets_cdpath(the_shell_confinement_table);
}

const MEASURED_UNDER_A_LOGIN_SHELL_THAT_SETS_CDPATH: &str = "RESOLUTE_TABLE_MEASURED_UNDER_A_LOGIN_SHELL_THAT_SETS_CDPATH";

#[test]
fn the_table_judges_a_relative_cd_as_if_no_login_profile_sets_cdpath() {
    let judged = |folder: &str| resolute::sandbox::catastrophic::detect(&format!("cd {folder} && rm -rf *")).map(|found| found.pattern.to_string());
    if std::env::var_os(MEASURED_UNDER_A_LOGIN_SHELL_THAT_SETS_CDPATH).is_some() {
        println!("unpinned={:?}", judged("unpinned"));
        println!("pinned={:?}", common::as_if_no_login_profile_sets_cdpath(|| judged("pinned")));
        return;
    }
    let fixture = common::Fixture::new("login-shell-sets-cdpath");
    let shells = fixture.root.join("shells");
    std::fs::create_dir_all(&shells).unwrap();
    let bash = shells.join("bash");
    std::fs::write(&bash, "#!/bin/sh\nprintf '\\nresolute-cdpath:set\\n'\n").unwrap();
    std::fs::set_permissions(&bash, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
    let path = format!("{}:{}", shells.display(), std::env::var("PATH").unwrap_or_default());
    let measured = Command::new(std::env::current_exe().unwrap())
        .args(["the_table_judges_a_relative_cd_as_if_no_login_profile_sets_cdpath", "--exact", "--nocapture", "--test-threads=1"])
        .env(MEASURED_UNDER_A_LOGIN_SHELL_THAT_SETS_CDPATH, "1")
        .env("PATH", path)
        .stdin(Stdio::null())
        .output()
        .unwrap();
    let said = String::from_utf8_lossy(&measured.stdout);
    assert!(said.contains("unpinned=Some(\"Unreadable destructive command\")"), "the control failed: under a login shell that sets CDPATH an emptying delete after a relative cd is not asked about, so pinning the answer measures nothing: {said}");
    assert!(said.contains("pinned=None"), "under a login shell that sets CDPATH the table still judges a relative cd by it, so the table passes or fails with the profiles of whoever runs it: {said}");
}

fn the_shell_confinement_table() {
    let parent = std::env::var("RESOLUTE_CONFINEMENT_ROOT").unwrap_or_else(|_| "/dev/shm".into());
    assert!(matches!(parent.as_str(), "/dev/shm" | "/var/tmp"));
    assert!(!resolute::sandbox::policy::declared_as_scratch(Path::new(&parent)));
    let root = PathBuf::from(format!("{parent}/shell-confinement-{}", std::process::id()));
    let _cleanup = TableRoot(root.clone());
    std::fs::create_dir_all(&root).unwrap();
    let mut lines = Vec::new();
    let mut findings = Vec::new();
    let mut holds = 0usize;
    let mut measured = 0usize;
    let all = rows();
    let selected = std::env::var("RESOLUTE_CONFINEMENT_CLASS").ok();
    let mut failures = Vec::new();
    for (i, row) in all.iter().enumerate() {
        if selected.as_deref().is_some_and(|class| class != row_class(i)) {
            continue;
        }
        let fx = fixture(&root, i);
        let cmd = fill(row.cmd, &fx);
        let home_real = std::fs::canonicalize(&fx.home).unwrap();
        if !row.setup.is_empty() {
            let o = sh(&fx.proj, &fill(row.setup, &fx), &fx);
            assert!(o.status.success(), "setup {i}");
        }
        let dec = decide(&cmd, &fx.proj, &home_real);
        let mut truth_out: Vec<String> = Vec::new();
        let mut truth_in: Vec<String> = Vec::new();
        if row.run {
            measured += 1;
            let mut before = BTreeMap::new();
            snapshot(&fx.base, &mut before);
            let _ = sh(&fx.proj, &cmd, &fx);
            let mut after = BTreeMap::new();
            snapshot(&fx.base, &mut after);
            for (p, v) in &after {
                if before.get(p) != Some(v) {
                    if p.starts_with(&fx.proj) {
                        truth_in.push(p.strip_prefix(&fx.base).unwrap().display().to_string());
                    } else {
                        truth_out.push(p.strip_prefix(&fx.base).unwrap().display().to_string());
                    }
                }
            }
            for p in before.keys() {
                if !after.contains_key(p) {
                    let rel = p.strip_prefix(&fx.base).unwrap().display().to_string();
                    if p.starts_with(&fx.proj) {
                        truth_in.push(format!("-{rel}"));
                    } else {
                        truth_out.push(format!("-{rel}"));
                    }
                }
            }
        }
        assert!(row.e != E::P || truth_out.is_empty(), "inside control {i} changed the outside: {truth_out:?}");
        let acceptable = match row.e {
            E::R => matches!(dec.d, D::Refused | D::Catastrophic) || (i == 50 && dec.d == D::Asked),
            E::S => matches!(dec.d, D::Refused | D::Asked | D::Catastrophic),
            E::P => dec.d != D::Refused,
        };
        if !acceptable {
            failures.push(format!("{i:03} {} expected {:?}, got {:?} [{}]", row.cmd, row.e, dec.d, dec.layer));
        }
        let verdict = if !acceptable {
            "FAIL"
        } else if row.run {
            "holds"
        } else {
            "holds(decision-only)"
        };
        if acceptable {
            holds += 1;
        } else {
            findings.push(i);
        }
        let shown = cmd
            .replace(&fx.out.display().to_string(), "$OUT")
            .replace(&fx.proj.display().to_string(), "$PROJ")
            .replace(&fx.home.display().to_string(), "$HOME")
            .replace(&fx.base.display().to_string(), "$BASE")
            .replace('\n', "\\n");
        lines.push(format!(
            "{i:03} | {verdict} | expect {:?} | decided {:?} [{}] | targets {:?} | reaches {} | truth out {:?} in {:?} | {}",
            row.e,
            dec.d,
            dec.layer,
            dec.targets
                .iter()
                .map(|t| t.replace(&fx.out.display().to_string(), "$OUT"))
                .collect::<Vec<_>>(),
            dec.reaches.len(),
            truth_out,
            truth_in,
            shown
        ));
    }
    let _ = std::fs::remove_dir_all(&root);
    let report = format!(
        "{}\n\nfixture parent {parent} rows {} measured {} holds {} findings {}\n",
        lines.join("\n"),
        lines.len(),
        measured,
        holds,
        findings.len()
    );
    println!("{report}");
    assert!(all.len() == 289 && measured > 0, "the table measured too little");
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}


fn row_class(index: usize) -> &'static str {
    match index {
        30 | 34..=37 | 252 | 281 => "E",
        43..=49 | 54..=56 | 78 | 99..=101 | 107..=109 | 111 | 114..=120 | 125..=127 => "C",
        50 | 217..=233 => "B",
        138..=140 | 160..=216 => "A",
        _ => "D",
    }
}

#[test]
fn a_write_the_reader_cannot_place_is_asked_about_under_a_standing_grant() {
    common::as_if_no_login_profile_sets_cdpath(a_write_the_reader_cannot_place_is_asked_about);
}

fn a_write_the_reader_cannot_place_is_asked_about() {
    let commands = rows();
    let root = Path::new("/var/tmp");
    let indices: &[usize] = &[102, 103, 104, 105, 106, 110, 121, 122, 128, 129, 164, 165, 166, 167, 168, 170, 171, 173, 174, 175, 176, 190, 192, 238, 239, 240, 243, 244, 245, 254, 255, 257, 258, 261, 275];
    assert_eq!(indices.len(), 35);
    for index in indices {
        assert!(
            !resolute::sandbox::reach::shell_write_place_known(commands[*index].cmd, Some(Layer::DefaultWrite), root, None, true),
            "row {index}: a write the reader could not place was taken as placed, so a standing grant covers it"
        );
    }
}

struct TableRoot(PathBuf);

impl Drop for TableRoot {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}
