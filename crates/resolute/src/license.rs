pub const SPDX: &str = "AGPL-3.0-only";

pub const RELEASE_URL: Option<&str> = None;

pub fn source_archive() -> String {
    format!("resolute-{}-source.tar.gz", env!("CARGO_PKG_VERSION"))
}

pub fn where_the_source_is() -> String {
    match RELEASE_URL {
        Some(url) => format!("{}/{}", url.trim_end_matches('/'), source_archive()),
        None => source_archive(),
    }
}

pub fn source_offer() -> String {
    format!(
        "Resolute is free software under the GNU Affero General Public License v3. Its \
         complete source is {}, published beside every release of this program, and you may \
         have it, change it and share it under that license.",
        where_the_source_is()
    )
}

pub fn offer_json() -> serde_json::Value {
    serde_json::json!({
        "license": SPDX,
        "source": where_the_source_is(),
        "offer": source_offer(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_offer_names_the_license_and_the_archive_of_this_version() {
        let offer = source_offer();
        assert!(offer.contains("Affero General Public License v3"), "{offer}");
        assert!(offer.contains(&format!("resolute-{}-source.tar.gz", env!("CARGO_PKG_VERSION"))), "{offer}");
        assert_eq!(offer_json()["license"], SPDX);
        assert_eq!(offer_json()["source"], where_the_source_is());
    }
}
