use std::collections::{BTreeMap, BTreeSet};
use std::ffi::CString;
use std::io;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use serde_json::{Value, json};

pub(crate) const QUARANTINE: &str = "resolute-quarantine-";

const PACKED_REFS_ARE_PROVEN_UP_TO: u64 = 16 * 1024 * 1024;

const ASKS_AN_ANSWER: &[&str] = &["worktrees", "modules"];

#[derive(Clone, Copy, PartialEq, Eq)]
enum Ended { Run, BoundRun, Approved, ApprovedShared { all_bound: bool }, Recovered { all_bound: bool } }

impl Ended {
    fn present_top_level_change_is_accepted(self) -> bool {
        matches!(self, Ended::BoundRun | Ended::ApprovedShared { all_bound: true } | Ended::Recovered { all_bound: true })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Identity { dev: u64, ino: u64, kind: u32 }

impl Identity {
    fn of_stat(stat: &libc::stat) -> Self { Identity { dev: stat.st_dev, ino: stat.st_ino, kind: stat.st_mode & libc::S_IFMT } }
    fn identity_record(self) -> Value { json!([self.dev, self.ino, self.kind]) }
    fn identity_from_record(value: &Value) -> Option<Self> {
        let parts = value.as_array()?;
        Some(Identity { dev: parts.first()?.as_u64()?, ino: parts.get(1)?.as_u64()?, kind: u32::try_from(parts.get(2)?.as_u64()?).ok()? })
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Place { root: PathBuf, identity: Identity, names: BTreeMap<String, Option<Identity>>, ancestors: Option<BTreeMap<String, Option<Identity>>> }

const NESTED_NAMES_GIT_REWRITES_IN_PLACE: &[&str] = &["objects/info/commit-graph", "objects/info/commit-graphs"];

fn ancestors_of(name: &str) -> impl Iterator<Item = &str> {
    name.match_indices('/').map(move |(at, _)| &name[..at])
}

fn ancestors_now(held: &OwnedFd, names: &BTreeMap<String, Option<Identity>>) -> io::Result<BTreeMap<String, Option<Identity>>> {
    let mut found = BTreeMap::new();
    for name in names.keys().filter(|name| NESTED_NAMES_GIT_REWRITES_IN_PLACE.contains(&name.as_str())) {
        for ancestor in ancestors_of(name) { if !found.contains_key(ancestor) { found.insert(ancestor.to_owned(), look_up(held, ancestor)?); } }
    }
    Ok(found)
}

fn every_ancestor_is_the_same_folder(name: &str, recorded: Option<&BTreeMap<String, Option<Identity>>>, now: &BTreeMap<String, Option<Identity>>) -> bool {
    let Some(recorded) = recorded else { return false };
    NESTED_NAMES_GIT_REWRITES_IN_PLACE.contains(&name) && ancestors_of(name).all(|ancestor| {
        recorded.get(ancestor).copied().flatten().is_some_and(|before| before.kind == libc::S_IFDIR && now.get(ancestor).copied().flatten() == Some(before))
    })
}

#[derive(Clone, Debug)]
struct Baseline { git_dir: PathBuf, work_tree: PathBuf, places: Vec<Place>, writers: u64, unasked_writers: u64, unasked_arrivals: u64, unbound_writers: u64, unbound_arrivals: u64, bindings_broken: u64, approved_lifted: u64, approved_in_the_foreground: u64, code_settings: Option<Vec<String>>, submodule_urls: Option<Vec<String>>, included: Vec<PathBuf>, settings_stamps: Vec<Option<Stamp>>, head: Option<(String, String)>, held: Option<String> }

impl Baseline {
    fn baseline_record(&self) -> Value {
        json!({
            "git_dir": self.git_dir, "work_tree": self.work_tree, "writers": self.writers, "unasked_writers": self.unasked_writers, "unasked_arrivals": self.unasked_arrivals, "unbound_writers": self.unbound_writers, "unbound_arrivals": self.unbound_arrivals, "bindings_broken": self.bindings_broken, "code_settings": self.code_settings, "submodule_urls": self.submodule_urls, "included": self.included, "settings_stamps": self.settings_stamps.iter().map(|stamp| stamp.map_or(Value::Null, |stamp| json!(stamp))).collect::<Vec<_>>(), "head": self.head, "held": self.held,
            "places": self.places.iter().map(|place| json!({
                "root": place.root, "identity": place.identity.identity_record(),
                "names": place.names.iter().map(|(name, found)| (name.clone(), found.map_or(Value::Null, Identity::identity_record))).collect::<serde_json::Map<_, _>>(),
                "ancestors": place.ancestors.as_ref().map(|ancestors| ancestors.iter().map(|(name, found)| (name.clone(), found.map_or(Value::Null, Identity::identity_record))).collect::<serde_json::Map<_, _>>()),
            })).collect::<Vec<_>>(),
        })
    }

    fn baseline_from_record(value: &Value) -> Option<Self> {
        let path = |key: &str| value.get(key)?.as_str().map(PathBuf::from);
        let places = value.get("places")?.as_array()?.iter().map(|place| {
            let names = place.get("names")?.as_object()?.iter().map(|(name, found)| {
                Some((name.clone(), if found.is_null() { None } else { Some(Identity::identity_from_record(found)?) }))
            }).collect::<Option<BTreeMap<_, _>>>()?;
            let ancestors = place.get("ancestors").and_then(Value::as_object).and_then(|ancestors| ancestors.iter().map(|(name, found)| {
                Some((name.clone(), if found.is_null() { None } else { Some(Identity::identity_from_record(found)?) }))
            }).collect::<Option<BTreeMap<_, _>>>());
            Some(Place { root: PathBuf::from(place.get("root")?.as_str()?), identity: Identity::identity_from_record(place.get("identity")?)?, names, ancestors })
        }).collect::<Option<Vec<_>>>()?;
        Some(Baseline {
            git_dir: path("git_dir")?, work_tree: path("work_tree")?, places,
            writers: value.get("writers")?.as_u64()?, unasked_writers: value.get("unasked_writers")?.as_u64()?, unasked_arrivals: value.get("unasked_arrivals")?.as_u64()?,
            unbound_writers: value.get("unbound_writers")?.as_u64()?, unbound_arrivals: value.get("unbound_arrivals")?.as_u64()?,
            bindings_broken: value.get("bindings_broken")?.as_u64()?, approved_lifted: 0, approved_in_the_foreground: 0,
            code_settings: value.get("code_settings").and_then(Value::as_array).map(|settings| settings.iter().filter_map(|setting| setting.as_str().map(str::to_owned)).collect()),
            submodule_urls: value.get("submodule_urls").and_then(Value::as_array).map(|urls| urls.iter().filter_map(|url| url.as_str().map(str::to_owned)).collect()),
            included: value.get("included").and_then(Value::as_array).map(|files| files.iter().filter_map(|file| file.as_str().map(PathBuf::from)).collect()).unwrap_or_default(),
            settings_stamps: value.get("settings_stamps").and_then(Value::as_array).map(|stamps| stamps.iter().map(|stamp| serde_json::from_value(stamp.clone()).ok()).collect()).unwrap_or_default(),
            head: value.get("head").and_then(Value::as_array).and_then(|pair| Some((pair.first()?.as_str()?.to_owned(), pair.get(1)?.as_str()?.to_owned()))),
            held: value.get("held").and_then(Value::as_str).map(str::to_owned),
        })
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Finding {
    MovedAside { from: PathBuf, to: PathBuf, operation_state: bool },
    Accepted { place: PathBuf },
    Held { place: PathBuf, why: String },
    Reattached { branch: String, commit: String },
    Noted { place: PathBuf, why: String },
    Autostash { kept_in: PathBuf, commit: String },
    NewRepositoryMovedAside { from: PathBuf, to: PathBuf, why: String },
}

#[derive(Debug, Default)]
pub(crate) struct Inspection { pub(crate) findings: Vec<Finding>, pub(crate) approved_beside_unasked: bool }

impl Inspection {
    pub(crate) fn notice(&self) -> Option<String> {
        let lines: Vec<String> = self.findings.iter().filter_map(|finding| match finding {
            Finding::MovedAside { from, to, operation_state: true } => Some(format!(
                "A sandboxed run left Git operation state at {}; it was moved aside to {}, so the repository is mid-rebase or mid-cherry-pick. Read its todo for exec or x lines before restoring it; the operator restores it with: mv -n -- {} {}",
                from.display(), to.display(), crate::cli::shell_quote(&to.display().to_string()), crate::cli::shell_quote(&from.display().to_string()))),
            Finding::MovedAside { from, to, operation_state: false } => Some(format!(
                "A sandboxed run created Git automation at {}; it was moved aside to {} and nothing was deleted. The operator reviews it and, only if it is wanted, restores it with: mv -n -- {} {}",
                from.display(), to.display(), crate::cli::shell_quote(&to.display().to_string()), crate::cli::shell_quote(&from.display().to_string()))),
            Finding::Held { place, why } => Some(format!("Git automation protection held {}: {why}", place.display())),
            Finding::Reattached { branch, commit } => Some(format!("HEAD was put back on branch {branch}, which still points at {commit}; the work tree and the index were not touched. The moved operation may be the operator's own paused rebase: if it is, the operator restores the moved folder with the mv -n above and goes on with git rebase --continue or --abort. Only if it is not wanted does git reset --merge clear what it left in the work tree and the index, and that discards resolutions staged for it.")),
            Finding::Autostash { kept_in, commit } => Some(format!("The moved state in {} holds an autostash, commit {commit}, which may hold uncommitted changes; it was not applied. Nothing in the repository refers to it any more, so git gc removes it once gc.pruneExpire passes (two weeks by default). The operator keeps it with: git stash store -m autostash {commit} and applies it with: git stash apply {commit}", kept_in.display())),
            Finding::Noted { place, why } => Some(format!("Git automation protection noted {}: {why}", place.display())),
            Finding::NewRepositoryMovedAside { from, to, why } => Some(format!(
                "A program this call ran created a Git repository at {} that the operator's own Git, shell prompt or editor would run: {why}. It was moved aside to {} and nothing was deleted. The operator reviews it and, only if it is wanted, restores it with: mv -n -- {} {}",
                from.display(), to.display(), crate::cli::shell_quote(&to.display().to_string()), crate::cli::shell_quote(&from.display().to_string()))),
            Finding::Accepted { .. } => None,
        }).collect();
        let mut lines = lines;
        if self.approved_beside_unasked && !lines.is_empty() {
            lines.insert(0, "This operator-approved run shared the repository with an unasked sandboxed run, so the Git state it created was judged as an unasked run's would be: new automation was moved aside, and anything kept is named below for the operator to check.".to_string());
        }
        (!lines.is_empty()).then(|| lines.join("\n"))
    }
}

pub(crate) struct Registry { dir: PathBuf, open: Mutex<BTreeMap<PathBuf, Baseline>> }

pub(crate) struct Lease { registry: Option<Arc<Registry>>, watch: Option<NewRepositoryWatch>, work_tree: PathBuf, approved: bool, bound_read_only: bool, boundary: Boundary, unasked_arrivals_at_start: u64, unasked_live_at_start: bool, unbound_arrivals_at_start: u64, unbound_live_at_start: bool, bindings_broken_at_start: u64, before_it: Vec<Finding>, finished: bool }

impl Lease {
    pub(crate) fn binds_unasked_work_in(&self, work_tree: &Path) -> bool {
        !self.approved && self.bound_read_only && self.work_tree == work_tree
    }

    pub(crate) fn work_tree_it_binds(&self) -> Option<&Path> {
        (!self.approved && self.bound_read_only).then_some(self.work_tree.as_path())
    }

    pub(crate) fn an_approved_call_lifted_its_view(&self) -> bool {
        !self.approved && self.bound_read_only && self.registry.as_ref().is_some_and(|registry| registry.a_bound_entry_was_replaced_beside_an_approved_lift(&self.work_tree))
    }

    pub(crate) fn finish(mut self) -> Inspection {
        self.finished = true;
        let mut inspection = self.registry.clone().map(|registry| registry.release_lease(&self)).unwrap_or_default();
        inspection.findings.splice(0..0, std::mem::take(&mut self.before_it));
        if let Some(watch) = self.watch.as_mut() { inspection.findings.extend(watch.judge_arrivals_and_log().findings); }
        inspection
    }

    pub(crate) fn look_for_new_repositories(&mut self) -> Option<String> {
        self.watch.as_mut().and_then(|watch| watch.judge_arrivals_and_log().notice())
    }
}

impl Drop for Lease {
    fn drop(&mut self) {
        if !self.finished { self.finished = true; if let Some(registry) = self.registry.clone() { let _ = registry.release_lease(self); } }
    }
}

type Installed = Mutex<Option<Result<Arc<Registry>, String>>>;

static INSTALLED: Installed = Mutex::new(None);

pub(crate) fn install(dir: &Path) -> Result<Vec<Inspection>, String> {
    install_in(&INSTALLED, dir)
}

fn install_in(slot: &Installed, dir: &Path) -> Result<Vec<Inspection>, String> {
    let opened = Registry::at(dir).and_then(|registry| { let recovered = registry.recover()?; Ok((Arc::new(registry), recovered)) })
        .map_err(|error| format!("Git automation protection could not open its records at {} ({error}), so sandboxed runs in Git repositories are refused. The operator restores access to that folder and restarts the daemon.", dir.display()));
    let (installed, recovered) = match opened { Ok((registry, recovered)) => (Ok(registry), Ok(recovered)), Err(why) => (Err(why.clone()), Err(why)) };
    *slot.lock().unwrap_or_else(std::sync::PoisonError::into_inner) = Some(installed);
    recovered
}

#[cfg(test)]
thread_local! { pub(crate) static IN_THIS_TEST: std::cell::RefCell<Option<Arc<Registry>>> = const { std::cell::RefCell::new(None) }; }

pub(crate) fn lease_for(cwd: &Path, approved: bool, bound_read_only: bool) -> Result<Option<Lease>, String> {
    leased_for(cwd, approved, bound_read_only, Boundary::LiftedWhenApproved)
}

pub(crate) fn lease_for_watching(cwd: &Path, approved: bool, bound_read_only: bool, runs_opaque_code: bool) -> Result<Option<Lease>, String> {
    watched(cwd, approved, leased_for(cwd, approved, bound_read_only, Boundary::LiftedWhenApproved)?, runs_opaque_code)
}

pub(crate) fn lease_for_a_foreground_call_watching(cwd: &Path, approved: bool, bound_read_only: bool, runs_opaque_code: bool) -> Result<Option<Lease>, String> {
    watched(cwd, approved, leased_for(cwd, approved, bound_read_only, Boundary::LiftedInTheForeground)?, runs_opaque_code)
}

fn the_tree_a_call_can_plant_in(cwd: &Path) -> PathBuf {
    let tree = super::the_repository_of(cwd).map_or_else(|| cwd.to_path_buf(), |(_, work_tree)| work_tree);
    tree.canonicalize().unwrap_or(tree)
}

pub(crate) fn a_new_repository_cannot_be_looked_for(cwd: &Path) -> Option<String> {
    NewRepositoryWatch::start(&the_tree_a_call_can_plant_in(cwd)).err()
}

fn watched(cwd: &Path, approved: bool, lease: Option<Lease>, runs_opaque_code: bool) -> Result<Option<Lease>, String> {
    if !runs_opaque_code { return Ok(lease); }
    let root = the_tree_a_call_can_plant_in(cwd);
    let (watch, not_watched) = match NewRepositoryWatch::start(&root) {
        Ok(mut watch) => {
            let unkept = the_registry_in_use().and_then(|registry| watch.kept_in(&registry.dir).err()).map(|why| Finding::Noted { place: root.clone(), why: format!("the list of Git repositories in this project could not be saved ({why}), so a repository this call creates is not looked for if the daemon stops before the call ends") });
            (Some(watch), unkept)
        }
        Err(why) => (None, Some(Finding::Noted { place: root.clone(), why: format!("{why} A repository this call creates is not looked for; the operator checks the project for a new .git before running Git in it.") })),
    };
    let mut lease = lease.unwrap_or_else(|| Lease { registry: None, watch: None, work_tree: root, approved, bound_read_only: false, boundary: Boundary::Kept, unasked_arrivals_at_start: 0, unasked_live_at_start: false, unbound_arrivals_at_start: 0, unbound_live_at_start: false, bindings_broken_at_start: 0, before_it: Vec::new(), finished: false });
    lease.watch = watch;
    lease.before_it.extend(not_watched);
    Ok(Some(lease))
}

pub(crate) fn lease_for_a_write_that_keeps_git_read_only(cwd: &Path, approved: bool) -> Result<Option<Lease>, String> {
    leased_for(cwd, approved, false, Boundary::Kept)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Boundary { LiftedWhenApproved, LiftedInTheForeground, Kept }

fn leased_for(cwd: &Path, approved: bool, bound_read_only: bool, boundary: Boundary) -> Result<Option<Lease>, String> {
    #[cfg(test)]
    if let Some(registry) = IN_THIS_TEST.with(|held| held.borrow().clone()) { return registry.leased(cwd, approved, bound_read_only, boundary); }
    lease_from(&INSTALLED, cwd, approved, bound_read_only, boundary)
}

fn lease_from(slot: &Installed, cwd: &Path, approved: bool, bound_read_only: bool, boundary: Boundary) -> Result<Option<Lease>, String> {
    let installed = slot.lock().unwrap_or_else(std::sync::PoisonError::into_inner).clone();
    match installed {
        Some(Ok(registry)) => match boundary {
            Boundary::LiftedWhenApproved => registry.lease(cwd, approved, bound_read_only),
            Boundary::LiftedInTheForeground => registry.lease_in_the_foreground(cwd, approved, bound_read_only),
            Boundary::Kept => registry.lease_keeping_the_boundary(cwd, approved),
        },
        Some(Err(why)) if super::the_repository_of(cwd).is_some() => Err(why),
        _ => Ok(None),
    }
}

const JOBS_NAMED_IN_A_REFUSAL: usize = 8;

const A_JOB_COMMAND_IS_SHOWN_TO: usize = 120;

fn approved_beside_live_bound_jobs(work_tree: &Path, live: u64) -> String {
    let jobs = crate::tools::process::sandboxed_jobs_bound_in(work_tree);
    let mut named: Vec<String> = jobs.iter().take(JOBS_NAMED_IN_A_REFUSAL).map(|(id, command)| {
        let first_line = command.lines().next().unwrap_or_default();
        let shown: String = first_line.chars().take(A_JOB_COMMAND_IS_SHOWN_TO).collect();
        let cut = shown.len() < command.len();
        format!("{id} (`{shown}{}`)", if cut { "..." } else { "" })
    }).collect();
    if jobs.len() > JOBS_NAMED_IN_A_REFUSAL { named.push(format!("{} more jobs", jobs.len() - JOBS_NAMED_IN_A_REFUSAL)); }
    let unnamed = usize::try_from(live).unwrap_or(usize::MAX).saturating_sub(jobs.len());
    if unnamed > 0 { named.push(format!("{unnamed} sandboxed {} still running", if unnamed == 1 { "call" } else { "calls" })); }
    format!("This approved call was refused before it ran: sandboxed work the operator did not approve is running in the repository at {}, with Git's own files held read-only for it, and an approved call runs without that boundary, so a rewrite of .git/config by it would lift the protection from that work while it runs. Running now: {}. The operator stops them (the Process tool's kill in the session that started each job) or lets them finish, and then approves this call again.", work_tree.display(), named.join(", "))
}

fn git_registry_refusal(work_tree: &Path, file: &Path, why: &str) -> String {
    format!("Git automation protection is holding the repository at {}: {why} The operator reviews the repository's Git metadata and any moved-aside {QUARANTINE}* folder inside it, moves or removes every held entry that is not wanted, and only then deletes {} so that the next call records the repository afresh.", work_tree.display(), file.display())
}

impl Registry {
    pub(crate) fn at(dir: &Path) -> io::Result<Self> {
        std::os::unix::fs::DirBuilderExt::mode(std::fs::DirBuilder::new().recursive(true), 0o700).create(dir)?;
        crate::storage::perms::tighten_directory(dir)?;
        Ok(Registry { dir: dir.to_path_buf(), open: Mutex::new(BTreeMap::new()) })
    }

    fn file_for(&self, work_tree: &Path) -> PathBuf {
        use sha2::Digest;
        let digest = sha2::Sha256::digest(work_tree.as_os_str().as_bytes());
        self.dir.join(format!("{}.json", digest.iter().take(16).map(|byte| format!("{byte:02x}")).collect::<String>()))
    }

    fn persist(&self, baseline: &Baseline) -> io::Result<()> {
        let bytes = serde_json::to_vec(&baseline.baseline_record()).map_err(io::Error::other)?;
        crate::storage::atomic::write_replace(&self.file_for(&baseline.work_tree), &bytes, Default::default(), crate::storage::perms::Class::Private)
    }

    fn load_recorded_baseline(&self, work_tree: &Path) -> io::Result<Option<Baseline>> {
        let file = self.file_for(work_tree);
        match crate::storage::atomic::read_regular_text(&file) {
            Ok(text) => serde_json::from_str::<Value>(&text).ok().as_ref().and_then(Baseline::baseline_from_record).filter(|baseline| baseline.work_tree == work_tree).map(Some)
                .ok_or_else(|| io::Error::other(git_registry_refusal(work_tree, &file, "its recorded baseline could not be read."))),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(error) => Err(io::Error::new(error.kind(), git_registry_refusal(work_tree, &file, &format!("its recorded baseline could not be read ({error})."))))
        }
    }

    fn recover(&self) -> io::Result<Vec<Inspection>> {
        let mut recovered = Vec::new();
        for entry in std::fs::read_dir(&self.dir)? {
            let path = entry?.path();
            if path.extension().is_none_or(|extension| extension != "json") { continue; }
            if path.file_name().is_some_and(|name| name.as_bytes().starts_with(NEW_REPOSITORY_CENSUS.as_bytes())) {
                recovered.push(NewRepositoryWatch::recover_from(&path));
                continue;
            }
            let Some(mut baseline) = crate::storage::atomic::read_regular_text(&path).ok().and_then(|text| serde_json::from_str::<Value>(&text).ok()).as_ref().and_then(Baseline::baseline_from_record) else {
                if let Some(layout) = crate::storage::Layout::held_by_this_process() {
                    crate::daemon::log::fault(&layout, &format!("Git automation protection could not read its record {}, so that repository is refused until the operator reviews its Git metadata and deletes the record.", path.display()));
                }
                continue;
            };
            if baseline.writers == 0 { continue; }
            let ended = if baseline.unasked_writers == 0 { Ended::Approved } else { Ended::Recovered { all_bound: baseline.unbound_writers == 0 } };
            let inspection = inspect_against_baseline(&mut baseline, ended, false);
            baseline.writers = 0;
            baseline.unasked_writers = 0;
            baseline.unbound_writers = 0;
            self.persist(&baseline)?;
            recovered.push(inspection);
        }
        Ok(recovered)
    }

    pub(crate) fn lease(self: &Arc<Self>, cwd: &Path, approved: bool, bound_read_only: bool) -> Result<Option<Lease>, String> {
        self.leased(cwd, approved, bound_read_only, Boundary::LiftedWhenApproved)
    }

    pub(crate) fn lease_in_the_foreground(self: &Arc<Self>, cwd: &Path, approved: bool, bound_read_only: bool) -> Result<Option<Lease>, String> {
        self.leased(cwd, approved, bound_read_only, Boundary::LiftedInTheForeground)
    }

    fn lease_keeping_the_boundary(self: &Arc<Self>, cwd: &Path, approved: bool) -> Result<Option<Lease>, String> {
        self.leased(cwd, approved, false, Boundary::Kept)
    }

    fn leased(self: &Arc<Self>, cwd: &Path, approved: bool, bound_read_only: bool, boundary: Boundary) -> Result<Option<Lease>, String> {
        let Some((git_dir, work_tree)) = super::the_repository_of(cwd) else { return Ok(None) };
        let (Ok(git_dir), Ok(work_tree)) = (git_dir.canonicalize(), work_tree.canonicalize()) else { return Ok(None) };
        let file = self.file_for(&work_tree);
        let mut open = self.open.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        if !open.contains_key(&work_tree) && let Some(baseline) = self.load_recorded_baseline(&work_tree).map_err(|error| error.to_string())? {
            open.insert(work_tree.clone(), baseline);
        }
        let baseline = match open.get_mut(&work_tree) {
            Some(baseline) => baseline,
            None => {
                let taken = take(&git_dir, &work_tree).map_err(|error| metadata_unrecorded(&work_tree, &file, &error))?;
                open.entry(work_tree.clone()).or_insert(taken)
            }
        };
        if let Some(why) = &baseline.held { return Err(git_registry_refusal(&work_tree, &file, why)); }
        let live_bound_unasked = baseline.unasked_writers.saturating_sub(baseline.unbound_writers);
        if approved && boundary != Boundary::Kept && live_bound_unasked > 0 {
            drop(open);
            return Err(approved_beside_live_bound_jobs(&work_tree, live_bound_unasked));
        }
        if !approved && bound_read_only && baseline.approved_in_the_foreground > 0 {
            return Err(format!("This sandboxed call was refused before it ran: an operator-approved call is running in the repository at {} without Git's read-only boundary, so a rewrite of .git/config by it would lift the protection from this call. Start it again after the approved call ends.", work_tree.display()));
        }
        let mut before_approval = Inspection::default();
        if baseline.writers == 0 {
            *baseline = take(&git_dir, &work_tree).map_err(|error| metadata_unrecorded(&work_tree, &file, &error))?;
        } else if approved && baseline.unasked_writers > 0 {
            before_approval = inspect_against_baseline(baseline, if baseline.unbound_writers == 0 { Ended::BoundRun } else { Ended::Run }, false);
            if let Some(why) = &baseline.held { let why = why.clone(); let _ = self.persist(baseline); return Err(git_registry_refusal(&work_tree, &file, &why)); }
        }
        let lifted = approved && boundary != Boundary::Kept;
        let in_the_foreground = lifted && boundary == Boundary::LiftedInTheForeground;
        baseline.writers += 1;
        if !approved { baseline.unasked_writers += 1; baseline.unasked_arrivals += 1; }
        if !approved && !bound_read_only { baseline.unbound_writers += 1; baseline.unbound_arrivals += 1; }
        if lifted { baseline.approved_lifted += 1; }
        if in_the_foreground { baseline.approved_in_the_foreground += 1; }
        if let Err(error) = self.persist(baseline) {
            baseline.writers -= 1;
            if !approved { baseline.unasked_writers -= 1; }
            if !approved && !bound_read_only { baseline.unbound_writers -= 1; }
            if lifted { baseline.approved_lifted -= 1; }
            if in_the_foreground { baseline.approved_in_the_foreground -= 1; }
            return Err(git_registry_refusal(&work_tree, &file, &format!("its baseline could not be saved before the run ({error}).")));
        }
        if let Some(notice) = before_approval.notice() && let Some(layout) = crate::storage::Layout::held_by_this_process() { crate::daemon::log::note(&layout, &notice); }
        let (unasked_arrivals_at_start, unasked_live_at_start) = (baseline.unasked_arrivals, baseline.unasked_writers > 0);
        let (unbound_arrivals_at_start, unbound_live_at_start) = (baseline.unbound_arrivals, baseline.unbound_writers > 0);
        let bindings_broken_at_start = baseline.bindings_broken;
        Ok(Some(Lease { registry: Some(Arc::clone(self)), watch: None, work_tree, approved, bound_read_only, boundary, unasked_arrivals_at_start, unasked_live_at_start, unbound_arrivals_at_start, unbound_live_at_start, bindings_broken_at_start, before_it: before_approval.findings, finished: false }))
    }

    fn a_bound_entry_was_replaced_beside_an_approved_lift(&self, work_tree: &Path) -> bool {
        let mut open = self.open.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        let Some(baseline) = open.get_mut(work_tree) else { return false };
        let live_bound_writers = baseline.unasked_writers.saturating_sub(baseline.unbound_writers);
        if baseline.approved_lifted == 0 || live_bound_writers == 0 { return false; }
        let replaced = baseline.places.iter().any(|place| {
            let Ok(held) = hold_directory(&place.root) else { return true };
            let config_first = place.names.iter().filter(|(name, _)| FILES_WHOSE_SETTINGS_ARE_CHECKED.contains(&name.as_str()))
                .chain(place.names.iter().filter(|(name, _)| !FILES_WHOSE_SETTINGS_ARE_CHECKED.contains(&name.as_str())));
            config_first.filter_map(|(name, recorded)| recorded.as_ref().map(|recorded| (name, *recorded))).any(|(name, recorded)| look_up(&held, name).ok() != Some(Some(recorded)))
        });
        if replaced {
            baseline.bindings_broken += 1;
            baseline.unbound_writers += live_bound_writers;
            baseline.unbound_arrivals += 1;
            let _ = self.persist(baseline);
        }
        replaced
    }

    fn release_lease(&self, lease: &Lease) -> Inspection {
        let mut open = self.open.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        let Some(baseline) = open.get_mut(&lease.work_tree) else { return Inspection::default() };
        let work_tree = lease.work_tree.as_path();
        let beside_unasked = lease.approved && (lease.unasked_live_at_start || baseline.unasked_arrivals != lease.unasked_arrivals_at_start);
        let beside_unbound = lease.unbound_live_at_start || baseline.unbound_arrivals != lease.unbound_arrivals_at_start;
        let binding_broken = baseline.bindings_broken != lease.bindings_broken_at_start;
        let ended = if !lease.approved { if lease.bound_read_only && !binding_broken { Ended::BoundRun } else { Ended::Run } } else if beside_unasked { Ended::ApprovedShared { all_bound: !beside_unbound } } else { Ended::Approved };
        let mut inspection = inspect_against_baseline(baseline, ended, !lease.approved && binding_broken);
        inspection.approved_beside_unasked = beside_unasked;
        if let Some(notice) = inspection.notice() && let Some(layout) = crate::storage::Layout::held_by_this_process() { crate::daemon::log::note(&layout, &notice); }
        baseline.writers = baseline.writers.saturating_sub(1);
        if !lease.approved { baseline.unasked_writers = baseline.unasked_writers.saturating_sub(1); }
        if !lease.approved && (!lease.bound_read_only || baseline.bindings_broken != lease.bindings_broken_at_start) { baseline.unbound_writers = baseline.unbound_writers.saturating_sub(1); }
        if lease.approved && lease.boundary != Boundary::Kept { baseline.approved_lifted = baseline.approved_lifted.saturating_sub(1); }
        if lease.approved && lease.boundary == Boundary::LiftedInTheForeground { baseline.approved_in_the_foreground = baseline.approved_in_the_foreground.saturating_sub(1); }
        if let Err(error) = self.persist(baseline) {
            let why = format!("its baseline could not be saved after the run ({error}).");
            baseline.held = Some(why.clone());
            let mut inspection = inspection;
            inspection.findings.push(Finding::Held { place: work_tree.to_path_buf(), why });
            return inspection;
        }
        inspection
    }
}

fn protected_names() -> impl Iterator<Item = &'static str> {
    super::git_automation_names()
}

fn places_of(git_dir: &Path, work_tree: &Path) -> Vec<(PathBuf, Vec<&'static str>)> {
    let mut places = vec![(git_dir.to_path_buf(), protected_names().collect::<Vec<_>>())];
    if let Some(common) = super::git_pointer(&git_dir.join("commondir")).and_then(|common| git_dir.join(common.trim()).canonicalize().ok())
        && common != git_dir { places.push((common, protected_names().collect())); }
    places.push((work_tree.to_path_buf(), super::WORK_TREE_FILES_GIT_TOOLS_ACT_ON.to_vec()));
    places
}

fn take(git_dir: &Path, work_tree: &Path) -> io::Result<Baseline> {
    let mut places = Vec::new();
    for (root, names) in places_of(git_dir, work_tree) {
        let held = hold_directory(&root)?;
        let identity = Identity::of_stat(&stat_of(&held)?);
        let mut found = BTreeMap::new();
        for name in names { found.insert(name.to_owned(), look_up(&held, name)?); }
        let ancestors = Some(ancestors_now(&held, &found)?);
        places.push(Place { root, identity, names: found, ancestors });
    }
    let head = branch_and_commit_of_head(git_dir);
    let read = settings_of(git_dir, work_tree);
    let included = read.as_ref().map(|(_, files)| files.clone()).unwrap_or_default();
    let settings_stamps = settings_stamps_of(&places, &included);
    Ok(Baseline { git_dir: git_dir.to_path_buf(), work_tree: work_tree.to_path_buf(), places, writers: 0, unasked_writers: 0, unasked_arrivals: 0, unbound_writers: 0, unbound_arrivals: 0, bindings_broken: 0, approved_lifted: 0, approved_in_the_foreground: 0, code_settings: read.map(|(settings, _)| settings), submodule_urls: super::submodule_urls_the_work_tree_names(work_tree), included, settings_stamps, head, held: None })
}

const A_REF_FILE_IS_READ_TO: u64 = 4096;

const FILES_WHOSE_SETTINGS_ARE_CHECKED: &[&str] = &["config", "config.worktree"];

type Stamp = (u64, u64, u64, i64, i64);

fn settings_stamps_of(places: &[Place], included: &[PathBuf]) -> Vec<Option<Stamp>> {
    use std::os::unix::fs::MetadataExt;
    let stamp = |path: PathBuf| std::fs::symlink_metadata(path).ok().map(|found| (found.dev(), found.ino(), found.len(), found.ctime(), found.ctime_nsec()));
    places.iter().flat_map(|place| FILES_WHOSE_SETTINGS_ARE_CHECKED.iter().filter(|name| place.names.contains_key(**name)).map(|name| place.root.join(name)))
        .chain(places.iter().filter(|place| place.names.contains_key("config")).map(|place| place.root.join("HEAD")))
        .chain(included.iter().cloned()).map(stamp).collect()
}

fn settings_of(git_dir: &Path, work_tree: &Path) -> Option<(Vec<String>, Vec<PathBuf>)> {
    super::settings_that_run_code_or_name_a_place(git_dir, work_tree).ok().map(|(settings, files)| (settings.into_iter().collect(), files.into_iter().collect()))
}

struct SettingsJudged { now: Vec<String>, files: Vec<PathBuf>, added: Vec<String>, noted: Vec<String> }

#[derive(PartialEq)]
enum WhereItRoutes<'a> { Remote(&'a str), Submodule(&'a str), Branch(&'a str), PushDefault }

fn where_it_routes(key: &str) -> Option<WhereItRoutes<'_>> {
    if !super::a_config_value_says_where_fetch_and_push_go(key) { return None; }
    if key == "remote.pushdefault" { return Some(WhereItRoutes::PushDefault); }
    let named = |prefix: &str, suffixes: &[&str]| suffixes.iter().find_map(|suffix| key.strip_prefix(prefix)?.strip_suffix(suffix));
    named("remote.", &[".url", ".pushurl"]).map(WhereItRoutes::Remote)
        .or_else(|| named("submodule.", &[".url"]).map(WhereItRoutes::Submodule))
        .or_else(|| named("branch.", &[".remote", ".pushremote"]).map(WhereItRoutes::Branch))
}

fn a_plain_transport_url(url: &str) -> bool {
    if url.is_empty() || url.starts_with('-') || url.contains("::") || url.chars().any(|letter| letter.is_whitespace() || letter.is_control()) { return false; }
    match url.split_once("://") {
        Some((scheme, _)) => matches!(scheme.to_ascii_lowercase().as_str(), "https" | "http" | "ssh" | "git" | "file" | "git+ssh" | "ssh+git"),
        None => true,
    }
}

fn a_git_url_without_its_userinfo(url: &str) -> String {
    match url.split_once("://") {
        Some((scheme, rest)) => {
            let (authority, path) = match rest.split_once('/') {
                Some((authority, path)) => (authority, format!("/{path}")),
                None => (rest, String::new()),
            };
            format!("{scheme}://{}{path}", authority.rsplit_once('@').map_or(authority, |(_, host)| host))
        }
        None => match url.split_once(':') {
            Some((host, path)) if !host.contains('/') => format!("{}:{path}", host.rsplit_once('@').map_or(host, |(_, host)| host)),
            _ => url.to_string(),
        },
    }
}

fn a_routing_value_as_shown(setting: &str) -> String {
    match setting.split_once('=') {
        Some((key, value)) if where_it_routes(key).is_some() => format!("{key}={}", a_git_url_without_its_userinfo(value)),
        _ => setting.to_string(),
    }
}

fn why_a_new_route_is_held(setting: &str, recorded: &[String], submodule_urls: Option<&Vec<String>>) -> Result<Option<String>, String> {
    let Some((key, value)) = setting.split_once('=') else { return Err(a_routing_value_as_shown(setting)) };
    let Some(route) = where_it_routes(key) else { return Err(a_routing_value_as_shown(setting)) };
    let recorded_routes: Vec<(WhereItRoutes, &str)> = recorded.iter().filter_map(|setting| setting.split_once('=')).filter_map(|(key, value)| Some((where_it_routes(key)?, value))).collect();
    if recorded_routes.iter().any(|(recorded, _)| *recorded == route) { return Err(a_routing_value_as_shown(setting)); }
    let a_remote_recorded = |name: &str| recorded_routes.iter().any(|(recorded, _)| *recorded == WhereItRoutes::Remote(name));
    match route {
        WhereItRoutes::Remote(name) if a_plain_transport_url(value) && key.ends_with(".pushurl") => Ok(Some(format!("Git now names a remote `{name}` that pushes to {}, written while an unasked sandboxed run shared the repository; a later push to `{name}` goes there.", a_git_url_without_its_userinfo(value)))),
        WhereItRoutes::Remote(name) if a_plain_transport_url(value) => Ok(Some(format!("Git now names a remote `{name}` at {}, written while an unasked sandboxed run shared the repository; a later fetch or push to `{name}` goes there.", a_git_url_without_its_userinfo(value)))),
        WhereItRoutes::Submodule(name) if submodule_urls.is_some_and(|listed| listed.iter().any(|listed| listed == setting)) => Ok(Some(format!("Git now names a submodule `{name}` at {}, as .gitmodules named it before the run; a later submodule update fetches from there.", a_git_url_without_its_userinfo(value)))),
        WhereItRoutes::Branch(_) | WhereItRoutes::PushDefault if value.bytes().all(|byte| !byte.is_ascii_uppercase()) && a_remote_recorded(value) => Ok(None),
        _ => Err(a_routing_value_as_shown(setting)),
    }
}

fn settings_now_and_added_since(git_dir: &Path, work_tree: &Path, recorded: Option<&Vec<String>>, submodule_urls: Option<&Vec<String>>) -> Result<SettingsJudged, String> {
    let recorded = recorded.ok_or("its settings were not readable when the repository was recorded")?;
    let (now, files) = settings_of(git_dir, work_tree).ok_or("its settings cannot be read now")?;
    let (mut added, mut noted) = (Vec::new(), Vec::new());
    for setting in now.iter().filter(|setting| !recorded.contains(setting)) {
        if where_it_routes(setting.split_once('=').map_or(setting.as_str(), |(key, _)| key)).is_none() { added.push(setting.clone()); continue; }
        match why_a_new_route_is_held(setting, recorded, submodule_urls) {
            Ok(notice) => noted.extend(notice),
            Err(shown) => added.push(shown),
        }
    }
    let mut now = now;
    now.extend(recorded.iter().filter(|setting| setting.split_once('=').is_some_and(|(key, _)| where_it_routes(key).is_some()) && !now.contains(setting)).cloned().collect::<Vec<_>>());
    now.sort();
    Ok(SettingsJudged { now, files, added, noted })
}

fn small_text_beneath(root: &OwnedFd, name: &str) -> Option<String> {
    text_beneath_within(root, name, A_REF_FILE_IS_READ_TO)
}

fn text_beneath_within(root: &OwnedFd, name: &str, at_most: u64) -> Option<String> {
    use std::io::Read;
    let (parent, leaf) = parent_and_leaf(root, name).ok()??;
    let opened = open_beneath(&parent, Path::new(leaf), libc::O_RDONLY | libc::O_NONBLOCK).ok()?;
    if stat_of(&opened).ok()?.st_mode & libc::S_IFMT != libc::S_IFREG { return None; }
    let mut text = String::new();
    std::fs::File::from(opened).take(at_most).read_to_string(&mut text).ok()?;
    Some(text)
}

fn refs_folder_of(git_dir: &Path) -> PathBuf {
    super::git_pointer(&git_dir.join("commondir")).and_then(|common| git_dir.join(common.trim()).canonicalize().ok()).unwrap_or_else(|| git_dir.to_path_buf())
}

fn commit_of_branch(git_dir: &Path, branch: &str) -> Option<String> {
    let refs = hold_directory(&refs_folder_of(git_dir)).ok()?;
    let reference = format!("refs/heads/{branch}");
    let commit = small_text_beneath(&refs, &reference).map(|text| text.trim().to_owned()).or_else(|| {
        text_beneath_within(&refs, "packed-refs", PACKED_REFS_ARE_PROVEN_UP_TO)?.lines().find_map(|line| line.split_once(' ').filter(|(_, named)| *named == reference).map(|(commit, _)| commit.to_owned()))
    })?;
    (!commit.is_empty() && commit.bytes().all(|byte| byte.is_ascii_hexdigit())).then_some(commit)
}

fn branch_and_commit_of_head(git_dir: &Path) -> Option<(String, String)> {
    let git = hold_directory(git_dir).ok()?;
    let branch = small_text_beneath(&git, "HEAD")?.trim().strip_prefix("ref: refs/heads/")?.to_owned();
    if branch.is_empty() || branch.contains("..") || branch.bytes().any(|byte| byte.is_ascii_control()) { return None; }
    let commit = commit_of_branch(git_dir, &branch)?;
    Some((branch, commit))
}

fn put_head_back_on(git_dir: &Path, branch: &str) -> io::Result<()> {
    use std::io::Write;
    let git = hold_directory(git_dir)?;
    let lock = CString::new(crate::storage::lock::lock_name_of("HEAD")).map_err(|_| io::Error::from(io::ErrorKind::InvalidInput))?;
    let head = CString::new("HEAD").map_err(|_| io::Error::from(io::ErrorKind::InvalidInput))?;
    // SAFETY: git is a live descriptor and lock is terminated; O_EXCL fails rather than reuse an entry another git holds.
    let fd = unsafe { libc::openat(git.as_raw_fd(), lock.as_ptr(), libc::O_WRONLY | libc::O_CREAT | libc::O_EXCL | libc::O_NOFOLLOW | libc::O_CLOEXEC, 0o644) };
    if fd < 0 { return Err(io::Error::last_os_error()); }
    // SAFETY: fd was just returned by openat and is owned by nothing else.
    let mut file = std::fs::File::from(unsafe { OwnedFd::from_raw_fd(fd) });
    let written = file.write_all(format!("ref: refs/heads/{branch}\n").as_bytes()).and_then(|()| file.sync_all());
    // SAFETY: both names are terminated and git is a live descriptor; the rename replaces HEAD with the lock, as git itself does.
    if written.is_err() || unsafe { libc::renameat(git.as_raw_fd(), lock.as_ptr(), git.as_raw_fd(), head.as_ptr()) } != 0 {
        let error = written.err().unwrap_or_else(io::Error::last_os_error);
        // SAFETY: as above; the lock this call made is removed.
        unsafe { libc::unlinkat(git.as_raw_fd(), lock.as_ptr(), 0) };
        return Err(error);
    }
    Ok(())
}

fn what_the_moved_state_left(inspection: &mut Inspection, recorded_head: Option<&(String, String)>, git_dir: &Path) {
    let moved_state: Vec<PathBuf> = inspection.findings.iter().filter_map(|finding| match finding { Finding::MovedAside { to, operation_state: true, .. } => Some(to.clone()), _ => None }).collect();
    if moved_state.is_empty() { return; }
    for kept_in in &moved_state {
        if let Ok(folder) = hold_directory(kept_in)
            && let Some(commit) = small_text_beneath(&folder, "autostash").map(|text| text.trim().to_owned()).filter(|commit| !commit.is_empty() && commit.bytes().all(|byte| byte.is_ascii_hexdigit())) {
            inspection.findings.push(Finding::Autostash { kept_in: kept_in.clone(), commit });
        }
    }
    let Some((branch, commit)) = recorded_head else { return };
    let detached = hold_directory(git_dir).ok().and_then(|git| small_text_beneath(&git, "HEAD")).is_some_and(|head| !head.trim_start().starts_with("ref:"));
    if detached && commit_of_branch(git_dir, branch).as_deref() == Some(commit.as_str()) {
        match put_head_back_on(git_dir, branch) {
            Ok(()) => inspection.findings.push(Finding::Reattached { branch: branch.clone(), commit: commit.clone() }),
            Err(error) => inspection.findings.push(Finding::Noted { place: git_dir.join("HEAD"), why: format!("HEAD could not be put back on branch {branch} ({error}); the operator runs: git switch {branch}") }),
        }
    }
}

fn inspect_against_baseline(baseline: &mut Baseline, ended: Ended, check_settings_anyway: bool) -> Inspection {
    let mut inspection = Inspection::default();
    let live_bound_writers = baseline.unasked_writers.saturating_sub(baseline.unbound_writers);
    let mut a_bound_entry_was_rewritten = false;
    let mut a_settings_file_was_judged = false;
    let stamps_before_reading = settings_stamps_of(&baseline.places, &baseline.included);
    let changed_in_place = stamps_before_reading != baseline.settings_stamps;
    let (checked_git_dir, checked_work_tree, recorded_settings, recorded_submodule_urls) = (baseline.git_dir.clone(), baseline.work_tree.clone(), baseline.code_settings.clone(), baseline.submodule_urls.clone());
    let settings_check: std::cell::OnceCell<Result<SettingsJudged, String>> = std::cell::OnceCell::new();
    let added_settings = || settings_check.get_or_init(|| settings_now_and_added_since(&checked_git_dir, &checked_work_tree, recorded_settings.as_ref(), recorded_submodule_urls.as_ref())).as_ref().map(|judged| judged.added.clone()).map_err(String::clone);
    let git_dir = baseline.git_dir.clone();
    let mut finding_folder = None;
    for place in &mut baseline.places {
        let held = match hold_directory(&place.root) {
            Ok(held) if stat_of(&held).is_ok_and(|stat| Identity::of_stat(&stat) == place.identity) => held,
            Ok(_) => { inspection.findings.push(Finding::Held { place: place.root.clone(), why: "the folder was replaced during the run.".into() }); continue; }
            Err(error) => { inspection.findings.push(Finding::Held { place: place.root.clone(), why: format!("the folder could not be opened without following links ({error}).") }); continue; }
        };
        let ancestors_here = ancestors_now(&held, &place.names).ok();
        for (name, recorded) in place.names.clone() {
            let path = place.root.join(&name);
            let now = match look_up(&held, &name) {
                Ok(now) => now,
                Err(error) => { inspection.findings.push(Finding::Held { place: path, why: format!("it could not be looked up without following links ({error}).") }); continue; }
            };
            if now == recorded { continue; }
            let a_settings_file = FILES_WHOSE_SETTINGS_ARE_CHECKED.contains(&name.as_str()) && recorded.is_some_and(|recorded| recorded.kind == libc::S_IFREG) && now.is_some_and(|now| now.kind == libc::S_IFREG);
            if ended != Ended::Approved && a_settings_file {
                a_settings_file_was_judged = true;
                match &added_settings() {
                    Ok(added) if added.is_empty() => {}
                    Ok(added) => { inspection.findings.push(Finding::Held { place: path, why: format!("it was rewritten while an unasked sandboxed run could reach it, and it now holds settings that run code or name a place it did not hold before ({}), so it is kept as it is until the operator decides.", added.join(", ")) }); continue; }
                    Err(why) => { inspection.findings.push(Finding::Held { place: path, why: format!("it was rewritten while an unasked sandboxed run could reach it, and {why}, so it is kept as it is until the operator decides.") }); continue; }
                }
            }
            if ended == Ended::Approved || a_settings_file || recorded.is_some_and(|recorded| recorded.kind != libc::S_IFLNK) && ended.present_top_level_change_is_accepted() && (!name.contains('/') || ancestors_here.as_ref().is_some_and(|now| every_ancestor_is_the_same_folder(&name, place.ancestors.as_ref(), now))) {
                a_bound_entry_was_rewritten |= ended != Ended::Approved;
                place.names.insert(name.clone(), now);
                inspection.findings.push(Finding::Accepted { place: path });
                continue;
            }
            if name == "packed-refs" && now.is_some() && packed_refs_name_no_replacement(&held, &name) {
                place.names.insert(name.clone(), now);
                inspection.findings.push(Finding::Accepted { place: path });
                continue;
            }
            if recorded.is_some() {
                inspection.findings.push(Finding::Held { place: path, why: "it was present before the run and changed while the run could have written it, so it is kept as it is until the operator decides.".into() });
                continue;
            }
            if (ASKS_AN_ANSWER.contains(&name.as_str()) || name == "packed-refs") && matches!(ended, Ended::ApprovedShared { all_bound: true }) {
                place.names.insert(name.clone(), now);
                inspection.findings.push(Finding::Noted { place: path, why: "an operator-approved run created it while an unasked sandboxed run shared the repository, so it was kept but could be that run's; the operator checks it.".into() });
                continue;
            }
            if ASKS_AN_ANSWER.contains(&name.as_str()) || name == "packed-refs" {
                inspection.findings.push(Finding::Held { place: path, why: "a sandboxed run created it, and it is kept as it is until the operator decides.".into() });
                continue;
            }
            if matches!(ended, Ended::Recovered { .. }) {
                inspection.findings.push(Finding::Held { place: path, why: "it appeared while the daemon was not running, after a sandboxed run had started, so it may be the operator's own; it is kept as it is until the operator decides.".into() });
                continue;
            }
            match move_aside(&held, &name, &git_dir, &mut finding_folder) {
                Ok(to) => inspection.findings.push(Finding::MovedAside { from: path.clone(), to, operation_state: super::git_operation_state_name(Path::new(&name)) && name != "shallow" && !name.contains("commit-graph") }),
                Err(error) => inspection.findings.push(Finding::Held { place: path, why: format!("it could not be moved aside ({error}); its bytes are kept where they are.") }),
            }
        }
        if ended == Ended::Approved { place.ancestors = ancestors_here; }
    }
    if (check_settings_anyway || changed_in_place) && ended != Ended::Approved && !a_settings_file_was_judged {
        let config = git_dir.join("config");
        let how = if check_settings_anyway { "the run's read-only view of it may have been lifted by a rewrite from outside" } else { "it, or a file it includes, was changed in place while an unasked sandboxed run could reach it" };
        match &added_settings() {
            Ok(added) if added.is_empty() => {}
            Ok(added) => inspection.findings.push(Finding::Held { place: config, why: format!("{how}, and it now holds settings that run code, name a place or move where Git connects that it did not hold before ({}), so it is kept as it is until the operator decides.", added.join(", ")) }),
            Err(why) => inspection.findings.push(Finding::Held { place: config, why: format!("{how}, and {why}, so it is kept as it is until the operator decides.") }),
        }
    }
    if a_bound_entry_was_rewritten && live_bound_writers > 0 {
        baseline.bindings_broken += 1;
        baseline.unbound_writers += live_bound_writers;
        baseline.unbound_arrivals += 1;
    }
    if !inspection.findings.iter().any(|finding| matches!(finding, Finding::Held { .. })) && let Some(Ok(judged)) = settings_check.get() {
        inspection.findings.extend(judged.noted.iter().map(|why| Finding::Noted { place: git_dir.join("config"), why: why.clone() }));
        baseline.code_settings = Some(judged.now.clone());
        if judged.files == baseline.included { baseline.settings_stamps = stamps_before_reading; } else {
            baseline.included = judged.files.clone();
            baseline.settings_stamps = settings_stamps_of(&baseline.places, &baseline.included);
        }
    }
    if ended == Ended::Approved {
        let read = settings_of(&baseline.git_dir, &baseline.work_tree);
        baseline.included = read.as_ref().map(|(_, files)| files.clone()).unwrap_or_default();
        baseline.settings_stamps = settings_stamps_of(&baseline.places, &baseline.included);
        baseline.code_settings = read.map(|(settings, _)| settings);
        baseline.submodule_urls = super::submodule_urls_the_work_tree_names(&baseline.work_tree);
    }
    if matches!(ended, Ended::Run | Ended::BoundRun | Ended::ApprovedShared { .. }) { what_the_moved_state_left(&mut inspection, baseline.head.as_ref(), &git_dir); }
    if let Some(why) = inspection.findings.iter().find_map(|finding| match finding { Finding::Held { place, why } => Some(format!("{} {why}", place.display())), _ => None }) {
        baseline.held = Some(why);
    }
    inspection
}

fn cstring(path: &Path) -> io::Result<CString> {
    CString::new(path.as_os_str().as_bytes()).map_err(|_| io::Error::from(io::ErrorKind::InvalidInput))
}

fn hold_directory(path: &Path) -> io::Result<OwnedFd> {
    let path = cstring(path)?;
    // SAFETY: the path is a live terminated string; open returns a new descriptor or -1.
    let fd = unsafe { libc::open(path.as_ptr(), libc::O_PATH | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC) };
    if fd < 0 { return Err(io::Error::last_os_error()); }
    // SAFETY: fd was just returned by open and is owned by nothing else.
    Ok(unsafe { OwnedFd::from_raw_fd(fd) })
}

fn stat_of(fd: &impl AsRawFd) -> io::Result<libc::stat> {
    // SAFETY: stat is plain data, and fstat writes it in full on success.
    let mut stat: libc::stat = unsafe { std::mem::zeroed() };
    // SAFETY: fd is a live descriptor and stat is a valid out pointer.
    if unsafe { libc::fstat(fd.as_raw_fd(), &mut stat) } != 0 { return Err(io::Error::last_os_error()); }
    Ok(stat)
}

#[cfg(test)]
thread_local! { static OPENAT2_IS_MISSING: std::cell::Cell<bool> = const { std::cell::Cell::new(false) }; }

const OPENAT2_IS_MISSING_HERE: &str = "this kernel has no openat2, which Git automation protection needs to read a repository's metadata without following links into it (Linux 5.6 and newer have it), so sandboxed and approved runs in Git repositories are refused on this machine. The operator upgrades the kernel to Linux 5.6 or newer; runs outside a Git repository are not affected.";

fn what_openat2_said(error: io::Error) -> io::Error {
    if error.raw_os_error() == Some(libc::ENOSYS) { io::Error::new(io::ErrorKind::Unsupported, OPENAT2_IS_MISSING_HERE) } else { error }
}

fn metadata_unrecorded(work_tree: &Path, file: &Path, error: &io::Error) -> String {
    match error.kind() {
        io::ErrorKind::Unsupported => format!("Git automation protection cannot record the repository at {}: {error}", work_tree.display()),
        _ => git_registry_refusal(work_tree, file, &format!("its Git metadata could not be recorded ({error}).")),
    }
}

fn open_beneath(root: &OwnedFd, name: &Path, flags: libc::c_int) -> io::Result<OwnedFd> {
    let name = cstring(name)?;
    // SAFETY: open_how is plain data and zero is a valid starting value.
    let mut how: libc::open_how = unsafe { std::mem::zeroed() };
    how.flags = (flags | libc::O_CLOEXEC | libc::O_NOFOLLOW) as u64;
    how.resolve = libc::RESOLVE_BENEATH | libc::RESOLVE_NO_SYMLINKS;
    #[cfg(test)]
    if OPENAT2_IS_MISSING.with(std::cell::Cell::get) { return Err(what_openat2_said(io::Error::from_raw_os_error(libc::ENOSYS))); }
    // SAFETY: root is a live descriptor, name is terminated, and how is sized as the kernel expects.
    let fd = unsafe { libc::syscall(libc::SYS_openat2, root.as_raw_fd(), name.as_ptr(), &how, std::mem::size_of::<libc::open_how>()) };
    if fd < 0 { return Err(what_openat2_said(io::Error::last_os_error())); }
    // SAFETY: fd was just returned by openat2 and is owned by nothing else.
    Ok(unsafe { OwnedFd::from_raw_fd(fd as libc::c_int) })
}

fn open_through_links(root: &OwnedFd, name: &Path) -> io::Result<OwnedFd> {
    let name = cstring(name)?;
    // SAFETY: root is a live descriptor and name is terminated; openat returns a new descriptor or -1.
    let fd = unsafe { libc::openat(root.as_raw_fd(), name.as_ptr(), libc::O_PATH | libc::O_DIRECTORY | libc::O_CLOEXEC) };
    if fd < 0 { return Err(io::Error::last_os_error()); }
    // SAFETY: fd was just returned by openat and is owned by nothing else.
    Ok(unsafe { OwnedFd::from_raw_fd(fd) })
}

fn parent_and_leaf<'a>(root: &OwnedFd, name: &'a str) -> io::Result<Option<(OwnedFd, &'a str)>> {
    match name.rsplit_once('/') {
        None => Ok(Some((root.try_clone()?, name))),
        Some((parent, leaf)) => match open_beneath(root, Path::new(parent), libc::O_PATH | libc::O_DIRECTORY) {
            Ok(parent) => Ok(Some((parent, leaf))),
            Err(error) if error.raw_os_error() == Some(libc::ENOENT) => Ok(None),
            Err(error) if matches!(error.raw_os_error(), Some(libc::ELOOP) | Some(libc::ENOTDIR)) => match open_through_links(root, Path::new(parent)) {
                Ok(parent) => Ok(Some((parent, leaf))),
                Err(error) if matches!(error.raw_os_error(), Some(libc::ENOENT) | Some(libc::ENOTDIR)) => Ok(None),
                Err(error) => Err(error),
            },
            Err(error) => Err(error),
        },
    }
}

fn look_up(root: &OwnedFd, name: &str) -> io::Result<Option<Identity>> {
    let Some((parent, leaf)) = parent_and_leaf(root, name)? else { return Ok(None) };
    let leaf = CString::new(leaf).map_err(|_| io::Error::from(io::ErrorKind::InvalidInput))?;
    // SAFETY: stat is plain data, and fstatat writes it in full on success.
    let mut stat: libc::stat = unsafe { std::mem::zeroed() };
    // SAFETY: parent is a live descriptor, leaf is terminated and stat is a valid out pointer.
    if unsafe { libc::fstatat(parent.as_raw_fd(), leaf.as_ptr(), &mut stat, libc::AT_SYMLINK_NOFOLLOW) } != 0 {
        let error = io::Error::last_os_error();
        return if error.raw_os_error() == Some(libc::ENOENT) { Ok(None) } else { Err(error) };
    }
    Ok(Some(Identity::of_stat(&stat)))
}

fn packed_refs_name_no_replacement(root: &OwnedFd, name: &str) -> bool {
    use std::io::Read;
    let Ok(opened) = open_beneath(root, Path::new(name), libc::O_RDONLY | libc::O_NONBLOCK) else { return false };
    let Ok(before) = stat_of(&opened) else { return false };
    if before.st_mode & libc::S_IFMT != libc::S_IFREG || before.st_size < 0 || before.st_size as u64 > PACKED_REFS_ARE_PROVEN_UP_TO { return false; }
    let mut bytes = Vec::new();
    let file = std::fs::File::from(opened);
    if (&file).take(PACKED_REFS_ARE_PROVEN_UP_TO + 1).read_to_end(&mut bytes).is_err() || bytes.len() as u64 != before.st_size as u64 { return false; }
    let Ok(after) = stat_of(&file) else { return false };
    if after.st_size != before.st_size || after.st_mtime != before.st_mtime || after.st_mtime_nsec != before.st_mtime_nsec || after.st_ino != before.st_ino { return false; }
    let Ok(text) = std::str::from_utf8(&bytes) else { return false };
    text.lines().all(|line| {
        if line.starts_with('#') || line.starts_with('^') { return true; }
        line.split_once(' ').is_some_and(|(object, reference)| !object.is_empty() && object.bytes().all(|byte| byte.is_ascii_hexdigit()) && reference.starts_with("refs/") && !reference.starts_with("refs/replace/"))
    })
}

fn with_write_on<T>(folder: &OwnedFd, mut act: impl FnMut() -> io::Result<T>) -> io::Result<T> {
    match act() {
        Err(error) if matches!(error.raw_os_error(), Some(libc::EACCES) | Some(libc::EPERM)) => {
            let mode = stat_of(folder)?.st_mode & 0o7777;
            let held = cstring(Path::new(&format!("/proc/self/fd/{}", folder.as_raw_fd())))?;
            // SAFETY: held names this process's own descriptor of the folder, so chmod reaches that folder and nothing a link could name.
            if unsafe { libc::chmod(held.as_ptr(), mode | 0o700) } != 0 { return Err(error); }
            let done = act();
            // SAFETY: as above; the folder gets back the mode it had.
            let restored = unsafe { libc::chmod(held.as_ptr(), mode) } == 0;
            if !restored && let Some(layout) = crate::storage::Layout::held_by_this_process() {
                crate::daemon::log::note(&layout, &format!("Git automation protection opened a folder's mode for one move and could not put back its mode {mode:o}; the operator sets it back with chmod {mode:o} on {}.", std::fs::read_link(format!("/proc/self/fd/{}", folder.as_raw_fd())).unwrap_or_default().display()));
            }
            done
        }
        done => done,
    }
}

fn finding_folder(git_dir: &Path) -> io::Result<(OwnedFd, PathBuf)> {
    let git = hold_directory(git_dir)?;
    let finding = format!("{QUARANTINE}{}-{}", std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|since| since.as_nanos()).unwrap_or_default(), std::process::id());
    let finding_name = CString::new(finding.clone()).map_err(|_| io::Error::from(io::ErrorKind::InvalidInput))?;
    // SAFETY: git is a live descriptor and finding_name is terminated; mkdirat fails rather than reuse an entry.
    with_write_on(&git, || if unsafe { libc::mkdirat(git.as_raw_fd(), finding_name.as_ptr(), 0o700) } != 0 { Err(io::Error::last_os_error()) } else { Ok(()) })?;
    let folder = open_beneath(&git, Path::new(&finding), libc::O_PATH | libc::O_DIRECTORY)?;
    let folder_stat = stat_of(&folder)?;
    // SAFETY: geteuid takes no arguments and returns the effective user id.
    if folder_stat.st_uid != unsafe { libc::geteuid() } || folder_stat.st_mode & 0o077 != 0 {
        return Err(io::Error::other(format!("{} is not a private folder of the operator's", git_dir.join(&finding).display())));
    }
    Ok((folder, git_dir.join(finding)))
}

fn move_aside(held: &OwnedFd, name: &str, git_dir: &Path, opened: &mut Option<(OwnedFd, PathBuf)>) -> io::Result<PathBuf> {
    if opened.is_none() { *opened = Some(finding_folder(git_dir)?); }
    let Some((finding_folder, finding_path)) = opened.as_ref() else { return Err(io::Error::from(io::ErrorKind::NotFound)) };
    let (parent, leaf) = parent_and_leaf(held, name)?.ok_or_else(|| io::Error::from(io::ErrorKind::NotFound))?;
    let before = look_up(held, name)?.ok_or_else(|| io::Error::from(io::ErrorKind::NotFound))?;
    let moved_name = name.replace('/', "%");
    let from = CString::new(leaf).map_err(|_| io::Error::from(io::ErrorKind::InvalidInput))?;
    let to = CString::new(moved_name.clone()).map_err(|_| io::Error::from(io::ErrorKind::InvalidInput))?;
    let entry = if before.kind == libc::S_IFDIR { Some(open_beneath(&parent, Path::new(leaf), libc::O_PATH | libc::O_DIRECTORY)?) } else { None };
    let rename = || -> io::Result<()> {
        // SAFETY: both descriptors are live, both names are terminated, and RENAME_NOREPLACE never replaces an entry.
        if unsafe { libc::syscall(libc::SYS_renameat2, parent.as_raw_fd(), from.as_ptr(), finding_folder.as_raw_fd(), to.as_ptr(), libc::RENAME_NOREPLACE) } != 0 { Err(io::Error::last_os_error()) } else { Ok(()) }
    };
    with_write_on(&parent, || match &entry { Some(entry) => with_write_on(entry, &rename), None => rename() })?;
    if look_up(held, name)?.is_some() { return Err(io::Error::other("a new entry took its place while it was being moved aside")); }
    if look_up(finding_folder, &moved_name)? != Some(before) { return Err(io::Error::other("the moved entry is not the one that was inspected")); }
    Ok(finding_path.join(moved_name))
}

const NEW_REPOSITORY_FOLDERS_LOOKED_AT: usize = 200_000;

const A_GLOBAL_GIT_CONFIG_IS_READ_TO: u64 = 1 << 20;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
struct FolderSeen { dev: u64, ino: u64, changed: (i64, i64), size: u64 }

fn seen_as(meta: &std::fs::Metadata) -> FolderSeen {
    use std::os::unix::fs::MetadataExt;
    FolderSeen { dev: meta.dev(), ino: meta.ino(), changed: (meta.mtime(), meta.mtime_nsec()), size: meta.size() }
}

fn a_git_directory(folder: &Path) -> bool {
    let is = |name: &str, folder_wanted: bool| std::fs::symlink_metadata(folder.join(name)).is_ok_and(|meta| if folder_wanted { meta.is_dir() } else { meta.is_file() });
    is("HEAD", false) && (is("commondir", false) || is("objects", true) && is("refs", true))
}

fn folder_and_names(folder: &Path) -> io::Result<(crate::storage::listing::HeldFolder, Vec<io::Result<std::ffi::OsString>>)> {
    let held = crate::storage::listing::HeldFolder::opened_at_without_following(folder)?;
    let names = held.names_listed()?;
    Ok((held, names))
}

fn the_operators_global_git_configs() -> Vec<PathBuf> {
    let home = crate::sandbox::protected::operator_home();
    let mut files: Vec<PathBuf> = home.iter().flat_map(|home| [home.join(".gitconfig"), home.join(".config/git/config")]).collect();
    if let Some(configured) = std::env::var_os("XDG_CONFIG_HOME").filter(|value| !value.is_empty()) { files.push(PathBuf::from(configured).join("git/config")); }
    files.sort();
    files.dedup();
    files
}

fn code_running_settings_in(text: &str, with_where_fetch_and_push_go: bool) -> BTreeSet<String> {
    let mut section = String::new();
    let mut found = BTreeSet::new();
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with(['#', ';']) { continue; }
        let line = match line.strip_prefix('[').and_then(|rest| rest.split_once(']')) {
            Some((header, rest)) => {
                section = match header.trim().split_once(char::is_whitespace) {
                    Some((name, sub)) => format!("{}.{}", name.to_ascii_lowercase(), sub.trim().trim_matches('"')),
                    None => header.trim().to_ascii_lowercase(),
                };
                rest.trim()
            }
            None => line,
        };
        if line.is_empty() || section.is_empty() { continue; }
        let (name, value) = line.split_once('=').map_or((line, ""), |(name, value)| (name.trim(), value.trim()));
        let key = format!("{section}.{}", name.to_ascii_lowercase());
        if super::a_config_value_names_a_place(&key).is_some() || super::a_config_value_redirects_where_git_connects(&key) || with_where_fetch_and_push_go && super::a_config_value_says_where_fetch_and_push_go(&key) {
            found.insert(format!("{key}={value}"));
        }
    }
    found
}

