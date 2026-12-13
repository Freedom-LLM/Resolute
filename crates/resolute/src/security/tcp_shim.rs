pub fn run_tcp_shim(arguments: &[String]) -> Result<(), String> {
    let material = super::connect_adapter::from_environment()?;
    let family = std::env::var("RESOLUTE_TCP_FAMILY")
        .ok()
        .and_then(|value| match value.as_str() {
            "4" => Some(false),
            "6" => Some(true),
            _ => None,
        }).unwrap_or_else(|| material.authority.starts_with('['));
    let mut at = 0;
    let mut probe = false;
    let mut idle = None;
    while let Some(argument) = arguments.get(at) {
        match argument.as_str() {
            "-n"|"-v"=>{},
            "-z"=>probe=true,
            "-4" if !family=>{},
            "-6" if family=>{},
            "-w"=>{at+=1;let seconds=arguments.get(at).and_then(|word|word.parse::<u64>().ok()).filter(|seconds|(1..=3600).contains(seconds)).ok_or_else(||"The TCP idle timeout must be between 1 and 3600 seconds. The operator can approve a fresh plain nc call.".to_string())?;idle=Some(std::time::Duration::from_secs(seconds));},
            "--"=>{at+=1;break;},
            word if !word.starts_with('-')=>break,
            _=>return Err("The TCP adapter refuses listening, UDP and unsupported nc options. The operator can approve a fresh plain TCP client call.".into()),
        }
        at += 1;
    }
    let operands = &arguments[at..];
    if operands.len() != 2 {
        return Err("The TCP adapter needs one approved host and port. The operator can approve a fresh plain nc call.".into());
    }
    let host = super::private_egress::canonical_host(
        operands[0].trim_start_matches('[').trim_end_matches(']'),
    );
    let port=operands[1].parse::<u16>().ok().filter(|port|*port!=0).ok_or_else(||"The TCP port must be between 1 and 65535. The operator can approve a fresh plain TCP call.".to_string())?;
    let authority = if host.contains(':') {
        format!("[{host}]:{port}")
    } else {
        format!("{host}:{port}")
    };
    if authority != material.authority {
        return Err(format!(
            "The TCP call did not approve the second destination {authority}. The operator can approve that host and port in a fresh call."
        ));
    }
    let stream = material.connect_approved_door().map_err(|why| why.to_string())?;
    if probe {
        return Ok(());
    }
    super::connect_adapter::relay_stdio_with_idle(stream,idle).map_err(|_|"The approved TCP tunnel closed while relaying bytes. The operator can retry with a fresh approval.".into())
}
