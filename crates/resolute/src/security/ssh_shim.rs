pub fn run_ssh_shim(arguments: &[String]) -> Result<u8, String> {
    let material = super::connect_adapter::from_environment()?;
    let stream = material
        .connect_with_ssh(Some(arguments))
        .map_err(|why| why.to_string())?;
    let status = super::ssh_frames::relay_ssh_frames(stream).map_err(|_| "The SSH transport closed without a valid completion. The operator can approve a fresh SSH call after checking the remote command.".to_string())?;
    u8::try_from(status).map_err(|_| "The SSH transport returned an invalid status. The operator must repair the Resolute installation before retrying.".to_string())
}
