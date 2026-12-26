#![doc = include_str!("../README.md")]
#![forbid(unsafe_code)]

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

/// A named quantity of an account: `stored_bytes`, `transfer_bytes`, `class_b_calls`, ...
pub type Dim = String;
/// Amounts per dimension.
pub type Amounts = BTreeMap<Dim, u64>;

/// The billing window of a dimension. `Total` never resets (stored bytes).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Window {
    Total,
    Day,
    Month,
}

/// The declared limits of one dimension.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DimConfig {
    /// The line that must never be passed.
    pub limit: u64,
    /// Kept free below the limit (`ceiling = limit - reserve`).
    pub reserve: u64,
    pub window: Window,
}

impl DimConfig {
    pub fn ceiling(&self) -> u64 {
        self.limit.saturating_sub(self.reserve)
    }
}

/// How the evictable garbage of an account is described to the planner: one step, its dimension, its bytes.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Evictable {
    pub step: String,
    pub dim: Dim,
    pub amount: u64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AccountConfig {
    pub name: String,
    /// The one writer of this account.
    pub holder: String,
    pub dims: BTreeMap<Dim, DimConfig>,
    /// Relative difference of `reconcile` that is still `Ok` (per mille).
    pub tolerance_permille: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refusal {
    /// A windowed (call/transfer) dimension is used up for this window.
    OverCallWindow,
    /// Admission is closed (a reconcile mismatch or an explicit hold).
    AdmissionClosed,
    /// The request alone is larger than the ceiling can ever hold.
    LargerThanBox,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Reserve {
    Granted {
        id: u64,
        expires_at: i64,
    },
    /// The key already holds a live reservation (an idempotent retry). It authorises nothing new: the holder
    /// must not start a second write for it.
    Existing {
        id: u64,
        expires_at: i64,
    },
    NeedsEviction {
        short_by: Amounts,
        plan: Vec<String>,
    },
    Refused(Refusal),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Reconcile {
    Ok,
    Mismatch { delta: BTreeMap<Dim, i64> },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Balance {
    pub limit: u64,
    pub ceiling: u64,
    pub committed: u64,
    pub reserved: u64,
    /// Expired reservations whose write may have landed; counted against the ceiling until `settle`.
    pub unsettled: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Error {
    UnknownAccount,
    UnknownReservation,
    WrongHolder,
    /// `commit` asked for more than was reserved in a dimension.
    OverCommit,
    ReserveAboveLimit,
    /// An amount names a dimension the account does not declare.
    UnknownDimension,
    /// The key already holds a live reservation with other amounts.
    KeyConflict,
    /// `reserve_maintenance` named a dimension that is not declared as a maintenance dimension.
    NotMaintenance,
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let s = match self {
            Error::UnknownAccount => "unknown account",
            Error::UnknownReservation => "unknown or expired reservation",
            Error::WrongHolder => "the account has another holder",
            Error::OverCommit => "commit exceeds the reservation",
            Error::ReserveAboveLimit => "reserve exceeds the limit",
            Error::UnknownDimension => "the account does not declare this dimension",
            Error::KeyConflict => "the key holds a live reservation with other amounts",
            Error::NotMaintenance => "the dimension is not a maintenance dimension",
        };
        f.write_str(s)
    }
}

impl std::error::Error for Error {}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct Reservation {
    account: String,
    holder: String,
    key: String,
    amounts: Amounts,
    /// Only used by the eviction plan; it never changes whether a grant is given.
    priority: u8,
    expires_at: i64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct Account {
    config: AccountConfig,
    committed: BTreeMap<Dim, u64>,
    /// Start (UTC seconds) of the window the `committed` of a windowed dimension belongs to.
    window_start: BTreeMap<Dim, i64>,
    /// The manual hold (`set_closed`). Serialised under its old name, so older state files load unchanged.
    closed: bool,
    /// Closed by a reconcile mismatch; cleared only by `reopen_with` / `clear_mismatch`.
    #[serde(default)]
    closed_mismatch: bool,
    /// Closed by the executor withholding grants; cleared only by `set_withheld(false)`.
    #[serde(default)]
    closed_withheld: bool,
    evictable: Vec<Evictable>,
    #[serde(default)]
    audit: Vec<AuditEntry>,
    /// Entries kept in `audit`; `None` = `AUDIT_CAP`. 0 keeps none (the holder logs on its own).
    #[serde(default)]
    audit_cap: Option<usize>,
    /// Dimensions `reserve_maintenance` may use while admission is closed (the account's own listing/reconcile calls).
    #[serde(default)]
    maintenance_dims: Vec<Dim>,
}

/// Why admission is closed; each reason is cleared on its own.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Closure {
    pub mismatch: bool,
    pub withheld: bool,
    pub manual: bool,
}

/// How an unsettled (expired) reservation turned out.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Settle {
    /// The write landed: book these amounts as committed.
    Charged(Amounts),
    /// The write did not happen: forget the reservation.
    Void,
}

/// An expired reservation whose outcome is not yet known.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Unsettled {
    pub id: u64,
    pub account: String,
    pub key: String,
    pub amounts: Amounts,
    pub expired_at: i64,
}

/// What an audited entry did.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum AuditKind {
    /// Bytes/units freed by a delete (`free`).
    Free,
    /// Use charged without a live reservation (`charge`).
    Charge,
    /// A reservation expired unsettled (kept in `unsettled` until `settle`).
    Expired,
}

/// One audited change of the committed amounts that did not go through a reservation.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AuditEntry {
    pub at: i64,
    pub kind: AuditKind,
    pub holder: String,
    pub key: String,
    pub amounts: Amounts,
}

