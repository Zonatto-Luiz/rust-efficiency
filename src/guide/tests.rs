use super::*;
use crate::init::{Agents, init};

fn temp_repo(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("rust-efficiency-guide-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

#[test]
fn main_text_carries_instructions_rules_and_topics() {
    let t = text(None).unwrap();
    assert!(t.starts_with(&format!("# rust-efficiency {}", env!("CARGO_PKG_VERSION"))), "{t}");
    assert!(t.contains("rust-efficiency verify --affected --strict"), "{t}");
    assert!(t.contains("fewer compile-fix rounds"), "{t}");
    assert!(t.contains("`fix-build`") && t.contains("`navigate`"), "{t}");
    assert!(!t.contains('\r'));
}

#[test]
fn every_topic_resolves_and_unknown_ones_list_the_choices() {
    for (name, _) in TOPICS {
        assert!(text(Some(name)).is_ok(), "{name}");
    }
    assert!(text(Some("fix-build")).unwrap().contains("Fix the first error only"));
    let err = text(Some("nope")).unwrap_err();
    assert!(err.contains("fix-build") && err.contains("navigate"), "{err}");
}

#[test]
fn drift_notice_is_silent_for_uninitialized_and_current_repos() {
    let root = temp_repo("drift");
    assert_eq!(drift_notice(&root), None, "never initialized");
    init(&root, Agents { copilot: true, claude: true, codex: true }, false, false).unwrap();
    assert_eq!(drift_notice(&root), None, "just initialized");

    std::fs::write(
        root.join(".claude/skills/rust-navigate/SKILL.md"),
        "---\nname: x\n---\n<!-- managed by rust-efficiency init -->\nold\n",
    )
    .unwrap();
    let notice = drift_notice(&root).expect("drift reported");
    assert!(notice.contains(".claude/skills/rust-navigate/SKILL.md") && notice.contains("rust-efficiency init"), "{notice}");
    std::fs::remove_dir_all(&root).unwrap();
}
