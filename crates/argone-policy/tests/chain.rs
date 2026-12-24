//! Check which modules a request passes through.

use argone_policy::chain::Chain;

#[test]
fn passing_on_leaves_the_sender_alone() {
    let sender = Chain::begin("terminal");
    let git = sender.pass_to("git");
    let history = sender.pass_to("history");
    assert_eq!(sender.modules(), ["terminal"]);
    assert_eq!(git.modules(), ["terminal", "git"]);
    assert_eq!(history.modules(), ["terminal", "history"]);
}

#[test]
fn holds_each_module_once() {
    let mut chain = Chain::begin("terminal");
    for _ in 0..1_000 {
        chain = chain.pass_to("git").pass_to("terminal");
    }
    assert_eq!(chain.modules(), ["terminal", "git"]);
}

#[test]
fn matches_ids_exactly() {
    let chain = Chain::begin("git")
        .pass_to("Git")
        .pass_to("git ")
        .pass_to("");
    assert_eq!(chain.modules(), ["git", "Git", "git ", ""]);
}