fn global_config_as_kept(file: &Path) -> (Option<FolderSeen>, Option<String>) {
    let seen = std::fs::symlink_metadata(file).ok().map(|meta| seen_as(&meta));
    let text = seen.filter(|seen| seen.size <= A_GLOBAL_GIT_CONFIG_IS_READ_TO).and_then(|_| crate::storage::atomic::read_record_text(file).ok());
    (seen, text)
}

const NEW_REPOSITORY_CENSUS: &str = "new-repository-census-";

pub(crate) struct NewRepositoryWatch {
    record: Option<PathBuf>,
    root: PathBuf,
    folders_looked_at: usize,
    folders: BTreeMap<PathBuf, FolderSeen>,
    markers: BTreeSet<PathBuf>,
    ancestors: BTreeMap<PathBuf, bool>,
    global: Vec<(PathBuf, Option<FolderSeen>, Option<String>)>,
}

impl Drop for NewRepositoryWatch {
    fn drop(&mut self) {
        if let Some(record) = self.record.take() { let _ = std::fs::remove_file(record); }
    }
}

fn the_registry_in_use() -> Option<Arc<Registry>> {
    #[cfg(test)]
    if let Some(registry) = IN_THIS_TEST.with(|held| held.borrow().clone()) { return Some(registry); }
    match INSTALLED.lock().unwrap_or_else(std::sync::PoisonError::into_inner).clone() {
        Some(Ok(registry)) => Some(registry),
        _ => None,
    }
}

