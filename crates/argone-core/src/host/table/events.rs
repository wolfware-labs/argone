//! Find subscribers and deliver events from a running module.

use super::{Host, StartError, Table};
use crate::host::request::Caller;
use crate::host::{Call, RequestError};
use argone_policy::capability::Capability;
use argone_policy::chain::Chain;
use argone_policy::contract::ContractName;
use argone_policy::module::ModuleId;
use argone_policy::registry::{Cause, LoadId};
use std::collections::BTreeSet;
use std::sync::Arc;
use std::sync::atomic::Ordering;

impl Table {
    fn subscribers(&self, event: &ContractName) -> impl Iterator<Item = &ModuleId> {
        self.registry.available().filter(move |id| {
            self.entries
                .get(*id)
                .is_some_and(|entry| entry.file.manifest().subscriptions.contains(event))
        })
    }
}

impl Host {
    /// Each available subscriber starts its own chain. This makes no permission check.
    pub fn subscriptions(&self, event: &ContractName) -> Vec<Chain> {
        let table = self.0.table.lock().unwrap();
        table
            .subscribers(event)
            .map(|id| Chain::begin(table.entries[id].file.identity()))
            .collect()
    }

    fn prepare_event(
        &self,
        event: &ContractName,
        publisher: &ModuleId,
        load: LoadId,
        chain: &Chain,
        bytes: usize,
    ) -> Result<(Chain, BTreeSet<Capability>), RequestError> {
        let table = self.0.table.lock().unwrap();
        let entry = table.current(publisher, load)?;
        if bytes > self.0.limits.events.bytes_per_peer {
            return Err(RequestError::TooLarge);
        }
        let contract = entry
            .file
            .manifest()
            .events
            .iter()
            .find(|item| item.name == *event)
            .ok_or(RequestError::NotAllowed)?;
        let needed = contract
            .requires
            .union(&contract.reveals)
            .cloned()
            .collect();
        Ok((chain.pass_to(entry.file.identity()), needed))
    }

    /// Publish an event without waiting for the subscribers. Take the publisher,
    /// load and caller chain from the store. Run off the UI thread because
    /// this can read the grants file.
    ///
    /// The host adds the publisher to the chain if it is missing.
    /// Return [`RequestError::NotAllowed`] if the publisher did not declare
    /// the event or its chain fails the check for `requires` and `reveals`.
    /// Skip each subscriber whose own chain fails the same check without
    /// marking the event as missed.
    ///
    /// The host reads the flag for missed events when the delivery runs.
    /// The flag can therefore include an event published after this one.
    /// This is safe because the subscriber reads the current state.
    ///
    /// `call` runs once per delivery on the subscriber's thread. A panic in
    /// `call` ends that subscriber. A `call` that always panics ends every
    /// subscriber it reaches.
    pub fn publish(
        &self,
        event: &ContractName,
        publisher: &ModuleId,
        load: LoadId,
        chain: &Chain,
        bytes: usize,
        call: impl Fn(bool) -> Call<()> + Send + Sync + 'static,
    ) -> Result<(), RequestError> {
        self.publish_with(event, publisher, load, chain, bytes, || call)
    }

    pub(in crate::host) fn publish_with<C>(
        &self,
        event: &ContractName,
        publisher: &ModuleId,
        load: LoadId,
        chain: &Chain,
        bytes: usize,
        make_call: impl FnOnce() -> C,
    ) -> Result<(), RequestError>
    where
        C: Fn(bool) -> Call<()> + Send + Sync + 'static,
    {
        let (chain, needed) = self.prepare_event(event, publisher, load, chain, bytes)?;
        let allows = |chain: &Chain| self.access().check(chain, &needed).is_ok();
        if !allows(&chain) {
            return Err(RequestError::NotAllowed);
        }
        let allowed: BTreeSet<_> = self
            .subscriptions(event)
            .iter()
            .filter(|chain| allows(chain))
            .map(|chain| chain.modules()[0].id().clone())
            .collect();
        let mut table = self.0.table.lock().unwrap();
        table.current(publisher, load)?;
        let subscribers: Vec<_> = table
            .subscribers(event)
            .filter(|id| allowed.contains(id))
            .cloned()
            .collect();
        let mut deliveries = Vec::new();
        let mut failed = Vec::new();
        for id in subscribers {
            let entry = &table.entries[&id];
            let mark = entry.missed.clone();
            let Ok(permit) = entry.inbox.take(publisher.clone(), bytes) else {
                mark.store(true, Ordering::Relaxed);
                continue;
            };
            match self.reserve(&mut table, &id, Cause::Background, Some(&chain), permit) {
                Ok(delivery) => deliveries.push((delivery, mark)),
                Err(StartError::Request(RequestError::Busy)) => mark.store(true, Ordering::Relaxed),
                Err(StartError::Request(_)) => {}
                Err(StartError::Launch(error)) => failed.push((id, error)),
            }
        }
        drop(table);
        for (id, error) in failed {
            self.launch_failed(&id, error);
        }
        if deliveries.is_empty() {
            return Ok(());
        }
        let call = Arc::new(make_call());
        for (delivery, mark) in deliveries {
            let call = call.clone();
            let missed = mark.clone();
            drop(delivery.mailbox.deliver(
                delivery.request,
                delivery.chain,
                Box::new(move |cx, instance, caller| {
                    call(missed.swap(false, Ordering::Relaxed))(cx, instance, caller)
                }),
                Caller::Event(mark),
            ));
        }
        Ok(())
    }
}
