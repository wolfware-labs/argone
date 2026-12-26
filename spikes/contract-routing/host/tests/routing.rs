//! Check contract routing between two stores.

use contract_routing_host::Core;

#[test]
fn routes_a_call_it_has_no_types_for() {
    let guest = env!("CONTRACT_ROUTING_GUEST");
    let core = Core::load(guest, guest).unwrap();
    assert_eq!(core.scenario("find").unwrap(), "42:rust:one,two");
    assert_eq!(core.calls(), 1);
}