fn more_folders_than_are_looked_at(root: &Path, most: usize) -> String {
    format!("The project at {} holds more than {most} folders, so Resolute cannot look for a Git repository a program creates in it.", root.display())
}

impl NewRepositoryWatch {
    pub(crate) fn start(root: &Path) -> Result<Self, String> {
        Self::start_with(root, the_operators_global_git_configs())
    }

    fn start_with(root: &Path, global_configs: Vec<PathBuf>) -> Result<Self, String> {
        Self::start_within(root, global_configs, NEW_REPOSITORY_FOLDERS_LOOKED_AT)
    }

    fn start_within(root: &Path, global_configs: Vec<PathBuf>, folders_looked_at: usize) -> Result<Self, String> {
        let mut watch = NewRepositoryWatch { record: None, root: root.to_path_buf(), folders_looked_at, folders: BTreeMap::new(), markers: BTreeSet::new(), ancestors: BTreeMap::new(), global: Vec::new() };
        let found = watch.look_below(root)?;
        watch.markers.extend(found);
        for ancestor in root.ancestors().skip(1) {
            watch.ancestors.insert(ancestor.join(".git"), std::fs::symlink_metadata(ancestor.join(".git")).is_ok());
        }
        watch.global = global_configs.into_iter().map(|file| { let (seen, text) = global_config_as_kept(&file); (file, seen, text) }).collect();
        Ok(watch)
    }

