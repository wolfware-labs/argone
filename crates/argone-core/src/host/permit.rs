//! Reserve each caller's request and byte allowances until the host releases them.

use super::Allowance;
use std::collections::BTreeMap;
use std::fmt;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

/// Why a request could not start or produce an answer.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RequestError {
    /// No room for this request. Safe to try again later.
    Busy,
    /// The request cannot fit even by itself. Retry only with less data.
    TooLarge,
    /// The receiver never started the request. Safe to try again.
    Unavailable,
    /// The receiver stopped after starting work. Retrying could repeat it.
    Interrupted,
    /// The receiver answered, but the answer did not fit. Do not repeat it.
    AnswerDropped,
}

impl fmt::Display for RequestError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Busy => "the request could not start because there was no room",
            Self::TooLarge => "the request was too large to start",
            Self::Unavailable => "the receiver was unavailable and never started the request",
            Self::Interrupted => {
                "the receiver stopped after starting the request and may have made changes"
            }
            Self::AnswerDropped => "the receiver answered, but the answer did not fit",
        })
    }
}

impl std::error::Error for RequestError {}

/// Guaranteed bytes per account and a pool for the workbench.
pub(crate) struct Budget {
    part: usize,
    shared_size: usize,
    shared: Arc<AtomicUsize>,
}

impl Budget {
    /// Divide half into equal parts. All accounts share the rest.
    pub fn new(total: usize, accounts: usize) -> Self {
        let accounts = accounts.max(1);
        let part = total / 2 / accounts;
        let shared_size = total - part * accounts;
        Self {
            part,
            shared_size,
            shared: Arc::new(AtomicUsize::new(shared_size)),
        }
    }

    #[cfg(test)]
    pub fn remaining(&self) -> usize {
        self.shared.load(Ordering::Relaxed)
    }
}

/// One caller's allowance across all its receivers.
pub(crate) struct Permits<K>(Arc<Mutex<Account<K>>>);

struct Account<K> {
    limits: Allowance,
    part: usize,
    shared: Arc<AtomicUsize>,
    total: Usage,
    peers: BTreeMap<K, Usage>,
}

#[derive(Clone, Copy, Default)]
struct Usage {
    requests: usize,
    bytes: usize,
}

impl<K: Ord + Clone + Send + 'static> Permits<K> {
    pub fn new(mut limits: Allowance, budget: &Budget) -> Self {
        limits.bytes = limits.bytes.min(budget.part + budget.shared_size);
        Self(Arc::new(Mutex::new(Account {
            limits,
            part: budget.part,
            shared: budget.shared.clone(),
            total: Usage::default(),
            peers: BTreeMap::new(),
        })))
    }

    #[cfg(test)]
    pub(super) fn usage(&self) -> (usize, usize, usize) {
        let account = self.0.lock().unwrap();
        (
            account.total.requests,
            account.total.bytes,
            account.shared.load(Ordering::Relaxed),
        )
    }

    /// Include every string and list in the size of the request.
    pub fn take(&self, peer: K, bytes: usize) -> Result<Permit, RequestError> {
        let mut account = self.0.lock().unwrap();
        let limits = account.limits;
        if bytes > limits.bytes_per_peer || bytes > limits.bytes {
            return Err(RequestError::TooLarge);
        }
        let usage = account.peers.get(&peer).copied().unwrap_or_default();
        if usage.requests >= limits.requests_per_peer
            || account.total.requests >= limits.requests
            || !account.charge(usage, bytes)
        {
            return Err(RequestError::Busy);
        }
        let usage = account.peers.entry(peer.clone()).or_default();
        usage.requests += 1;
        usage.bytes += bytes;
        account.total.requests += 1;
        Ok(Permit(Box::new(Reservation {
            account: self.0.clone(),
            peer,
            bytes,
        })))
    }
}

impl<K> Account<K> {
    fn above_part(&self, bytes: usize) -> usize {
        bytes.saturating_sub(self.part)
    }

    fn charge(&mut self, peer: Usage, bytes: usize) -> bool {
        if bytes > self.limits.bytes_per_peer - peer.bytes
            || bytes > self.limits.bytes - self.total.bytes
        {
            return false;
        }
        let next = self.total.bytes + bytes;
        let extra = self.above_part(next) - self.above_part(self.total.bytes);
        // Only the count is shared. Each account's lock protects its own total.
        if extra > 0
            && self
                .shared
                .try_update(Ordering::Relaxed, Ordering::Relaxed, |free| {
                    free.checked_sub(extra)
                })
                .is_err()
        {
            return false;
        }
        self.total.bytes = next;
        true
    }

    fn release(&mut self, bytes: usize) {
        let next = self.total.bytes - bytes;
        let returned = self.above_part(self.total.bytes) - self.above_part(next);
        if returned > 0 {
            self.shared.fetch_add(returned, Ordering::Relaxed);
        }
        self.total.bytes = next;
    }
}

/// Held until the receiver's work ends and the answer is read or dropped.
pub(crate) struct Permit(Box<dyn Charge>);

impl Permit {
    /// Charge the answer to this request. Return [`RequestError::AnswerDropped`]
    /// if the answer would exceed the caller's remaining allowance.
    pub fn grow(&mut self, bytes: usize) -> Result<(), RequestError> {
        self.0.grow(bytes)
    }
}

trait Charge: Send {
    fn grow(&mut self, bytes: usize) -> Result<(), RequestError>;
}

struct Reservation<K: Ord> {
    account: Arc<Mutex<Account<K>>>,
    peer: K,
    bytes: usize,
}

impl<K: Ord + Send> Charge for Reservation<K> {
    fn grow(&mut self, bytes: usize) -> Result<(), RequestError> {
        let mut account = self.account.lock().unwrap();
        let usage = account.peers[&self.peer];
        if !account.charge(usage, bytes) {
            return Err(RequestError::AnswerDropped);
        }
        self.bytes += bytes;
        account.peers.get_mut(&self.peer).unwrap().bytes += bytes;
        Ok(())
    }
}

impl<K: Ord> Drop for Reservation<K> {
    fn drop(&mut self) {
        // A key comparison can panic in grow or here. Return shared bytes first.
        let mut account = self
            .account
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        account.release(self.bytes);
        let usage = account.peers.get_mut(&self.peer).unwrap();
        usage.requests -= 1;
        usage.bytes -= self.bytes;
        if usage.requests == 0 {
            account.peers.remove(&self.peer);
        }
        account.total.requests -= 1;
    }
}
