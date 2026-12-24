use super::Limits;
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Refused {
    /// No room for this request. Safe to try again later.
    Busy,
    /// The request cannot fit even by itself. Retry only with less data.
    TooLarge,
    /// The receiver never started the request. Safe to try again.
    Unavailable,
    /// The receiver stopped after starting work. Retrying could repeat it.
    Interrupted,
    /// The work finished but its answer did not fit. Do not repeat it.
    AnswerDropped,
}

/// One caller's allowance across all its receivers.
pub struct Permits<K>(Arc<Mutex<Account<K>>>);

struct Account<K> {
    limits: Limits,
    total: Usage,
    peers: BTreeMap<K, Usage>,
}

#[derive(Clone, Copy, Default)]
struct Usage {
    requests: usize,
    bytes: usize,
}

impl<K: Ord + Clone + Send + 'static> Permits<K> {
    pub fn new(limits: Limits) -> Self {
        Self(Arc::new(Mutex::new(Account {
            limits,
            total: Usage::default(),
            peers: BTreeMap::new(),
        })))
    }

    /// Include every string and list in the size of the request.
    pub fn take(&self, peer: K, bytes: usize) -> Result<Permit, Refused> {
        let mut account = self.0.lock().unwrap();
        let limits = account.limits;
        if bytes > limits.bytes_per_peer || bytes > limits.bytes {
            return Err(Refused::TooLarge);
        }
        let usage = account.peers.get(&peer).copied().unwrap_or_default();
        if usage.requests >= limits.requests_per_peer
            || account.total.requests >= limits.requests
            || !account.fits(usage, bytes)
        {
            return Err(Refused::Busy);
        }
        let usage = account.peers.entry(peer.clone()).or_default();
        usage.requests += 1;
        usage.bytes += bytes;
        account.total.requests += 1;
        account.total.bytes += bytes;
        Ok(Permit(Box::new(Reservation {
            account: self.0.clone(),
            peer,
            bytes,
        })))
    }
}

impl<K> Account<K> {
    fn fits(&self, peer: Usage, bytes: usize) -> bool {
        bytes <= self.limits.bytes_per_peer - peer.bytes
            && bytes <= self.limits.bytes - self.total.bytes
    }
}

/// Held by the delivery, then by its unread answer.
pub struct Permit(Box<dyn Charge>);

impl Permit {
    pub fn grow(&mut self, bytes: usize) -> Result<(), Refused> {
        self.0.grow(bytes)
    }
}

trait Charge: Send {
    fn grow(&mut self, bytes: usize) -> Result<(), Refused>;
}

struct Reservation<K: Ord> {
    account: Arc<Mutex<Account<K>>>,
    peer: K,
    bytes: usize,
}

impl<K: Ord + Send> Charge for Reservation<K> {
    fn grow(&mut self, bytes: usize) -> Result<(), Refused> {
        let mut account = self.account.lock().unwrap();
        if !account.fits(account.peers[&self.peer], bytes) {
            return Err(Refused::AnswerDropped);
        }
        account.peers.get_mut(&self.peer).unwrap().bytes += bytes;
        account.total.bytes += bytes;
        self.bytes += bytes;
        Ok(())
    }
}

impl<K: Ord> Drop for Reservation<K> {
    fn drop(&mut self) {
        let mut account = self.account.lock().unwrap();
        let usage = account.peers.get_mut(&self.peer).unwrap();
        usage.requests -= 1;
        usage.bytes -= self.bytes;
        if usage.requests == 0 {
            account.peers.remove(&self.peer);
        }
        account.total.requests -= 1;
        account.total.bytes -= self.bytes;
    }
}