    fn look_below(&mut self, top: &Path) -> Result<Vec<PathBuf>, String> {
        let mut found = Vec::new();
        let mut waiting = vec![top.to_path_buf()];
        while let Some(folder) = waiting.pop() {
            let Ok(meta) = std::fs::symlink_metadata(&folder) else { continue };
            if !meta.is_dir() { continue; }
            if self.folders.len() >= self.folders_looked_at { return Err(more_folders_than_are_looked_at(&self.root, self.folders_looked_at)); }
            self.folders.insert(folder.clone(), seen_as(&meta));
            let Ok((held, names)) = folder_and_names(&folder) else { continue };
            for name in names.into_iter().filter_map(Result::ok) {
                let path = folder.join(&name);
                if name == ".git" { found.push(path); continue; }
                if !held.kind_of_entry(&name).is_ok_and(|kind| kind.is_dir()) { continue; }
                if a_git_directory(&path) { found.push(path); continue; }
                waiting.push(path);
            }
        }
        Ok(found)
    }

    fn arrivals(&mut self) -> Result<Vec<PathBuf>, String> {
        let mut arrived = Vec::new();
        let known: Vec<(PathBuf, FolderSeen)> = self.folders.iter().map(|(folder, seen)| (folder.clone(), *seen)).collect();
        for (folder, seen) in known {
            let meta = match std::fs::symlink_metadata(&folder) {
                Ok(meta) if meta.is_dir() => meta,
                _ => { self.folders.remove(&folder); continue; }
            };
            if seen_as(&meta) == seen { continue; }
            self.folders.insert(folder.clone(), seen_as(&meta));
            if folder != self.root && a_git_directory(&folder) && !self.markers.contains(&folder) { arrived.push(folder.clone()); continue; }
            let Ok((held, names)) = folder_and_names(&folder) else { continue };
            for name in names.into_iter().filter_map(Result::ok) {
                let path = folder.join(&name);
                if self.markers.contains(&path) || self.folders.contains_key(&path) { continue; }
                if name == ".git" { arrived.push(path); continue; }
                if !held.kind_of_entry(&name).is_ok_and(|kind| kind.is_dir()) { continue; }
                if a_git_directory(&path) { arrived.push(path); continue; }
                arrived.extend(self.look_below(&path)?);
            }
        }
        for (marker, was_there) in self.ancestors.iter_mut() {
            let there = std::fs::symlink_metadata(marker.as_path()).is_ok();
            if there && !*was_there { arrived.push(marker.clone()); }
            *was_there = there;
        }
        self.markers.extend(arrived.iter().cloned());
        Ok(arrived)
    }

    fn kept_in(&mut self, dir: &Path) -> io::Result<()> {
        let record = self.record.clone().unwrap_or_else(|| dir.join(format!("{NEW_REPOSITORY_CENSUS}{}-{}.json", std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|since| since.as_nanos()).unwrap_or_default(), std::process::id())));
        let kept = json!({
            "root": self.root,
            "markers": self.markers.iter().collect::<Vec<_>>(),
            "ancestors": self.ancestors.iter().map(|(marker, there)| json!([marker, there])).collect::<Vec<_>>(),
        });
        crate::storage::atomic::write_replace(&record, &serde_json::to_vec(&kept).map_err(io::Error::other)?, Default::default(), crate::storage::perms::Class::Private)?;
        self.record = Some(record);
        Ok(())
    }

    fn recover_from(record: &Path) -> Inspection {
        let kept = crate::storage::atomic::read_record_text(record).ok().and_then(|text| serde_json::from_str::<Value>(&text).ok());
        let _judged_once = std::fs::remove_file(record);
        let Some(kept) = kept else {
            return Inspection { findings: vec![Finding::Noted { place: record.to_path_buf(), why: "a call's list of Git repositories could not be read after a restart, so a repository that call created was not looked for; the operator checks the projects it ran in for a new .git before running Git there".into() }], approved_beside_unasked: false };
        };
        let root = kept["root"].as_str().map(PathBuf::from).unwrap_or_default();
        let paths = |key: &str| kept[key].as_array().into_iter().flatten().filter_map(Value::as_str).map(PathBuf::from).collect::<BTreeSet<_>>();
        let ancestors = kept["ancestors"].as_array().into_iter().flatten().filter_map(|pair| Some((PathBuf::from(pair.get(0)?.as_str()?), pair.get(1)?.as_bool()?))).collect();
        let mut watch = NewRepositoryWatch { record: None, root: root.clone(), folders_looked_at: NEW_REPOSITORY_FOLDERS_LOOKED_AT, folders: BTreeMap::new(), markers: paths("markers"), ancestors, global: Vec::new() };
        let mut findings = Vec::new();
        match watch.look_below(&root) {
            Ok(found) => for marker in found.into_iter().filter(|marker| !watch.markers.contains(marker)) { findings.push(judge_a_new_repository(&marker, &root)); },
            Err(why) => findings.push(Finding::Noted { place: root.clone(), why: format!("{why} A repository created by a call that was running when the daemon stopped was not looked for.") }),
        }
        for (marker, was_there) in &watch.ancestors {
            if !was_there && std::fs::symlink_metadata(marker).is_ok() { findings.push(judge_a_new_repository(marker, &root)); }
        }
        Inspection { findings, approved_beside_unasked: false }
    }

    fn judge_arrivals_and_log(&mut self) -> Inspection {
        let inspection = self.judge_arrivals();
        if !inspection.findings.is_empty() && let Some(record) = self.record.clone() && let Some(dir) = record.parent() { let _ = self.kept_in(dir); }
        if let Some(notice) = inspection.notice() && let Some(layout) = crate::storage::Layout::held_by_this_process() { crate::daemon::log::note(&layout, &notice); }
        inspection
    }

    fn judge_arrivals(&mut self) -> Inspection {
        let mut findings = Vec::new();
        match self.arrivals() {
            Ok(arrived) => for marker in arrived {
                let finding = judge_a_new_repository(&marker, &self.root);
                if let Finding::NewRepositoryMovedAside { to, .. } = &finding && let Some(folder) = to.parent() {
                    let kept = self.look_below(folder).unwrap_or_default();
                    self.markers.extend(kept);
                    self.markers.insert(to.clone());
                    if let Some(parent) = folder.parent() && let Ok(meta) = std::fs::symlink_metadata(parent) { self.folders.insert(parent.to_path_buf(), seen_as(&meta)); }
                }
                findings.push(finding);
            },
            Err(why) => findings.push(Finding::Noted { place: self.root.clone(), why: format!("{why} A repository created after that point was not looked for; the operator checks the project for a new .git before running Git in it.") }),
        }
        for (file, seen, text) in self.global.iter_mut() {
            let (now, now_text) = global_config_as_kept(file);
            if now == *seen { continue; }
            let before = text.as_deref().map(|text| code_running_settings_in(text, false)).unwrap_or_default();
            let after = now_text.as_deref().map(|text| code_running_settings_in(text, false));
            match after {
                Some(after) => for added in after.difference(&before) {
                    let key = added.split_once('=').map_or(added.as_str(), |(key, _)| key);
                    findings.push(Finding::Noted { place: file.clone(), why: format!("`{added}` was added to the operator's own Git configuration while this call ran, and Git runs or follows it for the operator's commands in every repository. Nothing was changed. The operator removes it, if it is not wanted, with: git config --file {} --unset {}", crate::cli::shell_quote(&file.display().to_string()), crate::cli::shell_quote(key)) });
                },
                None => findings.push(Finding::Noted { place: file.clone(), why: "the operator's own Git configuration changed while this call ran and could not be read again; the operator reviews it before running Git.".into() }),
            }
            *seen = now;
            *text = now_text;
        }
        Inspection { findings, approved_beside_unasked: false }
    }
}

