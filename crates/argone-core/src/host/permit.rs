//! Reserve each caller's request and byte allowances until the host releases them.

use super::Limits;
use std::collections::BTreeMap;
use std::fmt;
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

/// One caller's allowance across all its receivers.
pub(crate) struct Permits<K>(Arc<Mutex<Account<K>>>);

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
    /// Start a caller with its full allowance.
    pub fn new(limits: Limits) -> Self {
        Self(Arc::new(Mutex::new(Account {
            limits,
            total: Usage::default(),
            peers: BTreeMap::new(),
        })))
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
            || !account.fits(usage, bytes)
        {
            return Err(RequestError::Busy);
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
        if !account.fits(account.peers[&self.peer], bytes) {
            return Err(RequestError::AnswerDropped);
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
