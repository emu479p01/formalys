//! One password check at a time for each lock key.
//!
//! A lock is read before the hash and a failure is written after it. A turn
//! holds both ends together, so the next request for the same key reads what
//! the one before it wrote. Different keys never wait for each other.
use super::crypto::{CryptoError, HASH_PER_CLIENT};
use std::{
    collections::HashMap,
    sync::{Arc, Mutex, MutexGuard, PoisonError},
};
use tokio::sync::OwnedMutexGuard;

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum GateKey {
    /// The sign-in lock: normalised email and client address.
    SignIn { email: String, source: String },
    /// The confirm lock: account and session.
    Confirm {
        account_id: i64,
        session_key: String,
    },
}

struct Slot {
    turn: Arc<tokio::sync::Mutex<()>>,
    /// The holder and the waiters.
    users: usize,
}

type Slots = Arc<Mutex<HashMap<GateKey, Slot>>>;

#[derive(Clone, Default)]
pub struct Gates(Slots);

fn lock(slots: &Slots) -> MutexGuard<'_, HashMap<GateKey, Slot>> {
    slots.lock().unwrap_or_else(PoisonError::into_inner)
}

/// A place in the map, given back also when the waiting request is dropped.
struct Place {
    slots: Slots,
    key: GateKey,
}

impl Drop for Place {
    fn drop(&mut self) {
        let mut slots = lock(&self.slots);
        if let Some(slot) = slots.get_mut(&self.key) {
            slot.users -= 1;
            if slot.users == 0 {
                slots.remove(&self.key);
            }
        }
    }
}

/// Fields drop in order: the turn ends before the place is given back.
pub struct Turn {
    _guard: OwnedMutexGuard<()>,
    _place: Place,
}

impl Gates {
    /// Waits for the key's turn. An error means too many requests already use
    /// this key; nothing was checked.
    pub async fn enter(&self, key: GateKey) -> Result<Turn, CryptoError> {
        let (turn, place) = {
            let mut slots = lock(&self.0);
            let slot = slots.entry(key.clone()).or_insert_with(|| Slot {
                turn: Arc::default(),
                users: 0,
            });
            if slot.users >= HASH_PER_CLIENT {
                return Err(CryptoError);
            }
            slot.users += 1;
            let place = Place {
                slots: self.0.clone(),
                key,
            };
            (slot.turn.clone(), place)
        };
        Ok(Turn {
            _guard: turn.lock_owned().await,
            _place: place,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    fn key(email: &str) -> GateKey {
        GateKey::SignIn {
            email: email.into(),
            source: "192.0.2.1".into(),
        }
    }

    async fn waits(gates: &Gates, key: GateKey) -> bool {
        tokio::time::timeout(Duration::from_millis(20), gates.enter(key))
            .await
            .is_err()
    }

    #[tokio::test]
    async fn one_key_takes_turns_and_leaves_nothing_behind() {
        let gates = Gates::default();
        let held = gates.enter(key("a@example.test")).await.ok().unwrap();
        // The dropped waiter gives its place back.
        assert!(waits(&gates, key("a@example.test")).await);
        assert_eq!(lock(&gates.0)[&key("a@example.test")].users, 1);
        assert!(!waits(&gates, key("b@example.test")).await);
        drop(held);
        assert!(lock(&gates.0).is_empty());
    }

    #[tokio::test]
    async fn one_key_has_a_bounded_queue() {
        let gates = Gates::default();
        let held = gates.enter(key("a@example.test")).await.ok().unwrap();
        let waiters: Vec<_> = (1..HASH_PER_CLIENT)
            .map(|_| {
                let gates = gates.clone();
                tokio::spawn(async move { gates.enter(key("a@example.test")).await.is_ok() })
            })
            .collect();
        tokio::time::sleep(Duration::from_millis(20)).await;
        assert!(gates.enter(key("a@example.test")).await.is_err());
        assert!(!waits(&gates, key("b@example.test")).await);
        drop(held);
        for waiter in waiters {
            assert!(waiter.await.unwrap());
        }
        assert!(lock(&gates.0).is_empty());
    }
}
