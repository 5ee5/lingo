//! Limits on guessing passwords and invite codes: how many logins and
//! registrations may fail per client address and per account.
//!
//! Each limit is a budget that refills steadily over `WINDOW`, so waiting
//! always helps, and refused attempts don't prolong the wait. That alone
//! would still let someone keep an account's budget empty by guessing without
//! end. So an address its owner has used lately (`known_addresses`) has a
//! budget for that account of its own, which nobody else can use up.
//!
//! Kept in memory: a restart refills every budget.

use crate::db::now_ms;
use crate::error::{AppError, AppResult};
use axum::http::StatusCode;
use ipnet::IpNet;
use sha2::{Digest, Sha256};
use sqlx::SqlitePool;
use std::collections::HashMap;
use std::net::IpAddr;
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// How long an empty budget takes to refill completely.
const WINDOW: Duration = Duration::from_secs(15 * 60);

/// How many budgets to keep before dropping the fullest.
const MAX_BUDGETS: usize = 100_000;

/// How long an address stays known after its owner last used it.
const KNOWN_MS: i64 = 90 * 86_400_000;

/// Names a budget. A hash, so that long emails don't take up memory.
type Key = [u8; 32];

/// A budget and its size; 0 means no limit.
pub type Limit = (Key, u32);

/// For each budget that isn't full, when it will be.
#[derive(Default)]
pub struct AuthLimits(Mutex<HashMap<Key, Instant>>);

fn key(parts: &[&str]) -> Key {
    Sha256::digest(parts.join("\n")).into()
}

/// What counts as one client: an IPv4 address, or an IPv6 /64, since a
/// single customer usually has at least that many addresses to choose from.
fn network(ip: IpAddr) -> String {
    match ip {
        IpAddr::V4(_) => ip.to_string(),
        IpAddr::V6(_) => IpNet::new(ip, 64).expect("valid prefix").trunc().to_string(),
    }
}

/// The limit on everything one address tries.
pub fn by_address(ip: IpAddr, limit: u32) -> Limit {
    (key(&["address", &network(ip)]), limit)
}

/// The limit on logins to one account, whether or not it exists. `known` is
/// whether `ip` is a known address of its owner.
pub fn by_login(email: &str, ip: IpAddr, known: bool, limit: u32) -> Limit {
    match known {
        true => (key(&["login from", &network(ip), email]), limit),
        false => (key(&["login", email]), limit),
    }
}

/// The limit on attempts to register one email address.
pub fn by_registration(email: &str, limit: u32) -> Limit {
    (key(&["register", email]), limit)
}

impl AuthLimits {
    /// Take one attempt from every budget, or refuse with 429 and take none
    /// if one of them is empty. Call it before checking the password, so that
    /// guesses sent at once can't slip past, and `give_back` if it was right.
    pub fn take(&self, limits: &[Limit]) -> AppResult<()> {
        self.take_at(limits, Instant::now()).map_err(|wait| {
            let minutes = wait.as_secs().div_ceil(60).max(1);
            let unit = if minutes == 1 { "minute" } else { "minutes" };
            AppError::new(
                StatusCode::TOO_MANY_REQUESTS,
                format!("Too many attempts. Try again in {minutes} {unit}."),
            )
        })
    }

    /// The error is how long until the attempt would be let through.
    fn take_at(&self, limits: &[Limit], now: Instant) -> Result<(), Duration> {
        let mut budgets = self.0.lock().unwrap_or_else(|e| e.into_inner());
        let mut taken = Vec::new();
        let mut wait = Duration::ZERO;
        for &(key, limit) in limits.iter().filter(|(_, limit)| *limit > 0) {
            let full_at = budgets.get(&key).map_or(now, |t| *t.max(&now)) + WINDOW / limit;
            wait = wait.max(full_at.duration_since(now).saturating_sub(WINDOW));
            taken.push((key, full_at));
        }
        if wait > Duration::ZERO {
            return Err(wait);
        }
        budgets.extend(taken);
        if budgets.len() > MAX_BUDGETS {
            shrink(&mut budgets, MAX_BUDGETS / 2, now);
        }
        Ok(())
    }

    pub fn give_back(&self, limits: &[Limit]) {
        let mut budgets = self.0.lock().unwrap_or_else(|e| e.into_inner());
        for (key, limit) in limits.iter().filter(|(_, limit)| *limit > 0) {
            if let Some(full_at) = budgets.get_mut(key)
                && let Some(earlier) = full_at.checked_sub(WINDOW / *limit)
            {
                *full_at = earlier;
            }
        }
    }
}

