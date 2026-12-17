use super::*;

#[test]
fn version_names_the_commit_when_known() {
    assert_eq!(version_string("0.2.1", Some("97a6435")), "0.2.1 (97a6435)");
}

#[test]
fn version_falls_back_to_the_package_version_without_git() {
    assert_eq!(version_string("0.2.1", None), "0.2.1");
    assert_eq!(version_string("0.2.1", Some("")), "0.2.1");
    assert_eq!(version_string("0.2.1", Some("  \n")), "0.2.1");
}

#[test]
fn commit_is_parsed_back_from_version_output() {
    assert_eq!(commit_of("0.2.1 (97a6435)"), Some("97a6435"));
    assert_eq!(commit_of("rust-efficiency 0.2.1 (97a6435)\n"), Some("97a6435"));
    assert_eq!(commit_of("0.2.1"), None);
    assert_eq!(commit_of("0.2.0"), None);
    assert_eq!(commit_of("0.2.1 (not-hex)"), None);
}

#[test]
fn short_and_full_hashes_match() {
    assert!(same_commit("97a6435f00d1e2b3c4d5e6f708192a3b4c5d6e7f", "97a6435"));
    assert!(same_commit("97A6435", "97a6435f"));
    assert!(!same_commit("64925e2aaaa", "97a6435"));
    assert!(!same_commit("", "97a6435"));
}

#[test]
fn this_build_reports_its_version_string() {
    let commit = Some(crate::COMMIT).filter(|c| !c.is_empty());
    assert_eq!(crate::VERSION, version_string(env!("CARGO_PKG_VERSION"), commit));
    assert_eq!(commit_of(crate::VERSION), commit);
}