/// The audit log of an account keeps this many entries (oldest dropped).
pub const AUDIT_CAP: usize = 10_000;

/// The ledger. Serialisable as a whole.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Ledger {
    accounts: BTreeMap<String, Account>,
    reservations: BTreeMap<u64, Reservation>,
    /// Reservations that expired unsettled: the write behind them may have landed.
    #[serde(default)]
    unsettled: BTreeMap<u64, Reservation>,
    next_id: u64,
}

fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146097 + doe - 719468
}

fn civil_from_days(z: i64) -> (i64, i64, i64) {
    let z = z + 719468;
    let era = if z >= 0 { z } else { z - 146096 } / 146097;
    let doe = z - era * 146097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    (if m <= 2 { y + 1 } else { y }, m, d)
}

/// Start (UTC seconds) of the window containing `now`.
pub fn window_start(window: Window, now: i64) -> i64 {
    match window {
        Window::Total => 0,
        Window::Day => now.div_euclid(86_400) * 86_400,
        Window::Month => {
            let (y, m, _) = civil_from_days(now.div_euclid(86_400));
            days_from_civil(y, m, 1) * 86_400
        }
    }
}

impl Ledger {
    pub fn new() -> Self {
        Self::default()
    }

    /// Declares (or replaces the limits of) an account. Committed amounts of an existing account are kept.
    pub fn add_account(&mut self, config: AccountConfig) -> Result<(), Error> {
        if config.dims.values().any(|d| d.reserve > d.limit) {
            return Err(Error::ReserveAboveLimit);
        }
        match self.accounts.get_mut(&config.name) {
            Some(a) => a.config = config,
            None => {
                self.accounts.insert(
                    config.name.clone(),
                    Account {
                        config,
                        committed: BTreeMap::new(),
                        window_start: BTreeMap::new(),
                        closed: false,
                        closed_mismatch: false,
                        closed_withheld: false,
                        evictable: Vec::new(),
                        audit: Vec::new(),
                        audit_cap: None,
                        maintenance_dims: Vec::new(),
                    },
                );
            }
        }
        Ok(())
    }

    /// Tells the ledger which garbage could be freed in an account (for `NeedsEviction` plans).
    pub fn set_evictable(&mut self, account: &str, evictable: Vec<Evictable>) -> Result<(), Error> {
        self.accounts
            .get_mut(account)
            .ok_or(Error::UnknownAccount)?
            .evictable = evictable;
        Ok(())
    }

    fn roll(&mut self, account: &str, now: i64) {
        let Some(a) = self.accounts.get_mut(account) else {
            return;
        };
        for (dim, cfg) in &a.config.dims {
            if cfg.window == Window::Total {
                continue;
            }
            let start = window_start(cfg.window, now);
            if a.window_start.get(dim).copied() != Some(start) {
                a.window_start.insert(dim.clone(), start);
                a.committed.insert(dim.clone(), 0);
            }
        }
    }