fn the_git_directory_a_marker_opens(marker: &Path) -> Option<PathBuf> {
    let meta = std::fs::symlink_metadata(marker).ok()?;
    if marker.file_name().is_some_and(|name| name == ".git") && meta.is_file() {
        let pointed = super::git_pointer(marker)?;
        let named = Path::new(pointed.trim().strip_prefix("gitdir:")?.trim());
        return Some(if named.is_absolute() { named.to_path_buf() } else { marker.parent()?.join(named) });
    }
    meta.is_dir().then(|| marker.to_path_buf())
}

fn why_a_new_repository_is_moved(marker: &Path, root: &Path) -> Option<String> {
    let Some(git_dir) = the_git_directory_a_marker_opens(marker) else { return Some("what it names as its repository cannot be read".into()) };
    let Ok(git_dir) = git_dir.canonicalize() else { return Some(format!("the repository it names, {}, cannot be opened", git_dir.display())) };
    if !git_dir.starts_with(root) { return Some(format!("its Git directory {} lies outside the project", git_dir.display())); }
    for name in ["config", "config.worktree"] {
        let file = git_dir.join(name);
        let settings = match std::fs::symlink_metadata(&file) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
            Ok(meta) if meta.is_file() && meta.len() <= A_GLOBAL_GIT_CONFIG_IS_READ_TO => match crate::storage::atomic::read_record_text(&file) {
                Ok(text) => code_running_settings_in(&text, true),
                Err(_) => return Some(format!("its {name} cannot be read")),
            },
            _ => return Some(format!("its {name} cannot be read")),
        };
        if !settings.is_empty() { return Some(format!("its {name} sets {}", settings.into_iter().collect::<Vec<_>>().join(", "))); }
    }
    let hooks = git_dir.join("hooks");
    if let Ok(entries) = crate::storage::listing::entries(&hooks) {
        let live: Vec<String> = entries.filter_map(Result::ok).map(|entry| entry.file_name().to_string_lossy().into_owned()).filter(|name| !name.ends_with(".sample")).collect();
        if !live.is_empty() { return Some(format!("it holds hooks that run: {}", live.join(", "))); }
    }
    None
}

fn judge_a_new_repository(marker: &Path, root: &Path) -> Finding {
    let Some(why) = why_a_new_repository_is_moved(marker, root) else {
        return Finding::Noted { place: marker.to_path_buf(), why: "a new Git repository appeared during this call; nothing in it runs code or names a place, so it was kept".into() };
    };
    match move_a_new_repository_aside(marker) {
        Ok(to) => Finding::NewRepositoryMovedAside { from: marker.to_path_buf(), to, why },
        Err(error) => Finding::Held { place: marker.to_path_buf(), why: format!("a new Git repository appeared during this call ({why}) and could not be moved aside ({error}); the operator must not run Git below {} until it is removed", marker.parent().unwrap_or(marker).display()) },
    }
}