/// Forget full budgets, and then the fullest until at most `keep` are left.
fn shrink(budgets: &mut HashMap<Key, Instant>, keep: usize, now: Instant) {
    budgets.retain(|_, full_at| *full_at > now);
    if budgets.len() > keep {
        let mut times: Vec<Instant> = budgets.values().copied().collect();
        let (_, cutoff, _) = times.select_nth_unstable_by(keep, |a, b| b.cmp(a));
        let cutoff = *cutoff;
        budgets.retain(|_, full_at| *full_at > cutoff);
    }
}

fn address_hash(user_id: i64, ip: IpAddr) -> String {
    hex::encode(key(&["known", &user_id.to_string(), &network(ip)]))
}

/// Remember that the user's owner uses this address. Call it only for a
/// request that proved who it is from.
pub async fn remember_address(db: &SqlitePool, user_id: i64, ip: IpAddr) -> sqlx::Result<()> {
    let now = now_ms();
    sqlx::query("DELETE FROM known_addresses WHERE user_id = ? AND seen_at < ?")
        .bind(user_id)
        .bind(now - KNOWN_MS)
        .execute(db)
        .await?;
    sqlx::query(
        "INSERT INTO known_addresses (user_id, address_hash, seen_at) VALUES (?, ?, ?)
         ON CONFLICT(user_id, address_hash) DO UPDATE SET seen_at = excluded.seen_at",
    )
    .bind(user_id)
    .bind(address_hash(user_id, ip))
    .bind(now)
    .execute(db)
    .await?;
    Ok(())
}

pub async fn is_known_address(db: &SqlitePool, user_id: i64, ip: IpAddr) -> sqlx::Result<bool> {
    let seen: Option<i64> =
        sqlx::query_scalar("SELECT 1 FROM known_addresses WHERE user_id = ? AND address_hash = ? AND seen_at >= ?")
            .bind(user_id)
            .bind(address_hash(user_id, ip))
            .bind(now_ms() - KNOWN_MS)
            .fetch_optional(db)
            .await?;
    Ok(seen.is_some())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ip(s: &str) -> IpAddr {
        s.parse().unwrap()
    }

    #[test]
    fn a_budget_refills_steadily_and_refusals_cost_nothing() {
        let limits = AuthLimits::default();
        let limit = [by_registration("a@b", 3)];
        let start = Instant::now();
        for _ in 0..3 {
            limits.take_at(&limit, start).unwrap();
        }
        // Someone who keeps trying waits no longer than someone who doesn't.
        for s in 0..299 {
            let now = start + Duration::from_secs(s);
            assert_eq!(limits.take_at(&limit, now), Err(Duration::from_secs(300 - s)));
        }
        limits.take_at(&limit, start + Duration::from_secs(300)).unwrap();
        limits.take_at(&limit, start + Duration::from_secs(301)).unwrap_err();
        let later = start + 3 * WINDOW;
        for _ in 0..3 {
            limits.take_at(&limit, later).unwrap();
        }
        limits.take_at(&limit, later).unwrap_err();
    }

    #[test]
    fn an_attempt_takes_from_every_budget_or_from_none() {
        let limits = AuthLimits::default();
        let (account, address) = (by_registration("a@b", 1), by_address(ip("192.0.2.1"), 2));
        limits.take(&[account]).unwrap();
        for _ in 0..5 {
            limits.take(&[address, account]).unwrap_err();
        }
        limits.take(&[address]).unwrap();
        limits.take(&[address]).unwrap();
        let refused = limits.take(&[address]).unwrap_err();
        assert_eq!(refused.message, "Too many attempts. Try again in 8 minutes.");
        limits.give_back(&[address]);
        limits.take(&[address]).unwrap();
    }

    #[test]
    fn clients_are_told_apart_by_ipv4_address_or_ipv6_network() {
        assert_ne!(by_address(ip("192.0.2.1"), 1), by_address(ip("192.0.2.2"), 1));
        assert_eq!(by_address(ip("2001:db8::1"), 1), by_address(ip("2001:db8::ffff:2"), 1));
        assert_ne!(by_address(ip("2001:db8::1"), 1), by_address(ip("2001:db8:0:1::1"), 1));
    }

    #[test]
    fn memory_is_bounded_and_the_emptiest_budgets_are_kept() {
        let now = Instant::now();
        let mut budgets: HashMap<Key, Instant> = (0..100u32)
            .map(|i| (key(&[&i.to_string()]), now + Duration::from_secs(i as u64)))
            .collect();
        shrink(&mut budgets, 10, now);
        assert_eq!(budgets.len(), 10);
        assert!(budgets.contains_key(&key(&["99"])));
        assert!(!budgets.contains_key(&key(&["50"])));
    }
}
