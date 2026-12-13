use std::collections::HashMap;
use std::io::{self, Write};
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::sync::{
    Arc, Mutex, OnceLock, Weak,
    atomic::{AtomicBool, Ordering},
};

pub struct MaterialRoot(PathBuf);
impl MaterialRoot {
    pub fn create_material(layout: &crate::storage::Layout) -> io::Result<Self> {
        let base = layout.root().join("ssh-launch");
        std::fs::create_dir_all(&base)?;
        std::fs::set_permissions(&base, std::fs::Permissions::from_mode(0o700))?;
        let mut template = base.join("call-XXXXXX").as_os_str().as_bytes().to_vec();
        template.push(0);
        // SAFETY: the writable terminated template lives through atomic private-directory creation.
        if unsafe { libc::mkdtemp(template.as_mut_ptr().cast()) }.is_null() {
            return Err(io::Error::last_os_error());
        }
        template.pop();
        Ok(Self(PathBuf::from(std::ffi::OsString::from_vec(template))))
    }
    pub fn material_root(&self) -> &Path {
        &self.0
    }
    pub fn write_material_file(&self, name: &str, bytes: &[u8], executable: bool) -> io::Result<PathBuf> {
        let path = self.0.join(name);
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(if executable { 0o500 } else { 0o600 })
            .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC)
            .open(&path)?;
        file.write_all(bytes)?;
        file.flush()?;
        Ok(path)
    }
}
impl Drop for MaterialRoot {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

pub struct Context {
    pub layout: crate::storage::Layout,
    pub operator_home: PathBuf,
    #[cfg(test)]
    pub agent_candidates: Option<Vec<PathBuf>>,
    pub session_id: String,
    pub call_id: String,
    pub destination: super::super::private_egress::Destination,
    pub approved: Vec<String>,
    pub git_url: Option<String>,
    pub executable: PathBuf,
    pub wrapper: PathBuf,
    pub root: MaterialRoot,
    authority: Option<crate::tools::exec::WorkerAuthority>,
    ended: AtomicBool,
    channels: Mutex<Vec<Weak<AtomicBool>>>,
}
impl Context {
    pub fn call_is_live(&self) -> bool {
        self.authority
            .as_ref()
            .is_none_or(|authority| authority.still_valid())
            && !self.ended.load(Ordering::Acquire)
            && super::super::private_egress::session_may_lease(&self.layout, &self.session_id)
    }
    pub fn watch(&self, stopping: &Arc<AtomicBool>) -> io::Result<()> {
        let mut channels = self
            .channels
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        if !self.call_is_live() {
            return Err(io::Error::other(
                "The SSH approval has ended. The operator can approve a fresh call.",
            ));
        }
        channels.retain(|channel| channel.strong_count() != 0);
        if channels.len() >= 8 {
            return Err(io::Error::other(
                "This call already has too many SSH transports. The operator can finish it and approve a fresh call.",
            ));
        }
        channels.push(Arc::downgrade(stopping));
        Ok(())
    }
}
fn registrations() -> &'static Mutex<HashMap<String, Weak<Context>>> {
    static CALLS: OnceLock<Mutex<HashMap<String, Weak<Context>>>> = OnceLock::new();
    CALLS.get_or_init(Default::default)
}
fn capability_digest_key(token: &str) -> String {
    crate::events::log::sha256_hex(token.as_bytes())
}

thread_local! { static THIS_CALL:std::cell::RefCell<Option<Arc<Context>>>=const{std::cell::RefCell::new(None)}; }

pub struct Scope {
    key: String,
    context: Arc<Context>,
    previous: Option<Arc<Context>>,
}
impl Scope {
    pub fn register_approved_call(token: &str, context: Context) -> Self {
        let context = Arc::new(context);
        let key = capability_digest_key(token);
        registrations()
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .insert(key.clone(), Arc::downgrade(&context));
        let previous = THIS_CALL.with(|held| held.replace(Some(context.clone())));
        Self {
            key,
            context,
            previous,
        }
    }
    pub fn registered_context(&self) -> &Arc<Context> {
        &self.context
    }
}
impl Drop for Scope {
    fn drop(&mut self) {
        self.context.ended.store(true, Ordering::Release);
        for channel in self
            .context
            .channels
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .iter()
            .filter_map(Weak::upgrade)
        {
            channel.store(true, Ordering::Release);
        }
        registrations()
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .remove(&self.key);
        THIS_CALL.with(|held| held.replace(self.previous.take()));
    }
}