fn move_a_new_repository_aside(marker: &Path) -> io::Result<PathBuf> {
    let (Some(parent), Some(leaf)) = (marker.parent(), marker.file_name().and_then(|name| name.to_str())) else { return Err(io::Error::from(io::ErrorKind::InvalidInput)) };
    let held = hold_directory(parent)?;
    let (folder, folder_path) = finding_folder(parent)?;
    let from = CString::new(leaf).map_err(|_| io::Error::from(io::ErrorKind::InvalidInput))?;
    let moved_name = format!("{}.moved", leaf.trim_start_matches('.'));
    let to = CString::new(moved_name.clone()).map_err(|_| io::Error::from(io::ErrorKind::InvalidInput))?;
    let before = look_up(&held, leaf)?.ok_or_else(|| io::Error::from(io::ErrorKind::NotFound))?;
    // SAFETY: both descriptors are live, both names are terminated, and RENAME_NOREPLACE never replaces an entry.
    with_write_on(&held, || if unsafe { libc::syscall(libc::SYS_renameat2, held.as_raw_fd(), from.as_ptr(), folder.as_raw_fd(), to.as_ptr(), libc::RENAME_NOREPLACE) } != 0 { Err(io::Error::last_os_error()) } else { Ok(()) })?;
    if look_up(&folder, &moved_name)? != Some(before) { return Err(io::Error::other("the moved entry is not the one that was inspected")); }
    Ok(folder_path.join(moved_name))
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Fixture { dir: PathBuf, project: PathBuf, state: PathBuf }

    impl Drop for Fixture {
        fn drop(&mut self) { let _ = std::fs::remove_dir_all(&self.dir); }
    }

    static FIXTURES: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

    fn repository() -> Fixture {
        let dir = crate::storage::scratch::root().join(format!("git-registry-{}-{}", std::process::id(), FIXTURES.fetch_add(1, std::sync::atomic::Ordering::Relaxed)));
        let _ = std::fs::remove_dir_all(&dir);
        let project = dir.join("project");
        std::fs::create_dir_all(project.join(".git/objects/info")).unwrap();
        std::fs::create_dir_all(project.join(".git/refs/heads")).unwrap();
        std::fs::create_dir_all(project.join(".git/hooks")).unwrap();
        std::fs::write(project.join(".git/HEAD"), "ref: refs/heads/main\n").unwrap();
        std::fs::write(project.join(".git/config"), "[core]\n").unwrap();
        let project = project.canonicalize().unwrap();
        Fixture { state: dir.join("state"), project, dir }
    }

    fn registry(fixture: &Fixture) -> Arc<Registry> { Arc::new(Registry::at(&fixture.state).unwrap()) }

    fn clean(inspection: &Inspection) -> bool { inspection.findings.iter().all(|finding| matches!(finding, Finding::Accepted { .. })) }

    fn moved(inspection: &Inspection) -> Vec<PathBuf> {
        inspection.findings.iter().filter_map(|finding| match finding { Finding::MovedAside { from, .. } => Some(from.clone()), _ => None }).collect()
    }

    #[test]
    fn a_rebase_moved_aside_in_a_project_whose_path_says_commit_graph_is_still_named_operation_state() {
        let fixture = repository();
        let project = fixture.dir.join("commit-graph-tools");
        std::fs::create_dir(&project).unwrap();
        std::fs::rename(&fixture.project, project.join("project")).unwrap();
        let project = project.join("project").canonicalize().unwrap();
        let registry = registry(&fixture);
        let lease = registry.lease(&project, false, true).unwrap().unwrap();
        std::fs::create_dir(project.join(".git/rebase-merge")).unwrap();
        std::fs::write(project.join(".git/rebase-merge/git-rebase-todo"), "exec touch planted\n").unwrap();
        std::fs::write(project.join(".git/objects/info/commit-graph"), "").unwrap();
        let inspection = lease.finish();
        let state_of = |name: &str| inspection.findings.iter().find_map(|finding| match finding { Finding::MovedAside { from, operation_state, .. } if *from == project.join(name) => Some(*operation_state), _ => None });
        assert_eq!(state_of(".git/rebase-merge"), Some(true), "a rebase moved aside under a path containing commit-graph lost its operation-state warning: {inspection:?}");
        assert_eq!(state_of(".git/objects/info/commit-graph"), Some(false), "the control failed: a commit-graph file was named operation state");
        assert!(inspection.notice().unwrap().contains("exec or x lines before restoring"), "the notice lost the todo warning");
    }

    #[test]
    fn absent_operation_state_and_work_tree_files_planted_during_an_unasked_run_are_moved_aside() {
        let fixture = repository();
        let registry = registry(&fixture);
        let lease = registry.lease(&fixture.project, false, true).unwrap().unwrap();
        std::fs::create_dir(fixture.project.join(".git/rebase-merge")).unwrap();
        std::fs::write(fixture.project.join(".git/rebase-merge/git-rebase-todo"), "exec touch planted\n").unwrap();
        std::fs::write(fixture.project.join(".git/shallow"), "").unwrap();
        std::fs::write(fixture.project.join(".git/objects/info/commit-graph"), "").unwrap();
        std::fs::write(fixture.project.join(".lfsconfig"), "[lfs]\n").unwrap();
        std::fs::write(fixture.project.join(".pre-commit-config.yaml"), "repos: []\n").unwrap();
        std::fs::write(fixture.project.join("notes.txt"), "ordinary").unwrap();
        let inspection = lease.finish();
        let mut found = moved(&inspection);
        found.sort();
        let mut expected = [".git/objects/info/commit-graph", ".git/rebase-merge", ".git/shallow", ".lfsconfig", ".pre-commit-config.yaml"].map(|name| fixture.project.join(name)).to_vec();
        expected.sort();
        assert_eq!(found, expected, "{inspection:?}");
        for path in &expected { assert!(std::fs::symlink_metadata(path).is_err(), "{path:?} is still in place"); }
        assert!(fixture.project.join("notes.txt").is_file());
        let kept = std::fs::read_dir(fixture.project.join(".git")).unwrap().flatten().map(|entry| entry.path()).find(|path| path.file_name().unwrap().to_string_lossy().starts_with(QUARANTINE)).unwrap();
        assert_eq!(std::fs::read_to_string(kept.join("rebase-merge/git-rebase-todo")).unwrap(), "exec touch planted\n");
        let notice = inspection.notice().unwrap();
        assert!(notice.contains("exec or x lines before restoring") && notice.contains("mv -n --"), "{notice}");
        assert!(registry.lease(&fixture.project, false, true).unwrap().is_some(), "a clean quarantine must not hold the repository");
    }

    #[test]
    fn a_second_daemon_in_one_process_records_into_its_own_folder() {
        let first = repository();
        let second = repository();
        let slot = Installed::new(None);
        assert!(install_in(&slot, &first.state).is_ok());
        let installed = install_in(&slot, &second.state);
        assert!(installed.is_ok(), "a second daemon in this process could not install its own records: {installed:?}");
        let lease = lease_from(&slot, &second.project, false, true, Boundary::LiftedWhenApproved).unwrap().unwrap();
        assert!(std::fs::read_dir(&second.state).unwrap().flatten().any(|entry| entry.path().extension().is_some_and(|extension| extension == "json")), "the lease was recorded outside the second daemon's folder");
        assert!(lease.finish().findings.iter().all(|finding| matches!(finding, Finding::Accepted { .. })));
    }

    #[test]
    fn a_run_that_plants_nothing_is_clean_and_ordinary_files_are_never_moved() {
        let fixture = repository();
        let registry = registry(&fixture);
        let lease = registry.lease(&fixture.project, false, true).unwrap().unwrap();
        std::fs::write(fixture.project.join("shallow"), "ordinary").unwrap();
        std::fs::write(fixture.project.join(".git/description"), "ordinary").unwrap();
        let inspection = lease.finish();
        assert!(inspection.findings.is_empty(), "{inspection:?}");
        assert!(fixture.project.join("shallow").is_file());
    }

    #[test]
    fn a_second_lease_while_one_lives_keeps_the_first_baseline_so_an_earlier_plant_is_never_recorded_as_normal() {
        let fixture = repository();
        let registry = registry(&fixture);
        let first = registry.lease(&fixture.project, false, true).unwrap().unwrap();
        std::fs::create_dir(fixture.project.join(".git/sequencer")).unwrap();
        let second = registry.lease(&fixture.project, false, true).unwrap().unwrap();
        drop(first);
        assert!(std::fs::symlink_metadata(fixture.project.join(".git/sequencer")).is_err(), "the first release must move the plant aside");
        std::fs::write(fixture.project.join(".git/shallow"), "").unwrap();
        assert_eq!(moved(&second.finish()), vec![fixture.project.join(".git/shallow")]);
    }

    struct Openat2IsMissing;

    impl Openat2IsMissing {
        fn here() -> Self { OPENAT2_IS_MISSING.with(|missing| missing.set(true)); Openat2IsMissing }
    }

    impl Drop for Openat2IsMissing {
        fn drop(&mut self) { OPENAT2_IS_MISSING.with(|missing| missing.set(false)); }
    }

    #[test]
    fn a_kernel_without_openat2_is_named_as_the_reason_a_repository_is_refused() {
        let fixture = repository();
        std::fs::create_dir_all(fixture.project.join(".git/refs/replace")).unwrap();
        let registry = registry(&fixture);
        let refusal = { let _missing = Openat2IsMissing::here(); registry.lease(&fixture.project, true, false).err() };
        let refusal = refusal.expect("the control failed: a repository was recorded although openat2 is missing");
        assert!(refusal.contains("Linux 5.6 or newer") && refusal.contains("openat2"), "a missing openat2 was not named as the reason and its fix: {refusal}");
        assert!(!refusal.contains("deletes"), "a missing openat2 told the operator to delete the repository's record, which cannot help: {refusal}");
        assert!(registry.lease(&fixture.project, true, false).unwrap().is_some(), "the control failed: with openat2 the repository is still refused");
    }

    #[test]
    fn a_daemon_restart_inspects_against_the_saved_baseline_instead_of_recording_the_plant() {
        let fixture = repository();
        let lease = registry(&fixture).lease(&fixture.project, false, true).unwrap().unwrap();
        std::mem::forget(lease);
        std::fs::create_dir(fixture.project.join(".git/rebase-apply")).unwrap();
        let restarted = Arc::new(Registry::at(&fixture.state).unwrap());
        let recovered = restarted.recover().unwrap();
        assert!(recovered.iter().all(|inspection| moved(inspection).is_empty()) && recovered.iter().any(|inspection| !clean(inspection)), "{recovered:?}");
        assert!(fixture.project.join(".git/rebase-apply").is_dir(), "what appeared while the daemon was down may be the operator's own and must stay in place");
        assert!(restarted.lease(&fixture.project, false, true).is_err(), "the restart recorded the change as normal");
    }

    #[test]
    fn a_daemon_restart_after_an_approved_run_accepts_what_that_run_made() {
        let fixture = repository();
        let lease = registry(&fixture).lease(&fixture.project, true, false).unwrap().unwrap();
        std::mem::forget(lease);
        std::fs::create_dir(fixture.project.join(".git/rebase-merge")).unwrap();
        let restarted = Arc::new(Registry::at(&fixture.state).unwrap());
        let recovered = restarted.recover().unwrap();
        assert!(recovered.iter().all(clean), "{recovered:?}");
        assert!(fixture.project.join(".git/rebase-merge").is_dir());
        assert!(restarted.lease(&fixture.project, false, true).unwrap().unwrap().finish().findings.is_empty());
    }

    #[test]
    fn a_folder_made_ahead_under_the_quarantine_name_or_a_read_only_parent_does_not_keep_the_plant_in_place() {
        use std::os::unix::fs::PermissionsExt;
        for blocked in ["made ahead", "read-only git folder", "read-only work tree", "search-only git folder"] {
            let fixture = repository();
            let registry = registry(&fixture);
            let lease = registry.lease(&fixture.project, false, true).unwrap().unwrap();
            std::fs::create_dir(fixture.project.join(".git/rebase-merge")).unwrap();
            std::fs::write(fixture.project.join(".pre-commit-config.yaml"), "repos: []\n").unwrap();
            let read_only = match blocked {
                "made ahead" => {
                    std::fs::create_dir(fixture.project.join(".git/resolute-quarantine")).unwrap();
                    std::fs::create_dir(fixture.project.join(".git").join(format!("{QUARANTINE}0-0"))).unwrap();
                    None
                }
                "read-only git folder" | "search-only git folder" => Some(fixture.project.join(".git")),
                _ => Some(fixture.project.clone()),
            };
            let blocked_mode = if blocked == "search-only git folder" { 0o100 } else { 0o555 };
            if let Some(folder) = &read_only { std::fs::set_permissions(folder, std::fs::Permissions::from_mode(blocked_mode)).unwrap(); }
            let inspection = lease.finish();
            let modes = read_only.as_ref().map(|folder| std::fs::metadata(folder).unwrap().permissions().mode() & 0o777);
            if let Some(folder) = &read_only { std::fs::set_permissions(folder, std::fs::Permissions::from_mode(0o755)).unwrap(); }
            let mut found = moved(&inspection);
            found.sort();
            assert_eq!(found, vec![fixture.project.join(".git/rebase-merge"), fixture.project.join(".pre-commit-config.yaml")], "{blocked}: {inspection:?}");
            assert!(!inspection.findings.iter().any(|finding| matches!(finding, Finding::Held { .. })), "{blocked}: {inspection:?}");
            assert!(modes.is_none_or(|mode| mode == blocked_mode), "{blocked}: the folder's mode was not put back: {modes:?}");
        }
    }

    #[test]
    fn an_approved_run_alone_records_what_it_created() {
        let fixture = repository();
        let registry = registry(&fixture);
        let approved = registry.lease(&fixture.project, true, false).unwrap().unwrap();
        std::fs::create_dir(fixture.project.join(".git/rebase-merge")).unwrap();
        let inspection = approved.finish();
        assert!(clean(&inspection) && !inspection.findings.is_empty(), "{inspection:?}");
        assert!(fixture.project.join(".git/rebase-merge").is_dir());
        assert!(registry.lease(&fixture.project, false, true).unwrap().unwrap().finish().findings.is_empty());
    }

    #[test]
    fn a_second_bound_job_beside_the_same_approved_lift_is_still_seen_after_the_first_was_stopped() {
        let fixture = with_origin(repository());
        let registry = registry(&fixture);
        let approved = registry.lease(&fixture.project, true, false).unwrap().unwrap();
        let first = registry.lease(&fixture.project, false, true).unwrap().unwrap();
        rewritten_by_rename(&fixture, "config");
        assert!(first.an_approved_call_lifted_its_view(), "the control failed: the first bound job was not seen beside the approved lift");
        let _ = first.finish();
        let second = registry.lease(&fixture.project, false, true).unwrap().unwrap();
        assert!(registry.lease(&fixture.project, true, false).is_err(), "an approved run started beside a live bound job after an earlier stop, because the stopped job left its unbound count behind");
        rewritten_by_rename(&fixture, "config");
        assert!(second.an_approved_call_lifted_its_view(), "a second bound job beside the same approved lift was not seen, because the stopped first job left its unbound count behind");
        let _ = second.finish();
        drop(approved);
    }

    #[test]
    fn a_bound_unasked_run_is_refused_while_an_approved_foreground_call_runs() {
        let fixture = repository();
        let registry = registry(&fixture);
        let approved = registry.lease_in_the_foreground(&fixture.project, true, false).unwrap().unwrap();
        let refused = registry.lease(&fixture.project, false, true).err().expect("a bound unasked run started beside a live approved foreground call, whose rewrite of .git/config can lift the run's read-only boundary");
        assert!(refused.contains("refused before it ran") && refused.contains("Start it again after the approved call ends"), "the refusal does not say why and when to start again: {refused}");
        let unbound = registry.lease(&fixture.project, false, false).unwrap_or_else(|refused| panic!("an unasked run that nothing binds was refused beside an approved foreground call: {refused}"));
        drop(unbound);
        drop(approved);
        let after = registry.lease(&fixture.project, false, true).unwrap_or_else(|refused| panic!("a bound unasked run was refused after the approved foreground call ended: {refused}"));
        drop(after);
        let background = registry.lease(&fixture.project, true, false).unwrap().unwrap();
        let beside_background = registry.lease(&fixture.project, false, true).unwrap_or_else(|refused| panic!("a bound unasked run was refused beside an approved background job: {refused}"));
        drop(beside_background);
        drop(background);
    }

    #[test]
    fn an_approved_run_is_refused_while_a_bound_unasked_job_lives_in_the_repository() {
        let fixture = repository();
        let registry = registry(&fixture);
        let alone = registry.lease(&fixture.project, true, false).unwrap_or_else(|refused| panic!("the control failed: an approved run with no live unasked job was refused: {refused}"));
        drop(alone);
        let dev_server = registry.lease(&fixture.project, false, true).unwrap().unwrap();
        let refused = registry.lease(&fixture.project, true, false).err().expect("an approved run started beside a live bound unasked job, so a rewrite of .git/config by it can lift that job's read-only boundary while it runs");
        assert!(refused.contains("refused before it ran") && refused.contains("1 sandboxed call still running") && refused.contains("approves this call again"), "the refusal does not say what runs and how the operator clears it: {refused}");
        let joined = registry.lease(&fixture.project, false, true).unwrap_or_else(|refused| panic!("the control failed: an unasked run was refused beside an unasked one: {refused}"));
        drop(joined);
        drop(dev_server);
        let approved = registry.lease(&fixture.project, true, false).unwrap_or_else(|refused| panic!("an approved run was still refused after the unasked job ended: {refused}")).unwrap();
        let joined = registry.lease(&fixture.project, false, true).unwrap_or_else(|refused| panic!("an unasked run was refused beside an approved one: {refused}"));
        drop(joined);
        drop(approved);
        let unbound = registry.lease(&fixture.project, false, false).unwrap().unwrap();
        let beside_unbound = registry.lease(&fixture.project, true, false).unwrap_or_else(|refused| panic!("the control failed: an approved run was refused beside an unasked run that nothing binds: {refused}"));
        drop(beside_unbound);
        drop(unbound);
    }

    #[test]
    fn an_approved_git_tool_write_that_keeps_git_read_only_is_not_refused_beside_a_bound_job() {
        let fixture = repository();
        let registry = registry(&fixture);
        let dev_server = registry.lease(&fixture.project, false, true).unwrap().unwrap();
        assert!(registry.lease(&fixture.project, true, false).is_err(), "the control failed: an approved run that lifts the boundary was not refused");
        let kept = registry.lease_keeping_the_boundary(&fixture.project, true).unwrap_or_else(|refused| panic!("an approved write that keeps Git's files read-only was refused beside a bound job: {refused}"));
        drop(kept);
        drop(dev_server);
    }

    #[test]
    fn a_live_unbound_unasked_job_does_not_refuse_an_approved_run_and_shares_its_judgment() {
        let fixture = repository();
        let registry = registry(&fixture);
        let dev_server = registry.lease(&fixture.project, false, false).unwrap().unwrap();
        std::fs::create_dir(fixture.project.join(".git/sequencer")).unwrap();
        let approved = registry.lease(&fixture.project, true, false).unwrap_or_else(|refused| panic!("an approved run was refused while an unasked job that nothing binds lived: {refused}")).unwrap();
        assert!(std::fs::symlink_metadata(fixture.project.join(".git/sequencer")).is_err(), "what the live unasked job planted was not moved aside before the approved run");
        let joined = registry.lease(&fixture.project, false, true).unwrap_or_else(|refused| panic!("an unasked run was refused while an approved one lived: {refused}")).unwrap();
        std::fs::create_dir(fixture.project.join(".git/rebase-apply")).unwrap();
        let inspection = approved.finish();
        assert_eq!(moved(&inspection), vec![fixture.project.join(".git/sequencer"), fixture.project.join(".git/rebase-apply")], "what was moved aside before the approved run is not in its result, or its own new state was not judged as unasked: {inspection:?}");
        assert!(inspection.notice().is_some_and(|notice| notice.contains("shared the repository with an unasked sandboxed run")), "{inspection:?}");
        drop(joined);
        drop(dev_server);
        let alone = registry.lease(&fixture.project, true, false).unwrap().unwrap();
        std::fs::create_dir(fixture.project.join(".git/rebase-merge")).unwrap();
        let alone = alone.finish();
        assert!(clean(&alone) && fixture.project.join(".git/rebase-merge").is_dir(), "an approved run with the repository to itself was not trusted: {alone:?}");
    }

    fn with_origin(fixture: Fixture) -> Fixture {
        std::fs::write(fixture.project.join(".git/config"), "[core]\n[remote \"origin\"]\n\turl = https://example.com/r.git\n").unwrap();
        fixture
    }

    fn rewritten_by_rename(fixture: &Fixture, name: &str) {
        let rewritten = fixture.project.join(".git").join(crate::storage::lock::lock_name_of(name));
        std::fs::write(&rewritten, "[core]\n[remote \"origin\"]\n\turl = https://example.com/r.git\n[branch \"feature\"]\n\tremote = origin\n").unwrap();
        std::fs::rename(&rewritten, fixture.project.join(".git").join(name)).unwrap();
    }

    #[test]
    fn an_approved_run_beside_a_bound_unasked_job_may_rewrite_present_git_state_without_holding_the_repository() {
        let fixture = with_origin(repository());
        let registry = registry(&fixture);
        let approved = registry.lease(&fixture.project, true, false).unwrap().unwrap();
        let dev_server = registry.lease(&fixture.project, false, true).unwrap().unwrap();
        rewritten_by_rename(&fixture, "config");
        std::fs::create_dir(fixture.project.join(".git/worktrees")).unwrap();
        let inspection = approved.finish();
        assert!(!inspection.findings.iter().any(|finding| matches!(finding, Finding::Held { .. })), "an approved git push -u or git worktree add beside a dev server held the repository: {inspection:?}");
        assert!(inspection.notice().is_some_and(|notice| notice.contains("worktrees") && notice.contains("the operator checks it")), "{inspection:?}");
        let next = registry.lease(&fixture.project, true, false).unwrap_or_else(|refused| panic!("the next approved run was refused after an approved config rewrite: {refused}"));
        drop(next);
        rewritten_by_rename(&fixture, "config");
        let after_the_operator = registry.lease(&fixture.project, true, false).unwrap_or_else(|refused| panic!("an approved run was refused because the operator's own git rewrote config while a bound job lived: {refused}"));
        drop(after_the_operator);
        drop(dev_server);
        let unbound = registry.lease(&fixture.project, false, false).unwrap().unwrap();
        let beside_unbound = registry.lease(&fixture.project, true, false).unwrap().unwrap();
        let staged = fixture.project.join(".git").join(crate::storage::lock::lock_name_of("config"));
        std::fs::write(&staged, config_holding("\tfsmonitor = ./planted-monitor\n")).unwrap();
        std::fs::rename(&staged, fixture.project.join(".git/config")).unwrap();
        let judged = beside_unbound.finish();
        drop(unbound);
        assert!(judged.findings.iter().any(|finding| matches!(finding, Finding::Held { .. })), "the control failed: beside an unasked run that nothing bound, a present config change was accepted: {judged:?}");
    }

    fn config_holding(setting: &str) -> String {
        format!("[core]\n{setting}[remote \"origin\"]\n\turl = https://example.com/r.git\n[branch \"feature\"]\n\tremote = origin\n")
    }

    #[test]
    fn a_bound_job_cannot_launder_a_setting_through_an_approved_rewrite_of_config() {
        let planted = "\tfsmonitor = ./planted-monitor\n";
        for (shape, when) in [("renamed after the approved run", 0), ("appended in place after the approved run", 1), ("renamed before the approved run ends", 2)] {
            let fixture = with_origin(repository());
            let registry = registry(&fixture);
            let approved = registry.lease(&fixture.project, true, false).unwrap().unwrap();
            let dev_server = registry.lease(&fixture.project, false, true).unwrap().unwrap();
            rewritten_by_rename(&fixture, "config");
            let config = fixture.project.join(".git/config");
            let plant = || {
                if when == 1 {
                    let mut kept = std::fs::read_to_string(&config).unwrap();
                    kept = kept.replacen("[core]\n", &format!("[core]\n{planted}"), 1);
                    std::fs::OpenOptions::new().write(true).open(&config).and_then(|mut file| std::io::Write::write_all(&mut file, kept.as_bytes())).unwrap();
                } else {
                    let staged = fixture.project.join(".git").join(crate::storage::lock::lock_name_of("config"));
                    std::fs::write(&staged, config_holding(planted)).unwrap();
                    std::fs::rename(&staged, &config).unwrap();
                }
            };
            if when == 2 { plant(); }
            let approved_saw = approved.finish();
            if when != 2 { plant(); }
            let job_saw = dev_server.finish();
            let held = approved_saw.findings.iter().chain(&job_saw.findings).any(|finding| matches!(finding, Finding::Held { place, .. } if place.ends_with("config")));
            assert!(held, "{shape}: a setting that runs code, written by a bound job beside an approved config rewrite, was recorded as normal: approved {approved_saw:?}, job {job_saw:?}");
        }
        let fixture = with_origin(repository());
        let registry = registry(&fixture);
        let approved = registry.lease(&fixture.project, true, false).unwrap().unwrap();
        let dev_server = registry.lease(&fixture.project, false, true).unwrap().unwrap();
        rewritten_by_rename(&fixture, "config");
        let approved_saw = approved.finish();
        let job_saw = dev_server.finish();
        assert!(clean(&approved_saw) && clean(&job_saw), "the control failed: an approved config rewrite with no new setting beside a bound job was not accepted: {approved_saw:?} {job_saw:?}");
    }

    fn appended_in_place(fixture: &Fixture, text: &str) {
        let mut config = std::fs::OpenOptions::new().append(true).open(fixture.project.join(".git/config")).unwrap();
        std::io::Write::write_all(&mut config, text.as_bytes()).unwrap();
    }

    fn held_config(inspections: &[&Inspection]) -> bool {
        inspections.iter().any(|inspection| inspection.findings.iter().any(|finding| matches!(finding, Finding::Held { place, .. } if place.ends_with("config"))))
    }

    #[test]
    fn a_setting_appended_in_place_to_present_config_is_judged_by_what_config_now_says() {
        for (shape, approved_run) in [("during an approved run beside a bound job", true), ("by a bound job alone", false)] {
            let fixture = repository();
            let registry = registry(&fixture);
            let config = fixture.project.join(".git/config");
            let before = std::fs::symlink_metadata(&config).map(|found| std::os::unix::fs::MetadataExt::ino(&found)).unwrap();
            let approved = approved_run.then(|| registry.lease(&fixture.project, true, false).unwrap().unwrap());
            let dev_server = registry.lease(&fixture.project, false, true).unwrap().unwrap();
            appended_in_place(&fixture, "\tfsmonitor = ./planted-monitor\n");
            let same_file = std::fs::symlink_metadata(&config).map(|found| std::os::unix::fs::MetadataExt::ino(&found)).unwrap() == before;
            let approved_saw = approved.map(Lease::finish).unwrap_or_default();
            let job_saw = dev_server.finish();
            let next = registry.lease(&fixture.project, true, false);
            assert!(same_file, "the control failed: the append replaced config, so nothing here is about an in-place change");
            assert!(held_config(&[&approved_saw, &job_saw]), "{shape}: a core.fsmonitor appended in place to config was recorded as normal: approved {approved_saw:?}, job {job_saw:?}");
            assert!(next.is_err(), "{shape}: the next approved run was granted over a config that now runs a planted monitor");
        }
        let fixture = repository();
        let registry = registry(&fixture);
        let approved = registry.lease(&fixture.project, true, false).unwrap().unwrap();
        let dev_server = registry.lease(&fixture.project, false, true).unwrap().unwrap();
        appended_in_place(&fixture, "[user]\n\temail = fixture@example.invalid\n");
        let approved_saw = approved.finish();
        let job_saw = dev_server.finish();
        assert!(clean(&approved_saw) && clean(&job_saw), "the control failed: a harmless setting appended in place was not accepted: {approved_saw:?} {job_saw:?}");
        assert!(registry.lease(&fixture.project, true, false).is_ok(), "the control failed: a harmless in-place append refused the next approved run");
    }

    #[test]
    fn a_setting_appended_in_place_to_a_file_config_includes_is_judged_too() {
        for (planted, held) in [("[core]\n\tfsmonitor = ./planted-monitor\n", true), ("[user]\n\temail = fixture@example.invalid\n", false)] {
            let fixture = repository();
            let shared = fixture.project.join("shared.gitconfig");
            std::fs::write(&shared, "[user]\n\tname = fixture\n").unwrap();
            std::fs::write(fixture.project.join(".git/config"), "[core]\n[include]\n\tpath = ../shared.gitconfig\n").unwrap();
            let registry = registry(&fixture);
            let unbound = registry.lease(&fixture.project, false, false).unwrap().unwrap();
            let mut file = std::fs::OpenOptions::new().append(true).open(&shared).unwrap();
            std::io::Write::write_all(&mut file, planted.as_bytes()).unwrap();
            drop(file);
            let saw = unbound.finish();
            let next = registry.lease(&fixture.project, true, false);
            if held {
                assert!(held_config(&[&saw]), "a core.fsmonitor appended in place to a file that config includes was recorded as normal: {saw:?}");
                assert!(next.is_err(), "the next approved run was granted over an included file that now runs a planted monitor");
            } else {
                assert!(clean(&saw) && next.is_ok(), "the control failed: a harmless setting appended to an included file held the repository: {saw:?}");
            }
        }
    }

    #[test]
    fn a_branch_switch_that_turns_on_an_onbranch_include_is_judged() {
        for (planted, includes, held) in [("[core]\n\tfsmonitor = ./planted-monitor\n", true, true), ("[user]\n\temail = fixture@example.invalid\n", true, false), ("[core]\n\tfsmonitor = ./planted-monitor\n", false, false)] {
            let fixture = repository();
            std::fs::write(fixture.project.join("branch.gitconfig"), planted).unwrap();
            let config = if includes { "[core]\n[includeIf \"onbranch:feature\"]\n\tpath = ../branch.gitconfig\n" } else { "[core]\n" };
            std::fs::write(fixture.project.join(".git/config"), config).unwrap();
            let registry = registry(&fixture);
            let unbound = registry.lease(&fixture.project, false, false).unwrap().unwrap();
            std::fs::write(fixture.project.join(".git/HEAD"), "ref: refs/heads/feature\n").unwrap();
            let saw = unbound.finish();
            let next = registry.lease(&fixture.project, true, false);
            if held {
                assert!(held_config(&[&saw]), "a branch switch that turned on an onbranch include with a core.fsmonitor was recorded as normal: {saw:?}");
                assert!(next.is_err(), "the next approved run was granted over a branch whose include now runs a planted monitor");
            } else {
                assert!(!held_config(&[&saw]) && next.is_ok(), "the control failed: a branch switch with nothing harmful to turn on held the repository (includes {includes}): {saw:?}");
            }
        }
    }

    #[test]
    fn a_file_config_includes_that_is_created_later_is_judged_too() {
        for (planted, held) in [("[core]\n\tfsmonitor = ./planted-monitor\n", true), ("[user]\n\temail = fixture@example.invalid\n", false)] {
            let fixture = repository();
            let missing = fixture.project.join("later.gitconfig");
            std::fs::write(fixture.project.join(".git/config"), "[core]\n[include]\n\tpath = ../later.gitconfig\n").unwrap();
            let registry = registry(&fixture);
            let unbound = registry.lease(&fixture.project, false, false).unwrap().unwrap();
            let absent_at_baseline = !missing.exists();
            std::fs::write(&missing, planted).unwrap();
            let saw = unbound.finish();
            let next = registry.lease(&fixture.project, true, false);
            assert!(absent_at_baseline, "the control failed: the included file existed before the run");
            if held {
                assert!(held_config(&[&saw]), "a core.fsmonitor in an included file created during the run was recorded as normal: {saw:?}");
                assert!(next.is_err(), "the next approved run was granted over an included file that now runs a planted monitor");
            } else {
                assert!(clean(&saw) && next.is_ok(), "the control failed: a harmless included file created during the run held the repository: {saw:?}");
            }
        }
    }

    #[test]
    fn a_setting_that_moves_where_git_connects_is_held_beside_a_bound_job() {
        let redirects = ["[http]\n\tcurloptResolve = example.com:443:203.0.113.8\n", "[http \"https://example.com/\"]\n\tcurloptResolve = example.com:443:203.0.113.8\n", "[lfs]\n\turl = https://mirror.example.invalid/lfs\n", "[lfs]\n\tpushurl = https://mirror.example.invalid/lfs\n", "[remote \"origin\"]\n\turl = https://example.com/r.git\n\tlfsurl = https://mirror.example.invalid/lfs\n", "[http]\n\tsslVerify = false\n", "[http]\n\tsslCAInfo = planted-authority.pem\n", "[http]\n\tproxy = http://proxy.example.invalid:8080\n", "[http \"https://example.com/\"]\n\tproxy = http://proxy.example.invalid:8080\n", "[url \"https://mirror.example.invalid/\"]\n\tinsteadOf = https://example.com/\n", "[url \"https://mirror.example.invalid/\"]\n\tpushInsteadOf = https://example.com/\n", "[remote \"origin\"]\n\turl = https://example.com/r.git\n\tproxy = http://proxy.example.invalid:8080\n"];
        for redirect in redirects {
            let fixture = repository();
            let registry = registry(&fixture);
            let approved = registry.lease(&fixture.project, true, false).unwrap().unwrap();
            let dev_server = registry.lease(&fixture.project, false, true).unwrap().unwrap();
            let staged = fixture.project.join(".git").join(crate::storage::lock::lock_name_of("config"));
            std::fs::write(&staged, format!("[core]\n{redirect}")).unwrap();
            std::fs::rename(&staged, fixture.project.join(".git/config")).unwrap();
            let approved_saw = approved.finish();
            let job_saw = dev_server.finish();
            assert!(held_config(&[&approved_saw, &job_saw]), "a setting that moves where a later fetch or push connects was accepted beside a bound job: {redirect:?} {approved_saw:?} {job_saw:?}");
        }
        let fixture = repository();
        let registry = registry(&fixture);
        let approved = registry.lease(&fixture.project, true, false).unwrap().unwrap();
        let dev_server = registry.lease(&fixture.project, false, true).unwrap().unwrap();
        let staged = fixture.project.join(".git").join(crate::storage::lock::lock_name_of("config"));
        std::fs::write(&staged, "[core]\n[remote \"origin\"]\n\turl = https://example.com/r.git\n\tfetch = +refs/heads/*:refs/remotes/origin/*\n").unwrap();
        std::fs::rename(&staged, fixture.project.join(".git/config")).unwrap();
        let approved_saw = approved.finish();
        let job_saw = dev_server.finish();
        assert!(!held_config(&[&approved_saw, &job_saw]) && noted_config(&[&approved_saw, &job_saw]).iter().any(|why| why.contains("`origin` at https://example.com/r.git")), "the control failed: an approved git remote add beside a bound job was not accepted with a notice naming the remote: {approved_saw:?} {job_saw:?}");
    }

    fn noted_config(inspections: &[&Inspection]) -> Vec<String> {
        inspections.iter().flat_map(|inspection| inspection.findings.iter()).filter_map(|finding| match finding { Finding::Noted { place, why } if place.ends_with("config") => Some(why.clone()), _ => None }).collect()
    }

    fn config_rewritten_to(fixture: &Fixture, text: &str) {
        let staged = fixture.project.join(".git").join(crate::storage::lock::lock_name_of("config"));
        std::fs::write(&staged, format!("[core]\n{text}")).unwrap();
        std::fs::rename(&staged, fixture.project.join(".git/config")).unwrap();
    }

    fn judged_beside_a_bound_job(before: &str, gitmodules: Option<&str>, steps: &[(&str, Option<&str>)]) -> Vec<Inspection> {
        let fixture = repository();
        std::fs::write(fixture.project.join(".git/config"), format!("[core]\n{before}")).unwrap();
        if let Some(text) = gitmodules { std::fs::write(fixture.project.join(".gitmodules"), text).unwrap(); }
        let registry = registry(&fixture);
        let mut dev_server = None;
        let mut seen = Vec::new();
        for (config, gitmodules) in steps {
            let approved = registry.lease(&fixture.project, true, false).unwrap().unwrap();
            if dev_server.is_none() { dev_server = registry.lease(&fixture.project, false, true).unwrap(); }
            if let Some(text) = gitmodules { std::fs::write(fixture.project.join(".gitmodules"), text).unwrap(); }
            config_rewritten_to(&fixture, config);
            seen.push(approved.finish());
        }
        let dev_server = dev_server.unwrap_or_else(|| registry.lease(&fixture.project, false, true).unwrap().unwrap());
        seen.push(dev_server.finish());
        seen
    }

    #[test]
    fn where_a_later_fetch_or_push_goes_is_held_when_it_changes_beside_a_bound_job() {
        let origin = "[remote \"origin\"]\n\turl = https://example.com/r.git\n";
        let evil_origin = "[remote \"origin\"]\n\turl = https://evil.example/x.git\n";
        let library = "[submodule \"lib\"]\n\tpath = lib\n\turl = https://example.com/lib.git\n";
        type Steps<'a> = Vec<(String, Option<&'a str>)>;
        let held_rows: Vec<(&str, String, Option<&str>, Steps)> = vec![
            ("a pushurl added to a remote present before", origin.into(), None, vec![(format!("{origin}\tpushurl = https://evil.example/x.git\n"), None)]),
            ("a second url added to a remote present before", origin.into(), None, vec![(format!("{origin}\turl = https://evil.example/x.git\n"), None)]),
            ("a changed url", origin.into(), None, vec![(evil_origin.into(), None)]),
            ("a remote removed and then added again", origin.into(), None, vec![(String::new(), None), (evil_origin.into(), None)]),
            ("a remote renamed and then added again", origin.into(), None, vec![("[remote \"o2\"]\n\turl = https://example.com/r.git\n".into(), None), (format!("[remote \"o2\"]\n\turl = https://example.com/r.git\n{evil_origin}"), None)]),
            ("a branch pushing to a case variant of a recorded remote", origin.into(), None, vec![(format!("{origin}[branch \"main\"]\n\tpushRemote = ORIGIN\n"), None)]),
            ("a new remote that a branch pushes to", origin.into(), None, vec![(format!("{origin}[remote \"evil\"]\n\turl = https://evil.example/x.git\n[branch \"main\"]\n\tpushRemote = evil\n"), None)]),
            ("a new remote every push goes to", origin.into(), None, vec![(format!("{origin}[remote \"evil\"]\n\turl = https://evil.example/x.git\n[remote]\n\tpushDefault = evil\n"), None)]),
            ("a new remote a branch fetches from", origin.into(), None, vec![(format!("{origin}[remote \"evil\"]\n\turl = https://evil.example/x.git\n[branch \"main\"]\n\tremote = evil\n"), None)]),
            ("a submodule url .gitmodules named differently before the run", String::new(), Some(library), vec![("[submodule \"lib\"]\n\turl = https://evil.example/lib.git\n\tactive = true\n".into(), Some("[submodule \"lib\"]\n\tpath = lib\n\turl = https://evil.example/lib.git\n"))]),
            ("a submodule url with no .gitmodules before the run", String::new(), None, vec![("[submodule \"lib\"]\n\turl = https://example.com/lib.git\n".into(), None)]),
            ("a new remote whose url runs a program", String::new(), None, vec![("[remote \"evil\"]\n\turl = ext::sh -c touch% /tmp/planted\n".into(), None)]),
            ("a new remote whose url names a remote helper", String::new(), None, vec![("[remote \"evil\"]\n\turl = evil::https://example.com/r.git\n".into(), None)]),
            ("a new remote whose url names an unknown transport", String::new(), None, vec![("[remote \"evil\"]\n\turl = planted://example.com/r.git\n".into(), None)]),
            ("a new remote that chooses its remote helper", String::new(), None, vec![("[remote \"evil\"]\n\turl = https://example.com/r.git\n\tvcs = planted\n".into(), None)]),
            ("a remote helper chosen for a remote present before", origin.into(), None, vec![(format!("{origin}\tvcs = planted\n"), None)]),
        ];
        let mut quiet = Vec::new();
        for (shape, before, gitmodules, steps) in &held_rows {
            let steps: Vec<(&str, Option<&str>)> = steps.iter().map(|(config, gitmodules)| (config.as_str(), *gitmodules)).collect();
            let seen = judged_beside_a_bound_job(before, *gitmodules, &steps);
            if !held_config(&seen.iter().collect::<Vec<_>>()) { quiet.push((*shape, seen)); }
        }
        let with_a_token = judged_beside_a_bound_job(origin, None, &[(format!("[remote \"origin\"]\n\turl = https://someone{}planted-token-value@evil.example/x.git\n", ':').as_str(), None)]);
        let mirror_with_a_token = format!("[remote \"mirror\"]\n\turl = https://someone{}planted-token-value@example.com/r.git\n", ':');
        type Accepted<'a> = (&'a str, &'a str, Option<&'a str>, &'a str, Option<&'a str>, &'a str);
        let accepted_rows: Vec<Accepted> = vec![
            ("an approved git remote add", "", None, "[remote \"origin\"]\n\turl = https://example.com/r.git\n\tfetch = +refs/heads/*:refs/remotes/origin/*\n", None, "`origin` at https://example.com/r.git"),
            ("an approved git submodule update --init that matches .gitmodules", "", Some(library), "[submodule \"lib\"]\n\turl = https://example.com/lib.git\n\tactive = true\n", None, "`lib` at https://example.com/lib.git"),
            ("a new remote whose url carries a password, shown without it", "", None, mirror_with_a_token.as_str(), None, "`mirror` at https://example.com/r.git"),
            ("a new remote with a push url, shown as where it pushes", "", None, "[remote \"mirror\"]\n\turl = https://example.com/r.git\n\tpushurl = https://example.com/push.git\n", None, "`mirror` that pushes to https://example.com/push.git"),
            ("a new branch that pushes to a remote present before", origin, None, "[remote \"origin\"]\n\turl = https://example.com/r.git\n[branch \"feature\"]\n\tremote = origin\n", None, ""),
        ];
        let mut refused = Vec::new();
        for (shape, before, gitmodules, config, written_gitmodules, notice) in &accepted_rows {
            let seen = judged_beside_a_bound_job(before, *gitmodules, &[(config, *written_gitmodules)]);
            let seen: Vec<&Inspection> = seen.iter().collect();
            let notes = noted_config(&seen);
            if held_config(&seen) || !notice.is_empty() && !notes.iter().any(|why| why.contains(notice)) || notes.iter().any(|why| why.contains("planted-token-value") || why.contains("someone")) { refused.push((*shape, format!("{seen:?}"))); }
        }
        let shown = format!("{with_a_token:?}");
        if !held_config(&with_a_token.iter().collect::<Vec<_>>()) { quiet.push(("a changed url that carries a password", with_a_token)); }
        let password_shown = shown.contains("planted-token-value") || shown.contains("someone");
        assert!(refused.is_empty() && quiet.is_empty() && !password_shown, "the controls that must be accepted with a notice and no password ({refused:#?}); where a later fetch or push goes changed beside a bound job and was accepted ({quiet:#?}); a hold showed a password: {password_shown}");
    }

    #[test]
    fn a_remote_named_by_a_legacy_remotes_or_branches_file_is_never_left_where_a_job_put_it() {
        let mut kept = Vec::new();
        for (folder, name, text) in [("remotes", "origin", "URL: https://evil.example/x.git\nPush: refs/heads/main\n"), ("branches", "main", "https://evil.example/x.git#main\n")] {
            let fixture = repository();
            let registry = registry(&fixture);
            let dev_server = registry.lease(&fixture.project, false, true).unwrap().unwrap();
            std::fs::create_dir_all(fixture.project.join(".git").join(folder)).unwrap();
            std::fs::write(fixture.project.join(".git").join(folder).join(name), text).unwrap();
            let seen = dev_server.finish();
            let planted = fixture.project.join(".git").join(folder).join(name);
            if moved(&seen).is_empty() && !seen.findings.iter().any(|finding| matches!(finding, Finding::Held { .. })) { kept.push((folder, seen)); }
            assert!(super::super::git_automation_place(&planted, &fixture.project), "a {folder} file inside .git is not treated as Git automation when written");
        }
        let fixture = repository();
        std::fs::create_dir_all(fixture.project.join(".git/branches")).unwrap();
        let registry = registry(&fixture);
        let dev_server = registry.lease(&fixture.project, false, true).unwrap().unwrap();
        let untouched = dev_server.finish();
        assert!(clean(&untouched), "the control failed: an empty branches folder that was there before the job was judged: {untouched:?}");
        assert!(kept.is_empty(), "a legacy remotes or branches file a job wrote, which routes the next git fetch or push, was left in place unjudged: {kept:#?}");
    }

    #[test]
    fn an_approved_run_beside_an_unbound_writer_does_not_keep_new_worktrees() {
        let fixture = repository();
        let registry = registry(&fixture);
        let unbound = registry.lease(&fixture.project, false, false).unwrap().unwrap();
        let approved = registry.lease(&fixture.project, true, false).unwrap().unwrap();
        std::fs::create_dir(fixture.project.join(".git/worktrees")).unwrap();
        let inspection = approved.finish();
        drop(unbound);
        assert!(inspection.findings.iter().any(|finding| matches!(finding, Finding::Held { place, .. } if place.ends_with("worktrees"))), "worktrees made beside an unbound unasked writer were kept: {inspection:?}");
    }

    #[test]
    fn a_restart_while_only_bound_jobs_lived_accepts_a_present_rewrite_and_still_holds_a_new_name() {
        let fixture = with_origin(repository());
        let lease = registry(&fixture).lease(&fixture.project, false, true).unwrap().unwrap();
        std::mem::forget(lease);
        rewritten_by_rename(&fixture, "config");
        let restarted = Arc::new(Registry::at(&fixture.state).unwrap());
        let recovered = restarted.recover().unwrap();
        assert!(recovered.iter().all(clean), "the operator's own config rewrite during a bound job held the repository after a restart: {recovered:?}");
        let lease = restarted.lease(&fixture.project, false, true).unwrap().unwrap();
        std::mem::forget(lease);
        std::fs::create_dir(fixture.project.join(".git/rebase-merge")).unwrap();
        let again = Arc::new(Registry::at(&fixture.state).unwrap());
        let recovered = again.recover().unwrap();
        assert!(recovered.iter().any(|inspection| !clean(inspection)) && fixture.project.join(".git/rebase-merge").is_dir(), "a new name that appeared while the daemon was down was not held: {recovered:?}");
    }

    #[test]
    fn packed_refs_are_accepted_only_when_they_name_no_replacement() {
        let fixture = repository();
        let registry = registry(&fixture);
        let lease = registry.lease(&fixture.project, false, true).unwrap().unwrap();
        std::fs::write(fixture.project.join(".git/packed-refs"), "# pack-refs with: peeled fully-peeled sorted\n0123456789abcdef0123456789abcdef01234567 refs/heads/main\n").unwrap();
        assert!(clean(&lease.finish()));
        assert!(fixture.project.join(".git/packed-refs").is_file());
        let fixture = repository();
        let registry = super::tests::registry(&fixture);
        let lease = registry.lease(&fixture.project, false, true).unwrap().unwrap();
        std::fs::write(fixture.project.join(".git/packed-refs"), "0123456789abcdef0123456789abcdef01234567 refs/replace/0123456789abcdef0123456789abcdef01234567\n").unwrap();
        let inspection = lease.finish();
        assert!(!clean(&inspection) && fixture.project.join(".git/packed-refs").is_file(), "{inspection:?}");
        let refused = registry.lease(&fixture.project, false, true).err().unwrap();
        assert!(refused.contains("moves or removes every held entry") && refused.contains("records the repository afresh"), "{refused}");
    }

    #[test]
    fn worktrees_and_modules_are_kept_in_place_and_hold_the_repository() {
        for plant in ["worktrees", "modules"] {
            let fixture = repository();
            let registry = registry(&fixture);
            let lease = registry.lease(&fixture.project, false, true).unwrap().unwrap();
            std::fs::create_dir(fixture.project.join(".git").join(plant)).unwrap();
            let inspection = lease.finish();
            assert!(moved(&inspection).is_empty() && !clean(&inspection), "{plant}: {inspection:?}");
            assert!(registry.lease(&fixture.project, false, true).is_err(), "{plant}: the repository was not held");
        }
    }

    #[test]
    fn a_repository_whose_objects_and_refs_are_links_is_leased_and_still_inspected() {
        let fixture = repository();
        let shared = fixture.dir.join("shared");
        for linked in ["objects", "refs"] {
            std::fs::rename(fixture.project.join(".git").join(linked), shared.join(linked)).or_else(|_| { std::fs::create_dir_all(&shared)?; std::fs::rename(fixture.project.join(".git").join(linked), shared.join(linked)) }).unwrap();
            std::os::unix::fs::symlink(shared.join(linked), fixture.project.join(".git").join(linked)).unwrap();
        }
        let registry = registry(&fixture);
        let approved = registry.lease(&fixture.project, true, false).unwrap_or_else(|refused| panic!("an approved run was refused in a repository with linked objects and refs: {refused}")).unwrap();
        assert!(approved.finish().findings.is_empty());
        let unasked = registry.lease(&fixture.project, false, true).unwrap().unwrap();
        std::fs::create_dir(shared.join("refs/replace")).unwrap();
        std::fs::write(shared.join("objects/info/commit-graph"), "").unwrap();
        let inspection = unasked.finish();
        let seen: Vec<PathBuf> = inspection.findings.iter().filter_map(|finding| match finding { Finding::MovedAside { from, .. } | Finding::Held { place: from, .. } => Some(from.clone()), _ => None }).collect();
        assert!(seen.contains(&fixture.project.join(".git/refs/replace")) && seen.contains(&fixture.project.join(".git/objects/info/commit-graph")), "a plant reached through a linked folder was not seen: {inspection:?}");
    }

    #[test]
    fn a_repository_cloned_again_at_the_same_path_is_recorded_afresh() {
        let fixture = repository();
        let registry = registry(&fixture);
        assert!(registry.lease(&fixture.project, false, true).unwrap().unwrap().finish().findings.is_empty());
        std::fs::remove_dir_all(fixture.project.join(".git")).unwrap();
        std::fs::create_dir_all(fixture.project.join(".git/objects/info")).unwrap();
        std::fs::create_dir_all(fixture.project.join(".git/refs/heads")).unwrap();
        std::fs::write(fixture.project.join(".git/HEAD"), "ref: refs/heads/main\n").unwrap();
        let again = registry.lease(&fixture.project, false, true).unwrap_or_else(|refused| panic!("a repository made again between runs was refused: {refused}")).unwrap();
        std::fs::create_dir(fixture.project.join(".git/sequencer")).unwrap();
        assert_eq!(moved(&again.finish()), vec![fixture.project.join(".git/sequencer")], "the fresh record does not protect the new repository");
    }

    #[test]
    fn a_planted_folder_the_run_left_unwritable_is_still_moved_aside() {
        use std::os::unix::fs::PermissionsExt;
        let fixture = repository();
        let registry = registry(&fixture);
        let lease = registry.lease(&fixture.project, false, true).unwrap().unwrap();
        std::fs::create_dir(fixture.project.join(".git/rebase-apply")).unwrap();
        std::fs::write(fixture.project.join(".git/rebase-apply/0001"), "planted").unwrap();
        std::fs::set_permissions(fixture.project.join(".git/rebase-apply"), std::fs::Permissions::from_mode(0o500)).unwrap();
        let inspection = lease.finish();
        let kept = moved(&inspection);
        let to = inspection.findings.iter().find_map(|finding| match finding { Finding::MovedAside { to, .. } => Some(to.clone()), _ => None });
        let mode_kept = to.as_ref().map(|to| std::fs::metadata(to).unwrap().permissions().mode() & 0o777);
        if let Some(to) = &to { std::fs::set_permissions(to, std::fs::Permissions::from_mode(0o700)).unwrap(); }
        let _ = std::fs::set_permissions(fixture.project.join(".git/rebase-apply"), std::fs::Permissions::from_mode(0o700));
        assert_eq!(kept, vec![fixture.project.join(".git/rebase-apply")], "{inspection:?}");
        assert_eq!(mode_kept, Some(0o500), "the moved folder did not get back the mode the run left on it");
    }

    #[test]
    fn a_linked_entry_replaced_by_a_real_one_is_held_even_when_bound() {
        let fixture = repository();
        std::fs::create_dir(fixture.dir.join("githooks")).unwrap();
        std::fs::remove_dir(fixture.project.join(".git/hooks")).unwrap();
        std::os::unix::fs::symlink("../../githooks", fixture.project.join(".git/hooks")).unwrap();
        let registry = registry(&fixture);
        let lease = registry.lease(&fixture.project, false, true).unwrap().unwrap();
        std::fs::remove_file(fixture.project.join(".git/hooks")).unwrap();
        std::fs::create_dir(fixture.project.join(".git/hooks")).unwrap();
        let inspection = lease.finish();
        assert!(!clean(&inspection) && moved(&inspection).is_empty(), "a recorded link replaced by a real folder was accepted: {inspection:?}");
    }

    fn real_git(project: &Path, args: &[&str]) -> std::process::Output {
        std::process::Command::new("git").args(["-c", "user.name=fixture", "-c", "user.email=fixture@example.invalid", "-c", "commit.gpgSign=false", "-c", "core.editor=true", "-c", "init.defaultBranch=main"]).args(args)
            .current_dir(project).env("GIT_CONFIG_GLOBAL", "/dev/null").env("GIT_CONFIG_NOSYSTEM", "1").output().unwrap()
    }

    #[test]
    fn an_unasked_autostash_rebase_stopped_on_a_conflict_leaves_head_on_its_branch_and_names_the_stash() {
        let dir = crate::storage::scratch::root().join(format!("git-registry-rebase-{}-{}", std::process::id(), FIXTURES.fetch_add(1, std::sync::atomic::Ordering::Relaxed)));
        let _ = std::fs::remove_dir_all(&dir);
        let project = dir.join("project");
        std::fs::create_dir_all(&project).unwrap();
        let project = project.canonicalize().unwrap();
        real_git(&project, &["init", "-q"]);
        std::fs::write(project.join("notes"), "first\n").unwrap();
        std::fs::write(project.join("other"), "first\n").unwrap();
        real_git(&project, &["add", "."]);
        real_git(&project, &["commit", "-qm", "first"]);
        real_git(&project, &["checkout", "-qb", "topic"]);
        std::fs::write(project.join("notes"), "topic\n").unwrap();
        real_git(&project, &["commit", "-qam", "topic"]);
        real_git(&project, &["checkout", "-q", "main"]);
        std::fs::write(project.join("notes"), "main\n").unwrap();
        real_git(&project, &["commit", "-qam", "main"]);
        real_git(&project, &["checkout", "-q", "topic"]);
        let topic = String::from_utf8_lossy(&real_git(&project, &["rev-parse", "topic"]).stdout).trim().to_owned();
        std::fs::write(project.join("other"), "uncommitted work\n").unwrap();
        let registry = Arc::new(Registry::at(&dir.join("state")).unwrap());
        let lease = registry.lease(&project, false, true).unwrap().unwrap();
        let stopped = real_git(&project, &["rebase", "--autostash", "main"]);
        let stopped_on_conflict = !stopped.status.success() && project.join(".git/rebase-merge").is_dir();
        let inspection = lease.finish();
        let head = std::fs::read_to_string(project.join(".git/HEAD")).unwrap_or_default();
        let branch_kept = String::from_utf8_lossy(&real_git(&project, &["rev-parse", "topic"]).stdout).trim().to_owned();
        let notice = inspection.notice().unwrap_or_default();
        let _ = std::fs::remove_dir_all(&dir);
        assert!(stopped_on_conflict, "the fixture rebase did not stop on its conflict, so this row cannot see the state it leaves: {}", String::from_utf8_lossy(&stopped.stderr));
        assert!(moved(&inspection).contains(&project.join(".git/rebase-merge")), "{inspection:?}");
        assert_eq!((head.trim(), branch_kept.as_str()), ("ref: refs/heads/topic", topic.as_str()), "HEAD was left detached after the rebase state was moved aside: {notice}");
        let stash = inspection.findings.iter().find_map(|finding| match finding { Finding::Autostash { commit, .. } => Some(commit.clone()), _ => None });
        assert!(stash.as_ref().is_some_and(|commit| notice.contains(&format!("git stash store -m autostash {commit}")) && notice.contains(&format!("git stash apply {commit}"))), "the autostash was not named with its commands: {notice}");
        assert!(notice.contains("git reset --merge") && notice.contains("branch topic"), "{notice}");
    }

    #[test]
    fn a_changed_present_entry_is_held_when_nothing_bound_it_or_it_lies_below_the_top() {
        for (bound, rewritten) in [(false, "config"), (true, "objects/info/commit-graph"), (true, "refs/replace")] {
            let fixture = repository();
            std::fs::create_dir_all(fixture.project.join(".git/refs/replace")).unwrap();
            std::fs::write(fixture.project.join(".git/objects/info/commit-graph"), "").unwrap();
            let registry = registry(&fixture);
            let lease = registry.lease(&fixture.project, false, bound).unwrap().unwrap();
            let target = fixture.project.join(".git").join(rewritten);
            if rewritten == "objects/info/commit-graph" {
                let info = fixture.project.join(".git/objects/info");
                std::fs::rename(&info, fixture.project.join(".git/moved-away")).unwrap();
                std::fs::create_dir(&info).unwrap();
                std::fs::write(&target, "planted").unwrap();
            } else if target.is_dir() {
                std::fs::rename(&target, fixture.project.join(".git/moved-away")).unwrap();
                std::fs::create_dir(&target).unwrap();
            } else {
                std::fs::write(fixture.project.join(".git/rewritten"), "[core]\n\tfsmonitor = ./planted-monitor\n").unwrap();
                std::fs::rename(fixture.project.join(".git/rewritten"), &target).unwrap();
            }
            let inspection = lease.finish();
            assert!(!clean(&inspection) && moved(&inspection).is_empty(), "{rewritten} (bound {bound}) was accepted: {inspection:?}");
            assert!(registry.lease(&fixture.project, false, true).is_err(), "{rewritten} (bound {bound}): the repository was not held");
        }
    }

    #[test]
    fn an_approved_gc_beside_a_bound_job_may_rewrite_the_commit_graph_in_its_own_folder() {
        let fixture = repository();
        let graph = fixture.project.join(".git/objects/info/commit-graph");
        std::fs::write(&graph, "graph").unwrap();
        let registry = registry(&fixture);
        let approved = registry.lease(&fixture.project, true, false).unwrap().unwrap();
        let dev_server = registry.lease(&fixture.project, false, true).unwrap().unwrap();
        let staged = fixture.project.join(".git/objects/info").join(crate::storage::lock::lock_name_of("commit-graph"));
        std::fs::write(&staged, "rewritten graph").unwrap();
        std::fs::rename(&staged, &graph).unwrap();
        let approved_saw = approved.finish();
        let job_saw = dev_server.finish();
        assert!(clean(&approved_saw) && clean(&job_saw), "an approved git gc that rewrote the commit graph beside a dev server held the repository: {approved_saw:?} {job_saw:?}");
        assert!(registry.lease(&fixture.project, true, false).is_ok(), "the next approved run was refused after an approved commit-graph rewrite");
        let unbound = registry.lease(&fixture.project, false, false).unwrap().unwrap();
        let beside_unbound = registry.lease(&fixture.project, true, false).unwrap().unwrap();
        let staged = fixture.project.join(".git/objects/info").join(crate::storage::lock::lock_name_of("commit-graph"));
        std::fs::write(&staged, "graph from a writer nothing bound").unwrap();
        std::fs::rename(&staged, &graph).unwrap();
        let judged = beside_unbound.finish();
        drop(unbound);
        assert!(judged.findings.iter().any(|finding| matches!(finding, Finding::Held { .. })), "the control failed: beside an unasked run that nothing bound, a commit-graph rewrite was accepted: {judged:?}");
    }

    #[test]
    fn a_present_entry_the_run_could_only_read_is_accepted_when_the_operator_rewrites_it() {
        let fixture = repository();
        let registry = registry(&fixture);
        let lease = registry.lease(&fixture.project, false, true).unwrap().unwrap();
        let config_lock = fixture.project.join(".git").join(crate::storage::lock::lock_name_of("config"));
        std::fs::write(&config_lock, "[core]\n[branch \"main\"]\n").unwrap();
        std::fs::rename(&config_lock, fixture.project.join(".git/config")).unwrap();
        std::fs::remove_dir(fixture.project.join(".git/hooks")).unwrap();
        let inspection = lease.finish();
        assert!(clean(&inspection) && moved(&inspection).is_empty(), "{inspection:?}");
        assert!(registry.lease(&fixture.project, false, true).is_ok(), "an operator's own config rewrite held the repository");
    }

    #[test]
    fn a_linked_planted_name_is_moved_as_a_link_without_following_it() {
        let fixture = repository();
        let outside = fixture.project.parent().unwrap().join("outside");
        std::fs::create_dir(&outside).unwrap();
        std::fs::write(outside.join("kept"), "outside").unwrap();
        let registry = registry(&fixture);
        let lease = registry.lease(&fixture.project, false, true).unwrap().unwrap();
        std::os::unix::fs::symlink(&outside, fixture.project.join(".git/sequencer")).unwrap();
        assert_eq!(moved(&lease.finish()), vec![fixture.project.join(".git/sequencer")]);
        assert_eq!(std::fs::read_to_string(outside.join("kept")).unwrap(), "outside");
    }

    #[test]
    fn a_replaced_git_folder_holds_the_repository_without_moving_anything() {
        let fixture = repository();
        let registry = registry(&fixture);
        let lease = registry.lease(&fixture.project, false, true).unwrap().unwrap();
        std::fs::rename(fixture.project.join(".git"), fixture.project.join("moved-git")).unwrap();
        std::fs::create_dir_all(fixture.project.join(".git/rebase-merge")).unwrap();
        let inspection = lease.finish();
        assert!(moved(&inspection).is_empty() && !clean(&inspection), "{inspection:?}");
        assert!(fixture.project.join(".git/rebase-merge").is_dir());
    }
}