    /// Moves expired reservations to `unsettled` with an audit entry: the write behind one may have landed, so its
    /// amounts keep counting against the ceiling until `settle` resolves it.
    fn drop_expired(&mut self, now: i64) {
        let expired: Vec<u64> = self
            .reservations
            .iter()
            .filter(|(_, r)| r.expires_at <= now)
            .map(|(id, _)| *id)
            .collect();
        for id in expired {
            if let Some(r) = self.reservations.remove(&id) {
                if let Some(a) = self.accounts.get_mut(&r.account) {
                    Self::push_audit(
                        a,
                        AuditEntry {
                            at: now,
                            kind: AuditKind::Expired,
                            holder: r.holder.clone(),
                            key: r.key.clone(),
                            amounts: r.amounts.clone(),
                        },
                    );
                }
                self.unsettled.insert(id, r);
            }
        }
    }

    fn unsettled_sum(&self, account: &str, dim: &str) -> u64 {
        self.unsettled
            .values()
            .filter(|r| r.account == account)
            .map(|r| r.amounts.get(dim).copied().unwrap_or(0))
            .sum()
    }

    /// Expired reservations of an account whose outcome is unknown, oldest id first.
    pub fn unsettled(&self, account: &str) -> Vec<Unsettled> {
        self.unsettled
            .iter()
            .filter(|(_, r)| r.account == account)
            .map(|(id, r)| Unsettled {
                id: *id,
                account: r.account.clone(),
                key: r.key.clone(),
                amounts: r.amounts.clone(),
                expired_at: r.expires_at,
            })
            .collect()
    }

    /// Resolves an unsettled reservation: `Charged(actual)` books what landed (like `charge`), `Void` forgets it.
    pub fn settle(&mut self, id: u64, outcome: Settle, now: i64) -> Result<(), Error> {
        self.drop_expired(now);
        let r = self
            .unsettled
            .get(&id)
            .ok_or(Error::UnknownReservation)?
            .clone();
        if let Settle::Charged(actual) = outcome {
            self.charge(&r.account, &r.holder, &r.key, &actual, now)?;
        }
        self.unsettled.remove(&id);
        Ok(())
    }

    fn reserved_sum(&self, account: &str, dim: &str) -> u64 {
        self.reservations
            .values()
            .filter(|r| r.account == account)
            .map(|r| r.amounts.get(dim).copied().unwrap_or(0))
            .sum()
    }

    /// Asks for `amounts`. Grants only if `committed + reserved + amount <= ceiling` in every dimension.
    #[allow(clippy::too_many_arguments)]
    pub fn reserve(
        &mut self,
        account: &str,
        holder: &str,
        key: &str,
        amounts: &Amounts,
        priority: u8,
        now: i64,
        ttl_secs: i64,
    ) -> Result<Reserve, Error> {
        self.reserve_inner(
            account, holder, key, amounts, priority, now, ttl_secs, false,
        )
    }

    /// Declares which dimensions the account's own maintenance calls (a reconcile listing) use; see `reserve_maintenance`.
    pub fn set_maintenance_dims(&mut self, account: &str, dims: Vec<Dim>) -> Result<(), Error> {
        self.accounts
            .get_mut(account)
            .ok_or(Error::UnknownAccount)?
            .maintenance_dims = dims;
        Ok(())
    }

    /// Like `reserve`, but admission closure (mismatch, withhold, manual) does not refuse it, so the holder can list
    /// the account again to prove it healthy. Only dimensions declared by `set_maintenance_dims` are allowed
    /// (`Err(NotMaintenance)` otherwise), and the call windows and the ceiling still bind. Priority is 0.
    pub fn reserve_maintenance(
        &mut self,
        account: &str,
        holder: &str,
        key: &str,
        amounts: &Amounts,
        now: i64,
        ttl_secs: i64,
    ) -> Result<Reserve, Error> {
        self.drop_expired(now);
        let a = self.accounts.get(account).ok_or(Error::UnknownAccount)?;
        if a.config.holder != holder {
            return Err(Error::WrongHolder);
        }
        if amounts.keys().any(|d| !a.maintenance_dims.contains(d)) {
            return Err(Error::NotMaintenance);
        }
        self.reserve_inner(account, holder, key, amounts, 0, now, ttl_secs, true)
    }

