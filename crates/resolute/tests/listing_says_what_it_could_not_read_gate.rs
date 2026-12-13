mod common;

use common::Fixture;
use std::os::unix::fs::PermissionsExt;

struct Sealed {
    dir: std::path::PathBuf,
}

impl Sealed {
    fn over(dir: std::path::PathBuf) -> Sealed {
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::create_dir_all(dir.join("something")).unwrap();
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o000)).unwrap();
        let sealed = Sealed { dir };
        assert!(
            std::fs::read_dir(&sealed.dir).is_err(),
            "{} can still be listed with no permission on it, so this run cannot \
             put a listing in front of a directory it cannot read and every case \
             below would pass having measured nothing",
            sealed.dir.display()
        );
        sealed
    }
}

impl Drop for Sealed {
    fn drop(&mut self) {
        let _ = std::fs::set_permissions(&self.dir, std::fs::Permissions::from_mode(0o755));
    }
}

struct Listing {
    argv: &'static [&'static str],
    home: &'static str,
}

const LISTINGS: &[Listing] = &[
    Listing {
        argv: &["list"],
        home: "skills",
    },
    Listing {
        argv: &["list", "--type", "mode"],
        home: "modes",
    },
    Listing {
        argv: &["search", "anything"],
        home: "skills",
    },
    Listing {
        argv: &["team", "list"],
        home: "teams",
    },
    Listing {
        argv: &["plugins", "list"],
        home: "plugins",
    },
];

#[test]
fn a_listing_that_could_not_read_a_home_says_so_and_does_not_leave_clean() {
    let fixture = Fixture::new("unlistable-home");
    fixture.write_config("[model]\nbackend = \"custom\"\nid = \"test/model\"\n");

    for listing in LISTINGS {
        let _sealed = Sealed::over(fixture.home().join(listing.home));
        let run = fixture.cli(listing.argv);
        let said = run.all();
        assert!(
            said.contains("cannot be listed"),
            "`resolute {}` answered from a tree it could not read and said \
             nothing about it:\n{said}",
            listing.argv.join(" ")
        );
        assert_ne!(
            run.code(),
            0,
            "`resolute {}` could not read {} and still left clean, so nothing \
             calling it can tell:\n{said}",
            listing.argv.join(" "),
            listing.home
        );
    }
}

#[test]
fn control_a_listing_that_read_everything_leaves_clean_and_says_nothing() {
    let fixture = Fixture::new("listable-home");
    fixture.write_config("[model]\nbackend = \"custom\"\nid = \"test/model\"\n");

    for listing in LISTINGS {
        std::fs::create_dir_all(fixture.home().join(listing.home)).unwrap();
        let run = fixture.cli(listing.argv);
        let said = run.all();
        assert!(
            !said.contains("cannot be listed"),
            "`resolute {}` reported a home it could read as unreadable:\n{said}",
            listing.argv.join(" ")
        );
        assert_eq!(
            run.code(),
            0,
            "`resolute {}` read everything and did not leave clean:\n{said}",
            listing.argv.join(" ")
        );
    }
}