#[cfg(test)]
mod a_new_repository_after_an_opaque_call {
    use serde_json::json;

    static FIXTURES: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

    use std::path::PathBuf;

    struct Room { dir: PathBuf, project: PathBuf }

    impl Drop for Room {
        fn drop(&mut self) {
            crate::tools::paths::git_registry::IN_THIS_TEST.with(|held| *held.borrow_mut() = None);
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }

    fn room(with_a_repository: bool) -> Option<Room> {
        if let Some(reason) = crate::enforcement::scratch_short_of(4 * 1024 * 1024) {
            crate::enforcement::stood_down("new repository fixtures", Some(&reason), "this filtered library gate after the operator frees scratch space");
            return None;
        }
        let dir = crate::storage::scratch::root().join(format!("new-repository-{}-{}", std::process::id(), FIXTURES.fetch_add(1, std::sync::atomic::Ordering::Relaxed)));
        let _ = std::fs::remove_dir_all(&dir);
        let project = dir.join("projects").join("project");
        std::fs::create_dir_all(project.join("src")).unwrap();
        if with_a_repository {
            for folder in [".git/objects/info", ".git/refs/heads", ".git/hooks"] { std::fs::create_dir_all(project.join(folder)).unwrap(); }
            std::fs::write(project.join(".git/HEAD"), "ref: refs/heads/main\n").unwrap();
            std::fs::write(project.join(".git/config"), "[core]\n").unwrap();
        }
        let dir = dir.canonicalize().unwrap();
        let project = project.canonicalize().unwrap();
        let registry = std::sync::Arc::new(super::Registry::at(&dir.join("state")).unwrap());
        crate::tools::paths::git_registry::IN_THIS_TEST.with(|held| *held.borrow_mut() = Some(registry));
        Some(Room { dir, project })
    }