    /// Sets how many audit entries an account keeps (default `AUDIT_CAP`; 0 keeps none).
    pub fn set_audit_cap(&mut self, account: &str, cap: usize) -> Result<(), Error> {
        let a = self
            .accounts
            .get_mut(account)
            .ok_or(Error::UnknownAccount)?;
        a.audit_cap = Some(cap);
        if a.audit.len() > cap {
            let drop = a.audit.len() - cap;
            a.audit.drain(..drop);
        }
        Ok(())
    }

    /// Takes the audit entries out of the ledger (oldest first) so the holder can append them to its own log and
    /// the serialised snapshot stays small.
    pub fn drain_audit(&mut self, account: &str) -> Result<Vec<AuditEntry>, Error> {
        Ok(std::mem::take(
            &mut self
                .accounts
                .get_mut(account)
                .ok_or(Error::UnknownAccount)?
                .audit,
        ))
    }

    #[allow(clippy::too_many_arguments)]
    fn reserve_inner(
        &mut self,
        account: &str,
        holder: &str,
        key: &str,
        amounts: &Amounts,
        priority: u8,
        now: i64,
        ttl_secs: i64,
        maintenance: bool,
    ) -> Result<Reserve, Error> {
        self.drop_expired(now);
        self.roll(account, now);
        let a = self.accounts.get(account).ok_or(Error::UnknownAccount)?;
        if a.config.holder != holder {
            return Err(Error::WrongHolder);
        }
        if amounts.keys().any(|d| !a.config.dims.contains_key(d)) {
            return Err(Error::UnknownDimension);
        }
        if !maintenance && (a.closed || a.closed_mismatch || a.closed_withheld) {
            return Ok(Reserve::Refused(Refusal::AdmissionClosed));
        }
        if let Some((id, r)) = self
            .reservations
            .iter()
            .find(|(_, r)| r.account == account && r.key == key)
        {
            // idempotent: the same key returns the same reservation
            return if r.amounts == *amounts {
                Ok(Reserve::Existing {
                    id: *id,
                    expires_at: r.expires_at,
                })
            } else {
                Err(Error::KeyConflict)
            };
        }
        let mut short_by = Amounts::new();
        for (dim, want) in amounts {
            let Some(cfg) = a.config.dims.get(dim) else {
                continue;
            };
            if *want > cfg.ceiling() {
                return Ok(Reserve::Refused(Refusal::LargerThanBox));
            }
            let used = a.committed.get(dim).copied().unwrap_or(0)
                + self.reserved_sum(account, dim)
                + self.unsettled_sum(account, dim);
            if used + want > cfg.ceiling() {
                let short = used + want - cfg.ceiling();
                if cfg.window != Window::Total {
                    // a call/transfer window cannot be evicted: it refills only when the window rolls
                    return Ok(Reserve::Refused(Refusal::OverCallWindow));
                }
                short_by.insert(dim.clone(), short);
            }
        }
        if !short_by.is_empty() {
            let mut plan = Vec::new();
            for (dim, short) in &short_by {
                let mut left = *short;
                for e in a.evictable.iter().filter(|e| &e.dim == dim) {
                    if left == 0 {
                        break;
                    }
                    plan.push(e.step.clone());
                    left = left.saturating_sub(e.amount);
                }
                if left > 0 {
                    return Ok(Reserve::Refused(Refusal::LargerThanBox));
                }
            }
            plan.dedup();
            return Ok(Reserve::NeedsEviction { short_by, plan });
        }
        self.next_id += 1;
        let id = self.next_id;
        let expires_at = now + ttl_secs;
        self.reservations.insert(
            id,
            Reservation {
                account: account.into(),
                holder: holder.into(),
                key: key.into(),
                amounts: amounts.clone(),
                priority,
                expires_at,
            },
        );
        Ok(Reserve::Granted { id, expires_at })
    }

