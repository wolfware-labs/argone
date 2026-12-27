//! Check the byte limit shared by every account in a workbench.

use super::support::{Files, PING, peer, ping_call, wait, within};
use crate::host::permit::Budget;
use crate::host::{Allowance, Limits, Permit, Permits, RequestError};
use crate::host::{Host, Source, engine};
use std::collections::BTreeSet;
use std::sync::Barrier;
use std::thread;

const MIB: usize = 1 << 20;

fn accounts(count: usize, allowance: Allowance, budget: &Budget) -> Vec<Permits> {
    (0..count)
        .map(|_| Permits::new(allowance, budget))
        .collect()
}

#[test]
fn one_full_caller_costs_nobody_anything() {
    let limits = Limits::default();
    for count in [2, 11, 101] {
        let budget = Budget::new(limits.total_bytes, count);
        let accounts = accounts(count, limits.requests, &budget);
        let mut held = Vec::new();
        for caller in &accounts[..2] {
            for number in 0..4 {
                held.push(caller.take(peer(number), 32 * MIB).unwrap());
            }
            assert_eq!(caller.take(peer(4), 1).err(), Some(RequestError::Busy));
        }
    }
}

#[test]
fn every_caller_keeps_its_part() {
    let limits = Limits::default();
    for count in [11, 51, 101] {
        let budget = Budget::new(limits.total_bytes, count);
        let accounts = accounts(count, limits.requests, &budget);
        let part = limits.total_bytes / 2 / count;
        let mut held = Vec::new();
        let mut total = 0;
        let mut last = 0;
        for caller in accounts {
            held.push(caller.take(peer(0), part).unwrap());
            last = part;
            for number in 1..=128 {
                match caller.take(peer(number), MIB) {
                    Ok(permit) => held.push(permit),
                    Err(RequestError::Busy) => break,
                    Err(error) => panic!("{error}"),
                }
                last += MIB;
            }
            total += last;
        }
        assert!(
            total <= limits.total_bytes,
            "{count} accounts held {total} bytes"
        );
        assert!(limits.total_bytes - total < MIB);
        assert_eq!(last, part);
    }
}

#[test]
fn opening_an_account_while_the_pool_is_full_keeps_its_byte_cap() {
    let budget = Budget::new(40, 4);
    let limits = Limits::default().requests;
    let first = Permits::new(limits, &budget);
    let held = first.take(peer(0), 25).unwrap();
    let second = Permits::new(limits, &budget);
    assert_eq!(second.take(peer(0), 25).err(), Some(RequestError::Busy));
    assert_eq!(second.take(peer(0), 26).err(), Some(RequestError::TooLarge));
    drop(held);
    let _next = second.take(peer(0), 25).unwrap();
}

#[test]
fn a_full_budget_is_busy_and_an_answer_is_dropped() {
    let budget = Budget::new(40, 4);
    let callers = accounts(4, Limits::default().requests, &budget);
    let full = callers[0].take(peer(0), 25).unwrap();
    let mut waiting = callers[1].take(peer(0), 5).unwrap();
    assert_eq!(callers[1].take(peer(1), 1).err(), Some(RequestError::Busy));
    assert_eq!(waiting.grow(1), Err(RequestError::AnswerDropped));
    drop(full);
    let _next = callers[1].take(peer(1), 10).unwrap();
    assert_eq!(waiting.grow(10), Ok(()));
    assert_eq!(budget.remaining(), 0);
}

#[test]
fn all_bytes_come_back() {
    let mut seed = 0x51ed_729b_u64;
    let mut random = |limit: usize| {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        seed as usize % limit
    };
    const COUNT: usize = 8;
    const TOTAL: usize = 1024;
    const PART: usize = TOTAL / 2 / COUNT;
    let budget = Budget::new(TOTAL, COUNT);
    let callers = accounts(
        COUNT,
        Allowance {
            bytes: 256,
            bytes_per_peer: 128,
            ..Limits::default().requests
        },
        &budget,
    );
    let peers = [0, 1, 2, 3].map(peer);
    for _ in 0..300 {
        let mut live = Vec::<(usize, usize, Permit)>::new();
        let mut held = [0_usize; COUNT];
        for _ in 0..3000 {
            let amount = random(80);
            match random(3) {
                0 if !live.is_empty() => {
                    let index = random(live.len());
                    let (caller, bytes, _) = live.swap_remove(index);
                    held[caller] -= bytes;
                }
                1 if !live.is_empty() => {
                    let index = random(live.len());
                    let (caller, bytes, permit) = &mut live[index];
                    if permit.grow(amount).is_ok() {
                        held[*caller] += amount;
                        *bytes += amount;
                    }
                }
                _ => {
                    let caller = random(COUNT);
                    if let Ok(permit) =
                        callers[caller].take(peers[random(peers.len())].clone(), amount)
                    {
                        held[caller] += amount;
                        live.push((caller, amount, permit));
                    }
                }
            }
            let shared: usize = held.iter().map(|bytes| bytes.saturating_sub(PART)).sum();
            assert_eq!(budget.remaining() + shared, TOTAL / 2);
        }
        drop(live);
        assert_eq!(budget.remaining(), TOTAL / 2);
    }
}

#[test]
fn threads_share_one_total() {
    let budget = Budget::new(128, 8);
    let callers = accounts(8, Limits::default().requests, &budget);
    let start = Barrier::new(callers.len());
    within(move || {
        thread::scope(|scope| {
            for account in &callers {
                let start = &start;
                scope.spawn(move || {
                    start.wait();
                    for _ in 0..3000 {
                        let mut held = account.take(peer(0), 8).unwrap();
                        if let Err(error) = held.grow(32) {
                            assert_eq!(error, RequestError::AnswerDropped);
                        }
                    }
                });
            }
        })
    });
    assert_eq!(budget.remaining(), 64);
}

#[test]
fn a_request_that_can_never_fit_is_too_large() {
    for (count, max) in [(0, 40), (1, 40), (4, 25)] {
        let budget = Budget::new(40, count);
        let account = Permits::new(Limits::default().requests, &budget);
        assert_eq!(
            account.take(peer(0), max + 1).err(),
            Some(RequestError::TooLarge)
        );
        let _held = account.take(peer(0), max).unwrap();
        assert_eq!(account.take(peer(0), 1).err(), Some(RequestError::Busy));
    }
}

#[test]
fn disabled_modules_keep_their_part() {
    let mut files = Files::new();
    let id = files.add("active", PING);
    files.add("off", PING);
    files.add("idle", PING);
    let limits = Limits {
        total_bytes: 96,
        ..Limits::default()
    };
    let (host, errors) = Host::new(
        engine().unwrap(),
        files.paths.clone(),
        &BTreeSet::from([id.clone()]),
        limits,
        None,
        |_| Ok(()),
        |_, _| {},
    );
    assert!(errors.is_empty());
    // Four accounts each keep 12 bytes and share 48 more.
    assert_eq!(
        wait(host.request(&id, Source::User, 61, ping_call())),
        Err(RequestError::TooLarge)
    );
    assert!(host.running().is_empty());
    assert_eq!(
        wait(host.request(&id, Source::User, 56, ping_call())),
        Ok(42)
    );
}

#[test]
fn the_defaults_leave_room_for_two_full_accounts() {
    let limits = Limits::default();
    assert_eq!(limits.total_bytes, 512 * MIB);
    assert!(limits.total_bytes / 2 >= 2 * limits.requests.bytes);
    assert_eq!(limits.total_event_bytes, 128 * MIB);
    assert!(limits.total_event_bytes / 2 >= 2 * limits.events.bytes);
}
