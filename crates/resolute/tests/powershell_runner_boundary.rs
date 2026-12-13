use resolute::sandbox::redaction::Redactor;
use resolute::security::{egress::Allowlist, injection::check_bash_in};

#[test]
fn literal_file_parameters_keep_the_runner_boundary() {
    let redactor = Redactor::new();
    let list = Allowlist::parse(&["example.com:443".into()]).unwrap();
    let command = "xargs -n1 pwsh.exe -File script.ps1";
    assert!(check_bash_in(command, &redactor, &list, None).is_none(), "fixed script runner control changed: {command}");
    for binary in ["pwsh", "powershell", "pwsh.exe", "powershell.exe", "PowerShell", "PwSh.ExE", "pwsh-preview", "PwSh-Preview.ExE", "PowerShell-7.5.ExE", "PwSh7", "powershell-preview", "PowerShell-Preview.EXE", "PWSH-7.4-STATIC.EXE", "powershell7-static"] {
        for tail in ["-File script.ps1", "-File script.ps1 -en prod", "-NoProfile -File script.ps1 -e data", "-File script.ps1 -EncodedCommand cHJpbnQ="] {
            let command = format!("xargs -n1 {binary} {tail}");
            let refusal = check_bash_in(&command, &redactor, &list, None);
            eprintln!("ROW {command:?} {refusal:?}");
            assert!(refusal.is_none(), "fixed script runner control changed: {command}");
        }
    }
}

#[test]
fn stdin_and_host_modes_keep_review() {
    let redactor = Redactor::new();
    let list = Allowlist::parse(&["example.com:443".into()]).unwrap();
    for binary in ["pwsh", "powershell", "pwsh.exe", "powershell.exe", "PowerShell", "PwSh.ExE", "pwsh-preview", "PwSh-Preview.ExE", "PowerShell-7.5.ExE", "PwSh7", "powershell-preview", "PowerShell-Preview.EXE", "PWSH-7.4-STATIC.EXE", "powershell7-static"] {
        for tail in ["", "-Command -", "-EncodedCommand cHJpbnQ=", "-unknown value", "-File -", "-File", "-File $script", "-File script{}.ps1"] {
            let command = format!("xargs -I{{}} {binary} {tail}");
            let refusal = check_bash_in(&command, &redactor, &list, None);
            eprintln!("ROW {command:?} {refusal:?}");
            assert!(refusal.is_some(), "unseen runner code was accepted: {command}");
        }
    }
}

#[test]
fn unrelated_names_and_printed_data_keep_their_floor() {
    let redactor = Redactor::new();
    let list = Allowlist::parse(&["example.com:443".into()]).unwrap();
    for command in ["printf '%s' 'pwsh.exe -EncodedCommand data'", "xargs -n1 pwsh-helper -File script.ps1", "xargs -n1 pwsh.exe.exe -File script.ps1", "xargs -n1 python3 script.py", "xargs -n1 Rscript analysis.R"] {
        assert!(check_bash_in(command, &redactor, &list, None).is_none(), "{command}");
    }
}
