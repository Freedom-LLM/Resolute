use resolute::security::signing::{self, PublicKey};
use std::io::Read;
use std::path::Path;

fn bounded(path: &Path, limit: u64) -> Result<Vec<u8>, String> {
    use std::os::unix::fs::OpenOptionsExt;
    let file = std::fs::OpenOptions::new().read(true).custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK).open(path).map_err(|why| why.to_string())?;
    if !file.metadata().map_err(|why| why.to_string())?.is_file() {
        return Err("The artifact or signature is not an ordinary file. Restore the publisher's files before retrying.".into());
    }
    let mut bytes = Vec::new();
    file.take(limit + 1).read_to_end(&mut bytes).map_err(|why| why.to_string())?;
    if bytes.len() as u64 > limit {
        return Err("The artifact or signature exceeds its size limit. Obtain bounded publisher files before retrying.".into());
    }
    Ok(bytes)
}

fn verify() -> Result<String, String> {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    if args.len() != 2 { return Err("usage: resolute-release-verifier <artifact> <signature>".into()); }
    let mut keys = Vec::new();
    for variable in ["RESOLUTE_MINISIGN_PREVIOUS_PUBKEYS", "RESOLUTE_MINISIGN_PUBKEY", "RESOLUTE_MINISIGN_NEXT_PUBKEY"] {
        if let Ok(value) = std::env::var(variable) { keys.extend(value.split_whitespace().map(str::to_string)); }
    }
    if keys.is_empty() { return Err("Set RESOLUTE_MINISIGN_PUBKEY to the trusted release public key before packaging.".into()); }
    let root = resolute::storage::Layout::of_this_operator();
    let policy = signing::keys_at(root.root(), &PublicKey::Ring { keys, records: Vec::new() })?;
    let bytes = bounded(Path::new(&args[0]), 512 * 1024 * 1024)?;
    let signature = String::from_utf8(bounded(Path::new(&args[1]), 64 * 1024)?).map_err(|why| why.to_string())?;
    let signer = signing::verified_key(&policy, &signature, &bytes)?;
    let policy = signing::with_signature_metadata(&policy, &signature)?;
    signing::remember_revocations(root.root(), &policy)?;
    Ok(signer)
}

fn main() -> std::process::ExitCode {
    match verify() {
        Ok(key) => { println!("Signature verified with trusted release key {key}."); std::process::ExitCode::SUCCESS }
        Err(why) => { eprintln!("{why}"); std::process::ExitCode::FAILURE }
    }
}