    /// Turns a reservation into committed use; `actual` may be lower than reserved, never higher.
    pub fn commit(&mut self, id: u64, actual: &Amounts, now: i64) -> Result<(), Error> {
        self.drop_expired(now);
        let r = self
            .reservations
            .get(&id)
            .ok_or(Error::UnknownReservation)?
            .clone();
        for (dim, v) in actual {
            if *v > r.amounts.get(dim).copied().unwrap_or(0) {
                return Err(Error::OverCommit);
            }
        }
        self.roll(&r.account, now);
        let a = self
            .accounts
            .get_mut(&r.account)
            .ok_or(Error::UnknownAccount)?;
        for (dim, v) in actual {
            *a.committed.entry(dim.clone()).or_insert(0) += v;
        }
        self.reservations.remove(&id);
        Ok(())
    }

    fn check_dims(a: &Account, amounts: &Amounts) -> Result<(), Error> {
        if amounts.keys().any(|d| !a.config.dims.contains_key(d)) {
            Err(Error::UnknownDimension)
        } else {
            Ok(())
        }
    }

    fn push_audit(a: &mut Account, e: AuditEntry) {
        let cap = a.audit_cap.unwrap_or(AUDIT_CAP);
        if cap == 0 {
            return;
        }
        a.audit.push(e);
        if a.audit.len() > cap {
            let drop = a.audit.len() - cap;
            a.audit.drain(..drop);
        }
    }

    /// Records a delete: lowers the committed amounts (saturating at 0) as an audited entry.
    /// Only the account's holder may free. Without this a full account never recovers.
    pub fn free(
        &mut self,
        account: &str,
        holder: &str,
        key: &str,
        amounts: &Amounts,
        now: i64,
    ) -> Result<(), Error> {
        self.roll(account, now);
        let a = self
            .accounts
            .get_mut(account)
            .ok_or(Error::UnknownAccount)?;
        if a.config.holder != holder {
            return Err(Error::WrongHolder);
        }
        Self::check_dims(a, amounts)?;
        for (dim, v) in amounts {
            let c = a.committed.entry(dim.clone()).or_insert(0);
            *c = c.saturating_sub(*v);
        }
        Self::push_audit(
            a,
            AuditEntry {
                at: now,
                kind: AuditKind::Free,
                holder: holder.into(),
                key: key.into(),
                amounts: amounts.clone(),
            },
        );
        Ok(())
    }

    /// Records use that happened without a live reservation (a confirmation after the TTL, an object a
    /// reconcile found). It is a fact, so it is booked even above the ceiling; the next `reserve` then sees it.
    pub fn charge(
        &mut self,
        account: &str,
        holder: &str,
        key: &str,
        amounts: &Amounts,
        now: i64,
    ) -> Result<(), Error> {
        self.roll(account, now);
        let a = self
            .accounts
            .get_mut(account)
            .ok_or(Error::UnknownAccount)?;
        if a.config.holder != holder {
            return Err(Error::WrongHolder);
        }
        Self::check_dims(a, amounts)?;
        for (dim, v) in amounts {
            let c = a.committed.entry(dim.clone()).or_insert(0);
            *c = c.saturating_add(*v);
        }
        Self::push_audit(
            a,
            AuditEntry {
                at: now,
                kind: AuditKind::Charge,
                holder: holder.into(),
                key: key.into(),
                amounts: amounts.clone(),
            },
        );
        Ok(())
    }

    /// The audited `free` / `charge` entries of an account, oldest first.
    pub fn audit(&self, account: &str) -> Result<&[AuditEntry], Error> {
        Ok(&self
            .accounts
            .get(account)
            .ok_or(Error::UnknownAccount)?
            .audit)
    }

    pub fn release(&mut self, id: u64) -> Result<(), Error> {
        self.reservations
            .remove(&id)
            .map(|_| ())
            .ok_or(Error::UnknownReservation)
    }

