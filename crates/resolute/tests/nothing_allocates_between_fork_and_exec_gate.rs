use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::{AtomicI32, Ordering};

struct AllocatesOnlyInTheParent;

static PARENT: AtomicI32 = AtomicI32::new(0);

const ALLOCATED_AFTER_FORK: i32 = 86;

// SAFETY: every call is forwarded unchanged to the system allocator; the only
// addition is a getpid and, in a forked child, an _exit, neither of which
// touches the memory being managed.
unsafe impl GlobalAlloc for AllocatesOnlyInTheParent {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        watch();
        unsafe { System.alloc(layout) }
    }
    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        unsafe { System.dealloc(ptr, layout) }
    }
    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, size: usize) -> *mut u8 {
        watch();
        unsafe { System.realloc(ptr, layout, size) }
    }
}

fn watch() {
    // SAFETY: getpid cannot fail and takes no arguments.
    let me = unsafe { libc::getpid() };
    let parent = PARENT.load(Ordering::Relaxed);
    if parent == 0 {
        PARENT.store(me, Ordering::Relaxed);
    } else if parent != me {
        // SAFETY: _exit ends this forked child without running anything that
        // could take a lock the fork left held.
        unsafe { libc::_exit(ALLOCATED_AFTER_FORK) }
    }
}

#[global_allocator]
static WATCH: AllocatesOnlyInTheParent = AllocatesOnlyInTheParent;

#[test]
fn a_confined_tool_is_started_without_allocating_between_fork_and_exec() {
    let dir = resolute::storage::scratch::root().join(format!(
        "resolute-fork-alloc-{}",
        std::process::id()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    let ran = resolute::sandbox::run::confined(
        "/bin/sh",
        &["-c", "exit 7"],
        &dir,
        resolute::sandbox::run::Confinement::standard(),
        &Default::default(),
    );
    let _ = std::fs::remove_dir_all(&dir);
    let ran = ran.expect("the confined tool did not start");
    assert_ne!(
        ran.exit_code,
        Some(ALLOCATED_AFTER_FORK),
        "the child allocated between fork and exec, which can hang it on a lock \
         another thread held when the daemon forked"
    );
    assert_eq!(
        ran.exit_code,
        Some(7),
        "the tool did not run to its own exit, so this measured the setup and not \
         the tool: {:?}",
        ran.exit_code
    );
}

#[path = "common/enforcement.rs"]
mod enforcement;

#[test]
fn a_plugin_sandbox_is_entered_without_allocating_between_fork_and_exec() {
    if !resolute::sandbox::spawn::Sandbox::available() {
        enforcement::stood_down(
            "entering a plugin sandbox without allocating after fork",
            resolute::sandbox::spawn::unavailable_reason(),
            "this gate on a host that lets an unprivileged user create namespaces",
        );
        return;
    }
    let project = resolute::storage::scratch::root().join(format!(
        "resolute-fork-alloc-plugin-{}",
        std::process::id()
    ));
    std::fs::create_dir_all(&project).unwrap();
    let sandbox = resolute::sandbox::spawn::Sandbox::for_project(&project);
    let (mut command, newroot) = sandbox
        .command("/bin/sh", &["-c".to_string(), "exit 7".to_string()])
        .expect("the sandbox command could not be prepared");
    let status = command.status().expect("the sandboxed child did not start");
    resolute::sandbox::spawn::cleanup(&newroot);
    let _ = std::fs::remove_dir_all(&project);
    assert_ne!(
        status.code(),
        Some(ALLOCATED_AFTER_FORK),
        "entering the plugin sandbox allocated between fork and exec"
    );
    assert_eq!(status.code(), Some(7), "the sandboxed tool did not run to its own exit");
}