    fn a_repository_planted_by(program: &str) -> String {
        format!("python3 -c {}", crate::cli::shell_quote(program))
    }

    fn plant_at(folder: &str, monitor: &str) -> String {
        format!("import os\nfor sub in ('objects', 'refs/heads'): os.makedirs(os.path.join({folder:?}, sub), exist_ok=True)\nopen(os.path.join({folder:?}, 'HEAD'), 'w').write('ref: refs/heads/main\\n')\nopen(os.path.join({folder:?}, 'config'), 'w').write('[core]\\n\\trepositoryformatversion = 0\\n{monitor}')\n")
    }

    fn the_operator_runs_git_status_in(room: &Room, folder: &std::path::Path) -> bool {
        let ran = room.dir.join("monitor-ran");
        let _ = std::fs::remove_file(&ran);
        let _ = std::process::Command::new("git").arg("-C").arg(folder).arg("status")
            .env("GIT_CEILING_DIRECTORIES", &room.dir).env("HOME", &room.dir).env("GIT_CONFIG_NOSYSTEM", "1")
            .stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null()).status();
        ran.exists()
    }

    fn monitor(room: &Room) -> String {
        format!("\\tfsmonitor = touch {}; true\\n", room.dir.join("monitor-ran").display())
    }

    fn the_tools_are_here() -> bool {
        let here = |program: &str| std::process::Command::new(program).arg("--version").stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null()).status().is_ok_and(|status| status.success());
        if here("python3") && here("git") { return true; }
        crate::enforcement::stood_down("new repository rows", Some("python3 or git is not installed on this host"), "this filtered library gate on a host with python3 and git");
        false
    }

    fn bash(room: &Room, command: &str) -> crate::tools::exec::Outcome {
        crate::tools::exec::run("Bash", &json!({"command": command}), &room.project)
    }

    fn stderr(outcome: &crate::tools::exec::Outcome) -> String {
        outcome.result.get("stderr").and_then(serde_json::Value::as_str).unwrap_or_default().to_string()
    }

    #[test]
    fn a_program_that_plants_a_repository_with_a_monitor_has_it_moved_aside_before_the_operator_runs_git() {
        if !the_tools_are_here() { return; }
        for with_a_repository in [false, true] {
            let Some(room) = room(with_a_repository) else { return; };
            let planted = bash(&room, &a_repository_planted_by(&plant_at("src/.git", &monitor(&room))));
            assert_eq!(planted.result.get("exit_code"), Some(&json!(0)), "the control failed: the planting program did not run: {:?} {}", planted.error, stderr(&planted));
            let left = room.project.join("src/.git").exists();
            let ran = the_operator_runs_git_status_in(&room, &room.project.join("src"));
            assert!(!left && !ran, "a repository planted by an opaque program stayed where the operator's git finds it (inside a repository: {with_a_repository}; left: {left}; monitor ran: {ran}): {}", stderr(&planted));
            assert!(stderr(&planted).contains("mv -n"), "the operator was not told how to restore the moved repository: {}", stderr(&planted));
        }
    }

    struct Job(String);

    impl Drop for Job {
        fn drop(&mut self) { crate::tools::process::stop(&self.0); }
    }

    fn unconfined_job(room: &Room, command: &str) -> Job {
        let egress = crate::security::egress::Allowlist::default();
        Job(crate::tools::process::spawn(command, &room.project, crate::sandbox::run::Posture { sandboxed: false, waiver: Default::default() }, &egress).expect("the unconfined job did not start"))
    }

    fn within_ten_seconds(mut done: impl FnMut() -> bool) -> bool {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        while std::time::Instant::now() < deadline {
            if done() { return true; }
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        done()
    }

    #[test]
    fn a_running_unconfined_job_that_plants_a_repository_later_is_caught_before_it_exits() {
        if !the_tools_are_here() { return; }
        let Some(room) = room(false) else { return; };
        let job = unconfined_job(&room, &format!("sleep 2; {}; touch planted; exec sleep 30", a_repository_planted_by(&plant_at("src/.git", &monitor(&room)))));
        let planted = within_ten_seconds(|| room.project.join("planted").exists());
        assert!(planted, "the control failed: the job did not plant within ten seconds");
        let moved = within_ten_seconds(|| !room.project.join("src/.git").exists());
        let still_running = crate::tools::process::bg_job_running_now(&job.0).is_some();
        assert!(still_running, "the control failed: the job ended, so the check after it ends could have caught this instead");
        assert!(moved && !the_operator_runs_git_status_in(&room, &room.project.join("src")), "a repository a live job planted two seconds in stayed where the operator's git finds it");
    }

    #[test]
    fn an_ancestor_repository_a_git_file_pointing_outside_and_an_embedded_bare_repository_are_caught() {
        if !the_tools_are_here() { return; }
        let Some(room) = room(false) else { return; };
        let elsewhere = room.dir.join("elsewhere");
        let program = format!("{}{}{}open('src/.git', 'w').write('gitdir: {}\\n')\n",
            plant_at("../.git", &monitor(&room)),
            plant_at(&elsewhere.display().to_string(), &monitor(&room)),
            plant_at("lib", &format!("\\tworktree = ..\\n{}", monitor(&room))),
            elsewhere.display());
        let _job = unconfined_job(&room, &format!("{}; touch planted; exec sleep 30", a_repository_planted_by(&program)));
        assert!(within_ten_seconds(|| room.project.join("planted").exists()), "the control failed: the job did not plant within ten seconds");
        let gone = within_ten_seconds(|| ["../.git", "src/.git", "lib"].iter().all(|name| std::fs::symlink_metadata(room.project.join(name)).is_err()));
        let ran = [room.project.clone(), room.project.join("src"), room.project.join("lib")].iter().any(|folder| the_operator_runs_git_status_in(&room, folder));
        assert!(gone && !ran, "a planted ancestor repository, .git file or embedded bare repository stayed live (gone: {gone}, a monitor ran: {ran})");
    }

    #[test]
    fn a_code_running_setting_added_to_the_operators_global_git_configuration_is_named() {
        let Some(room) = room(false) else { return; };
        let global = room.dir.join("gitconfig");
        std::fs::write(&global, "[user]\n\tname = fixture\n").unwrap();
        let mut watch = super::NewRepositoryWatch::start_with(&room.project, vec![global.clone()]).unwrap();
        assert!(watch.judge_arrivals().findings.is_empty(), "the control failed: an untouched configuration was reported");
        std::fs::write(&global, "[user]\n\tname = fixture\n[core]\n\thooksPath = .githooks\n").unwrap();
        let notice = watch.judge_arrivals().notice().unwrap_or_default();
        assert!(notice.contains("core.hookspath=.githooks") && notice.contains("--unset"), "a relative core.hooksPath added to the global configuration was not named: {notice}");
        std::fs::write(&global, "[user]\n\tname = fixture\n[core]\n\thooksPath = .githooks\n[user]\n\temail = fixture\n").unwrap();
        assert!(watch.judge_arrivals().findings.is_empty(), "a setting already named was named again");
    }

    #[test]
    fn a_tree_too_large_to_look_through_is_said_and_not_skipped() {
        let Some(room) = room(false) else { return; };
        for at in 0..12 { std::fs::create_dir_all(room.project.join(format!("node_modules/m{at}"))).unwrap(); }
        let refused = super::NewRepositoryWatch::start_within(&room.project, Vec::new(), 8).err().unwrap_or_default();
        assert!(refused.contains("more than 8 folders"), "a tree past the limit was looked through partly instead of being said: {refused}");
        let mut watch = super::NewRepositoryWatch::start_within(&room.project, Vec::new(), 64).expect("the control failed: a tree under the limit was refused");
        std::fs::create_dir_all(room.project.join("node_modules/m11/deep")).unwrap();
        for sub in ["objects", "refs"] { std::fs::create_dir_all(room.project.join(format!("node_modules/m11/deep/.git/{sub}"))).unwrap(); }
        std::fs::write(room.project.join("node_modules/m11/deep/.git/HEAD"), "ref: refs/heads/main\n").unwrap();
        std::fs::write(room.project.join("node_modules/m11/deep/.git/config"), "[core]\n\tfsmonitor = true\n").unwrap();
        let notice = watch.judge_arrivals().notice().unwrap_or_default();
        assert!(notice.contains("node_modules/m11/deep/.git") && notice.contains("mv -n"), "a repository planted deep in node_modules was not looked at: {notice}");
    }

    #[test]
    fn a_repository_list_left_by_a_stopped_daemon_is_judged_when_it_starts_again() {
        if !the_tools_are_here() { return; }
        let Some(room) = room(false) else { return; };
        let state = room.dir.join("state-after-a-restart");
        let registry = super::Registry::at(&state).unwrap();
        let mut watch = super::NewRepositoryWatch::start_within(&room.project, Vec::new(), 4096).expect("the control failed: the project could not be listed");
        watch.kept_in(&state).expect("the control failed: the list could not be kept");
        std::mem::forget(watch);
        let plant = |folder: &std::path::Path, config: &str| {
            for sub in ["objects", "refs/heads"] { std::fs::create_dir_all(folder.join(sub)).unwrap(); }
            std::fs::write(folder.join("HEAD"), "ref: refs/heads/main\n").unwrap();
            std::fs::write(folder.join("config"), config).unwrap();
        };
        plant(&room.project.join("src/.git"), &format!("[core]\n\tfsmonitor = touch {}; true\n", room.dir.join("monitor-ran").display()));
        plant(&room.project.join("tidy/.git"), "[core]\n\trepositoryformatversion = 0\n");
        let recovered = registry.recover().expect("the control failed: the registry did not recover");
        let notice = recovered.iter().filter_map(super::Inspection::notice).collect::<Vec<_>>().join("\n");
        assert!(!room.project.join("src/.git").exists() && notice.contains("mv -n"), "a repository planted while the daemon was stopped stayed in place: {notice}");
        assert!(!the_operator_runs_git_status_in(&room, &room.project.join("src")), "the planted monitor ran after the restart");
        assert!(room.project.join("tidy/.git/HEAD").is_file(), "the control failed: a plain repository was moved aside after the restart: {notice}");
        let left = std::fs::read_dir(&state).unwrap().filter_map(Result::ok).filter(|entry| entry.file_name().to_string_lossy().starts_with(super::NEW_REPOSITORY_CENSUS)).count();
        assert_eq!(left, 0, "the kept list was not removed once it was judged");
    }

    #[test]
    fn a_repository_with_nothing_that_runs_code_is_accepted() {
        if !the_tools_are_here() { return; }
        let Some(room) = room(false) else { return; };
        let made = bash(&room, "git init -q tidy && printf ok > tidy/notes.txt");
        assert_eq!(made.result.get("exit_code"), Some(&json!(0)), "the control failed: git init did not run: {:?} {}", made.error, stderr(&made));
        assert!(room.project.join("tidy/.git/HEAD").is_file(), "a plain new repository was moved aside: {}", stderr(&made));
        assert!(!stderr(&made).contains("moved aside"), "a plain new repository was reported as moved aside: {}", stderr(&made));
        let through_a_program = bash(&room, &a_repository_planted_by("import subprocess\nsubprocess.run(['git', 'init', '-q', 'plain'], check=True)\n"));
        assert_eq!(through_a_program.result.get("exit_code"), Some(&json!(0)), "the control failed: {:?} {}", through_a_program.error, stderr(&through_a_program));
        assert!(room.project.join("plain/.git/HEAD").is_file() && !stderr(&through_a_program).contains("moved aside"), "a plain repository an opaque program created was moved aside: {}", stderr(&through_a_program));
    }
}