    /// Compares the ledger with an observation of the account. An observation between `committed` and
    /// `committed + reserved` is in-flight work and is `Ok`; a difference beyond the tolerance outside that range
    /// closes admission (reason: mismatch) and the observation does NOT overwrite the ledger (a human or
    /// `reopen_with` decides).
    pub fn reconcile(
        &mut self,
        account: &str,
        observed: &Amounts,
        now: i64,
    ) -> Result<Reconcile, Error> {
        self.drop_expired(now);
        self.roll(account, now);
        let reserved: BTreeMap<Dim, u64> = observed
            .keys()
            .map(|d| {
                (
                    d.clone(),
                    self.reserved_sum(account, d) + self.unsettled_sum(account, d),
                )
            })
            .collect();
        let a = self
            .accounts
            .get_mut(account)
            .ok_or(Error::UnknownAccount)?;
        let mut delta = BTreeMap::new();
        for (dim, obs) in observed {
            let ours = a.committed.get(dim).copied().unwrap_or(0);
            let top = ours.saturating_add(reserved.get(dim).copied().unwrap_or(0));
            let diff = if *obs < ours {
                *obs as i64 - ours as i64
            } else if *obs > top {
                (*obs - top) as i64
            } else {
                continue;
            };
            // rounded up, so a small account still tolerates one unit
            let tol = (u128::from(ours.max(*obs)) * u128::from(a.config.tolerance_permille))
                .div_ceil(1000);
            if u128::from(diff.unsigned_abs()) > tol {
                delta.insert(dim.clone(), diff);
            }
        }
        if delta.is_empty() {
            Ok(Reconcile::Ok)
        } else {
            a.closed_mismatch = true;
            Ok(Reconcile::Mismatch { delta })
        }
    }

    /// Clears the mismatch closure, taking the observation as the new committed value. A manual hold or
    /// a withhold stays.
    pub fn reopen_with(&mut self, account: &str, observed: &Amounts) -> Result<(), Error> {
        let a = self
            .accounts
            .get_mut(account)
            .ok_or(Error::UnknownAccount)?;
        for (dim, v) in observed {
            a.committed.insert(dim.clone(), *v);
        }
        a.closed_mismatch = false;
        Ok(())
    }

    /// Clears the mismatch closure and keeps the committed values as they are.
    pub fn clear_mismatch(&mut self, account: &str) -> Result<(), Error> {
        self.accounts
            .get_mut(account)
            .ok_or(Error::UnknownAccount)?
            .closed_mismatch = false;
        Ok(())
    }

    /// The manual hold (closure reason "manual"); it never touches a mismatch or a withhold.
    pub fn set_closed(&mut self, account: &str, closed: bool) -> Result<(), Error> {
        self.accounts
            .get_mut(account)
            .ok_or(Error::UnknownAccount)?
            .closed = closed;
        Ok(())
    }

    /// The executor's "withhold grants" lever (closure reason "withheld").
    pub fn set_withheld(&mut self, account: &str, withheld: bool) -> Result<(), Error> {
        self.accounts
            .get_mut(account)
            .ok_or(Error::UnknownAccount)?
            .closed_withheld = withheld;
        Ok(())
    }

    /// True if any closure reason is active.
    pub fn is_closed(&self, account: &str) -> Result<bool, Error> {
        let c = self.closure(account)?;
        Ok(c.mismatch || c.withheld || c.manual)
    }

    /// Which reasons keep admission closed.
    pub fn closure(&self, account: &str) -> Result<Closure, Error> {
        let a = self.accounts.get(account).ok_or(Error::UnknownAccount)?;
        Ok(Closure {
            mismatch: a.closed_mismatch,
            withheld: a.closed_withheld,
            manual: a.closed,
        })
    }

    pub fn balance(&mut self, account: &str, now: i64) -> Result<BTreeMap<Dim, Balance>, Error> {
        self.drop_expired(now);
        self.roll(account, now);
        let a = self.accounts.get(account).ok_or(Error::UnknownAccount)?;
        Ok(a.config
            .dims
            .iter()
            .map(|(dim, cfg)| {
                (
                    dim.clone(),
                    Balance {
                        limit: cfg.limit,
                        ceiling: cfg.ceiling(),
                        committed: a.committed.get(dim).copied().unwrap_or(0),
                        reserved: self.reserved_sum(account, dim),
                        unsettled: self.unsettled_sum(account, dim),
                    },
                )
            })
            .collect())
    }
}

#[cfg(test)]
mod tests;
