//! Check which modules a request passes through.

use argone_policy::chain::Chain;
use argone_policy::module::{Identity, Owner};

fn argone(id: &str) -> Identity {
    Identity::new(id.parse().unwrap(), Owner::Argone).unwrap()
}

#[test]
fn passing_on_leaves_the_sender_alone() {
    let sender = Chain::begin(&argone("terminal"));
    let git = sender.pass_to(&argone("git"));
    let history = sender.pass_to(&argone("history"));
    assert_eq!(sender.modules(), [argone("terminal")]);
    assert_eq!(git.modules(), [argone("terminal"), argone("git")]);
    assert_eq!(history.modules(), [argone("terminal"), argone("history")]);
}

#[test]
fn holds_each_module_once() {
    let terminal = argone("terminal");
    let git = argone("git");
    let mut chain = Chain::begin(&terminal);
    for _ in 0..1_000 {
        chain = chain.pass_to(&git).pass_to(&terminal);
    }
    assert_eq!(chain.modules(), [terminal, git]);
}

#[test]
fn keeps_modules_with_one_id_and_two_owners_apart() {
    let first = Identity::new("dev.hello".parse().unwrap(), Owner::Content([1; 32])).unwrap();
    let second = Identity::new("dev.hello".parse().unwrap(), Owner::Content([2; 32])).unwrap();
    let chain = Chain::begin(&first).pass_to(&second).pass_to(&first);
    assert_eq!(chain.modules(), [first, second]);
}
