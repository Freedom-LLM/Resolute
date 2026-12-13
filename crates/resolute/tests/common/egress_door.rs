#[used]
#[unsafe(link_section = ".init_array")]
static DISPATCH: extern "C" fn(libc::c_int, *const *const libc::c_char) = dispatch;

extern "C" fn dispatch(argc: libc::c_int, argv: *const *const libc::c_char) {
    if argc != 2 { return; }
    // SAFETY: the Linux constructor receives the process's argc and argv, with argc entries.
    let verb = unsafe { std::ffi::CStr::from_ptr(*argv.add(1)) };
    if verb.to_bytes() != door_runtime::VERB.as_bytes() { return; }
    let status = match door_runtime::serve_from_descriptors() {
        Ok(()) => 0,
        Err(_) => 1,
    };
    std::process::exit(status);
}