pub struct ApprovedCallGuard {
    key: String,
    pub context: Arc<Context>,
}
impl Drop for ApprovedCallGuard {
    fn drop(&mut self) {
        registrations()
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .remove(&self.key);
    }
}
pub fn inherit_approved_call(tool_token: &str, raw_token: &str) -> io::Result<ApprovedCallGuard> {
    if tool_token == raw_token {
        return Err(io::Error::other(
            "The SSH transport did not receive a separate raw capability. The operator must repair the Resolute installation before retrying.",
        ));
    }
    let mut registrations = registrations()
        .lock()
        .unwrap_or_else(|error| error.into_inner());
    let context=registrations.get(&capability_digest_key(tool_token)).and_then(Weak::upgrade).filter(|context|context.call_is_live()).ok_or_else(||io::Error::other("No live approved SSH call context exists. The operator can approve a fresh foreground SSH call."))?;
    let key = capability_digest_key(raw_token);
    if registrations.contains_key(&key) {
        return Err(io::Error::other(
            "The SSH raw capability is already in use. The operator can approve a fresh SSH call.",
        ));
    }
    registrations.insert(key.clone(), Arc::downgrade(&context));
    Ok(ApprovedCallGuard { key, context })
}
pub fn context_for_capability(token: &str) -> io::Result<Arc<Context>> {
    registrations().lock().unwrap_or_else(|error|error.into_inner()).get(&capability_digest_key(token)).and_then(Weak::upgrade).filter(|context|context.call_is_live()).ok_or_else(||io::Error::other("The SSH call context is no longer approved. The operator can approve a fresh foreground call."))
}
pub fn launcher_mount_authorized(path: &Path, access: crate::sandbox::spawn::Access) -> bool {
    access == crate::sandbox::spawn::Access::ReadOnly
        && THIS_CALL.with(|held| {
            held.borrow().as_ref().is_some_and(|context| {
                context.call_is_live() && (path == context.wrapper || path == context.executable)
            })
        })
}

pub fn prepare_context(
    words: &[String],
    destination: &super::super::private_egress::Destination,
    session: &crate::tools::exec::SessionContext<'_>,
    frozen: Option<&super::super::private_egress::ApprovedSsh>,
) -> io::Result<Context> {
    if frozen.is_some_and(|frozen| frozen.argv != words) {
        return Err(io::Error::other(
            "The SSH arguments changed after approval. The operator can approve the current command in a fresh call.",
        ));
    }
    let root = MaterialRoot::create_material(session.layout)?;
    #[cfg(test)]
    let executable=super::super::door_server::built_test_executable().ok_or_else(||io::Error::other("The SSH gate needs the built Resolute executable. The operator must build --bin resolute first."))?;
    #[cfg(not(test))]
    let executable = std::env::current_exe()?;
    let executable = executable.canonicalize()?;
    let script = format!(
        "#!/bin/sh\nexec {} {} \"$@\"\n",
        super::quote_transport_word(&executable.to_string_lossy()),
        if destination.transport == super::super::private_egress::Transport::Tcp {
            "__tcp"
        } else {
            "__ssh"
        }
    );
    let wrapper = root.write_material_file("ssh", script.as_bytes(), true)?;
    Ok(Context {
        layout: session.layout.clone(),
        operator_home: crate::sandbox::protected::operator_home().ok_or_else(||io::Error::other("The operator home is unavailable. The operator must repair the service account before retrying SSH."))?,
        #[cfg(test)]
        agent_candidates: None,
        session_id: session.session_id.into(),
        call_id: session.call_id.into(),
        destination: destination.clone(),
        approved: words.to_vec(),
        git_url: frozen.and_then(|frozen| frozen.git_url.clone()),
        executable,
        wrapper,
        root,
        authority: crate::tools::exec::WorkerAuthority::current(),
        ended: AtomicBool::new(false),
        channels: Mutex::new(Vec::new()),
    })
}

pub struct Launch {
    pub program: String,
    pub arguments: Vec<String>,
    _scope: Scope,
    _mounts: crate::sandbox::run::AdditionalMounts,
}

pub fn launch(
    words: &[String],
    destination: &super::super::private_egress::Destination,
    token: &str,
    session: &crate::tools::exec::SessionContext<'_>,
    frozen: Option<&super::super::private_egress::ApprovedSsh>,
) -> io::Result<Launch> {
    launch_prepared(Scope::register_approved_call(token, prepare_context(words, destination, session, frozen)?))
}

pub(super) fn launch_prepared(scope: Scope) -> io::Result<Launch> {
    let context = scope.registered_context();
    let words = &context.approved;
    let mounts = crate::sandbox::run::additional_mounts_for_this_call(
        [&context.executable, &context.wrapper]
            .into_iter()
            .map(|path| crate::sandbox::spawn::Mount {
                source: path.clone(),
                access: crate::sandbox::spawn::Access::ReadOnly,
                approved_roots: Vec::new(),
            })
            .collect(),
    );
    let command = super::quote_transport_word(&context.wrapper.to_string_lossy());
    let mut arguments = words[1..].to_vec();
    let program = match words[0].as_str() {
        "ssh" | "nc" => context.wrapper.to_string_lossy().into_owned(),
        "scp" => {
            arguments.splice(
                0..0,
                ["-S".into(), context.wrapper.to_string_lossy().into_owned()],
            );
            "/usr/bin/scp".into()
        }
        "sftp" => {
            arguments.splice(
                0..0,
                ["-S".into(), context.wrapper.to_string_lossy().into_owned()],
            );
            "/usr/bin/sftp".into()
        }
        "rsync" => {
            arguments.splice(0..0, ["-e".into(), command]);
            "/usr/bin/rsync".into()
        }
        "git" => {
            arguments = super::super::private_egress::git_launch_arguments(arguments, &command);
            "/usr/bin/git".into()
        }
        _ => {
            return Err(io::Error::other(
                "The SSH launcher does not recognize this client. The operator can approve a plain ssh, scp, sftp, rsync or git call.",
            ));
        }
    };
    Ok(Launch {
        program,
        arguments,
        _scope: scope,
        _mounts: mounts,
    })
}
