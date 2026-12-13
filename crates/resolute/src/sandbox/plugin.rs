pub fn approved_plugin_confinement(manifest: &crate::plugin::manifest::Manifest) -> super::run::Confinement {
    use crate::plugin::manifest::NetAccess;
    let mut base = super::run::Confinement::standard();
    base.deny_subprocess = !manifest.permissions.exec_subprocess;
    match manifest.permissions.network {
        NetAccess::None => base.without_network(),
        NetAccess::Configured | NetAccess::Full => base,
    }
}

pub fn approved_plugin_egress(permissions: &crate::plugin::manifest::Permissions, session: &crate::security::egress::Allowlist) -> crate::security::egress::Allowlist {
    use crate::security::egress::{Allowlist, Rule};
    if permissions.network != crate::plugin::manifest::NetAccess::Configured {
        return session.clone();
    }
    let ports = if session.is_configured() { session.rules.iter().map(|rule| rule.port).collect::<std::collections::BTreeSet<_>>() }
        else { std::collections::BTreeSet::from([443]) };
    let mut entries = Vec::new();
    for domain in &permissions.network_domains {
        let candidates = if domain.contains(':') { vec![domain.clone()] }
            else { ports.iter().map(|port| format!("{domain}:{port}")).collect() };
        for entry in candidates {
            if Rule::parse(&entry).is_ok() { entries.push(entry); }
        }
    }
    let plugin = Allowlist::parse(&entries).unwrap_or_else(|_| Allowlist::nothing());
    session.intersect_destinations(&plugin)
}

#[cfg(test)]
mod tests {
    fn assert_plugin_boundary(session: &crate::security::egress::Allowlist, domains: Vec<String>) {
        use crate::security::{bridge, egress};
        let listed = egress::Allowlist::parse(&["api.example.org:443".into()]).unwrap();
        let control = crate::plugin::manifest::Permissions { network: crate::plugin::manifest::NetAccess::Configured, network_domains: vec!["api.example.org".into()], ..Default::default() };
        let allowed = super::approved_plugin_egress(&control, &listed);
        assert!(matches!(bridge::verdict(&allowed, "CONNECT api.example.org:443 HTTP/1.1"), bridge::Verdict::Forward(_)), "the overlapping plugin control did not forward");
        eprintln!("measured overlapping plugin CONNECT control: forwarded");
        let permissions = crate::plugin::manifest::Permissions { network_domains: domains, ..control };
        let denied = super::approved_plugin_egress(&permissions, session);
        assert!(matches!(bridge::verdict(&denied, "CONNECT api.example.org:443 HTTP/1.1"), bridge::Verdict::Refuse(_)), "an empty plugin intersection forwarded a CONNECT");
        eprintln!("measured empty/intersection plugin CONNECT policy: refused");
    }

    #[test]
    fn configured_plugin_egress_refuses_disjoint_domains() {
        let session = crate::security::egress::Allowlist::parse(&["api.example.org:443".into()]).unwrap();
        assert_plugin_boundary(&session, vec!["elsewhere.example".into()]);
    }

    #[test]
    fn configured_plugin_egress_refuses_empty_domains() {
        let session = crate::security::egress::Allowlist::parse(&["api.example.org:443".into()]).unwrap();
        assert_plugin_boundary(&session, Vec::new());
    }

    #[test]
    fn configured_plugin_egress_refuses_an_empty_session() {
        let session = crate::security::egress::Allowlist::parse(&[]).unwrap();
        assert_plugin_boundary(&session, vec!["api.example.org".into()]);
    }

    #[test]
    fn an_unconfigured_session_still_holds_a_plugin_to_its_domains() {
        use crate::security::{bridge, egress};
        let session = egress::from_config(&crate::config::from_str_for_test(""));
        let permissions = crate::plugin::manifest::Permissions { network: crate::plugin::manifest::NetAccess::Configured, network_domains: vec!["api.example.org".into()], ..Default::default() };
        let plugin = super::approved_plugin_egress(&permissions, &session);
        assert!(matches!(bridge::verdict(&plugin, "CONNECT api.example.org:443 HTTP/1.1"), bridge::Verdict::Forward(_)), "the declared-domain control did not forward");
        assert!(matches!(bridge::verdict(&plugin, "CONNECT elsewhere.example:443 HTTP/1.1"), bridge::Verdict::Refuse(_)), "the unconfigured session erased the plugin's domain boundary");
    }
}
