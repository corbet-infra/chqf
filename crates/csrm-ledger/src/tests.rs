use super::*;

const T0: i64 = 1_795_000_000; // 2026-11-18

fn amounts(pairs: &[(&str, u64)]) -> Amounts {
    pairs.iter().map(|(k, v)| (k.to_string(), *v)).collect()
}

fn account(limit: u64, reserve: u64) -> AccountConfig {
    let mut dims = BTreeMap::new();
    dims.insert(
        "stored".to_string(),
        DimConfig {
            limit,
            reserve,
            window: Window::Total,
        },
    );
    dims.insert(
        "class_b".to_string(),
        DimConfig {
            limit: 2500,
            reserve: 0,
            window: Window::Day,
        },
    );
    AccountConfig {
        name: "b2".into(),
        holder: "radar".into(),
        dims,
        tolerance_permille: 10,
    }
}

fn ledger(limit: u64, reserve: u64) -> Ledger {
    let mut l = Ledger::new();
    l.add_account(account(limit, reserve)).unwrap();
    l
}

fn grant(l: &mut Ledger, n: u64, now: i64) -> u64 {
    match l
        .reserve("b2", "radar", "k", &amounts(&[("stored", n)]), 1, now, 600)
        .unwrap()
    {
        Reserve::Granted { id, .. } => id,
        other => panic!("expected a grant, got {other:?}"),
    }
}

#[test]
fn a_grant_needs_room_below_the_ceiling_and_the_limit_is_never_passed_by_one() {
    let mut l = ledger(100, 10); // ceiling 90
    let id = grant(&mut l, 90, T0);
    l.commit(id, &amounts(&[("stored", 90)]), T0).unwrap();
    // 91 would still be under the limit (100) but is over the ceiling
    match l
        .reserve("b2", "radar", "k", &amounts(&[("stored", 1)]), 1, T0, 60)
        .unwrap()
    {
        Reserve::Refused(_) | Reserve::NeedsEviction { .. } => {}
        other => panic!("{other:?}"),
    }
    let b = l.balance("b2", T0).unwrap()["stored"];
    assert_eq!(
        (b.limit, b.ceiling, b.committed, b.reserved),
        (100, 90, 90, 0)
    );
}

#[test]
fn reserved_amounts_count_against_the_ceiling_until_released() {
    let mut l = ledger(100, 0);
    let a = grant(&mut l, 60, T0);
    assert!(matches!(
        l.reserve("b2", "radar", "k2", &amounts(&[("stored", 50)]), 1, T0, 60)
            .unwrap(),
        Reserve::Refused(_)
    ));
    assert_eq!(l.balance("b2", T0).unwrap()["stored"].reserved, 60);
    l.release(a).unwrap();
    assert!(matches!(
        l.reserve("b2", "radar", "k3", &amounts(&[("stored", 50)]), 1, T0, 60)
            .unwrap(),
        Reserve::Granted { .. }
    ));
}

#[test]
fn a_request_larger_than_the_ceiling_is_larger_than_the_box() {
    let mut l = ledger(100, 10);
    assert_eq!(
        l.reserve("b2", "radar", "k", &amounts(&[("stored", 91)]), 1, T0, 60)
            .unwrap(),
        Reserve::Refused(Refusal::LargerThanBox)
    );
}

#[test]
fn eviction_is_offered_when_declared_garbage_covers_the_shortfall() {
    let mut l = ledger(100, 0);
    let id = grant(&mut l, 95, T0);
    l.commit(id, &amounts(&[("stored", 95)]), T0).unwrap();
    l.set_evictable(
        "b2",
        vec![
            Evictable {
                step: "trash".into(),
                dim: "stored".into(),
                amount: 3,
            },
            Evictable {
                step: "cache".into(),
                dim: "stored".into(),
                amount: 20,
            },
        ],
    )
    .unwrap();
    match l
        .reserve("b2", "radar", "k", &amounts(&[("stored", 10)]), 1, T0, 60)
        .unwrap()
    {
        Reserve::NeedsEviction { short_by, plan } => {
            assert_eq!(short_by["stored"], 5);
            assert_eq!(plan, vec!["trash", "cache"]);
        }
        other => panic!("{other:?}"),
    }
    // garbage that cannot cover it: refused
    l.set_evictable(
        "b2",
        vec![Evictable {
            step: "trash".into(),
            dim: "stored".into(),
            amount: 1,
        }],
    )
    .unwrap();
    assert_eq!(
        l.reserve("b2", "radar", "k", &amounts(&[("stored", 10)]), 1, T0, 60)
            .unwrap(),
        Reserve::Refused(Refusal::LargerThanBox)
    );
}

#[test]
fn a_used_up_call_window_is_refused_and_refills_with_the_next_day() {
    let mut l = ledger(100, 0);
    let id = match l
        .reserve(
            "b2",
            "radar",
            "k",
            &amounts(&[("class_b", 2500)]),
            1,
            T0,
            60,
        )
        .unwrap()
    {
        Reserve::Granted { id, .. } => id,
        o => panic!("{o:?}"),
    };
    l.commit(id, &amounts(&[("class_b", 2500)]), T0).unwrap();
    assert_eq!(
        l.reserve("b2", "radar", "k", &amounts(&[("class_b", 1)]), 1, T0, 60)
            .unwrap(),
        Reserve::Refused(Refusal::OverCallWindow)
    );
    let tomorrow = T0 + 86_400;
    assert!(matches!(
        l.reserve(
            "b2",
            "radar",
            "k",
            &amounts(&[("class_b", 1)]),
            1,
            tomorrow,
            60
        )
        .unwrap(),
        Reserve::Granted { .. }
    ));
    assert_eq!(l.balance("b2", tomorrow).unwrap()["class_b"].committed, 0);
    // stored does not reset
    assert_eq!(l.balance("b2", tomorrow).unwrap()["stored"].committed, 0);
}

#[test]
fn stored_usage_survives_window_rolls() {
    let mut l = ledger(100, 0);
    let id = grant(&mut l, 40, T0);
    l.commit(id, &amounts(&[("stored", 40)]), T0).unwrap();
    assert_eq!(
        l.balance("b2", T0 + 40 * 86_400).unwrap()["stored"].committed,
        40
    );
}

#[test]
fn windows_start_at_utc_midnight_and_the_first_of_the_month() {
    // 2026-11-18 20:26:40 UTC
    assert_eq!(window_start(Window::Day, T0), 1_794_960_000);
    assert_eq!(window_start(Window::Month, T0), 1_793_491_200); // 2026-11-01
    assert_eq!(
        window_start(Window::Month, 1_793_491_200 - 1),
        1_790_812_800
    ); // 2026-10-01
    assert_eq!(window_start(Window::Total, T0), 0);
    // leap day and year change
    assert_eq!(window_start(Window::Month, 1_709_251_199), 1_706_745_600); // 2024-02-29 23:59:59 -> 2024-02-01
    assert_eq!(window_start(Window::Month, 1_767_225_600), 1_767_225_600); // 2026-01-01 00:00:00
}

#[test]
fn only_the_declared_holder_may_write() {
    let mut l = ledger(100, 0);
    assert_eq!(
        l.reserve(
            "b2",
            "someone-else",
            "k",
            &amounts(&[("stored", 1)]),
            1,
            T0,
            60
        ),
        Err(Error::WrongHolder)
    );
    assert_eq!(
        l.reserve("nope", "radar", "k", &amounts(&[("stored", 1)]), 1, T0, 60),
        Err(Error::UnknownAccount)
    );
}

#[test]
fn commit_may_be_lower_but_never_higher_than_the_reservation() {
    let mut l = ledger(100, 0);
    let id = grant(&mut l, 30, T0);
    assert_eq!(
        l.commit(id, &amounts(&[("stored", 31)]), T0),
        Err(Error::OverCommit)
    );
    l.commit(id, &amounts(&[("stored", 20)]), T0).unwrap();
    let b = l.balance("b2", T0).unwrap()["stored"];
    assert_eq!((b.committed, b.reserved), (20, 0));
    assert_eq!(
        l.commit(id, &amounts(&[("stored", 1)]), T0),
        Err(Error::UnknownReservation)
    );
    assert_eq!(l.release(id), Err(Error::UnknownReservation));
}

#[test]
fn reservations_expire() {
    let mut l = ledger(100, 0);
    let id = grant(&mut l, 60, T0);
    assert_eq!(l.balance("b2", T0 + 599).unwrap()["stored"].reserved, 60);
    assert_eq!(l.balance("b2", T0 + 600).unwrap()["stored"].reserved, 0);
    assert_eq!(
        l.commit(id, &amounts(&[("stored", 1)]), T0 + 601),
        Err(Error::UnknownReservation)
    );
}

#[test]
fn a_reconcile_mismatch_closes_admission_until_reopened() {
    let mut l = ledger(10_000, 0);
    let id = grant(&mut l, 5_000, T0);
    l.commit(id, &amounts(&[("stored", 5_000)]), T0).unwrap();
    // 1 % tolerance: 5_040 is within, 5_100 is not
    assert_eq!(
        l.reconcile("b2", &amounts(&[("stored", 5_040)]), T0)
            .unwrap(),
        Reconcile::Ok
    );
    assert!(!l.is_closed("b2").unwrap());
    match l
        .reconcile("b2", &amounts(&[("stored", 5_600)]), T0)
        .unwrap()
    {
        Reconcile::Mismatch { delta } => assert_eq!(delta["stored"], 600),
        o => panic!("{o:?}"),
    }
    assert!(l.is_closed("b2").unwrap());
    assert_eq!(
        l.reserve("b2", "radar", "k", &amounts(&[("stored", 1)]), 1, T0, 60)
            .unwrap(),
        Reserve::Refused(Refusal::AdmissionClosed)
    );
    l.reopen_with("b2", &amounts(&[("stored", 5_600)])).unwrap();
    assert_eq!(l.balance("b2", T0).unwrap()["stored"].committed, 5_600);
    assert!(matches!(
        l.reserve("b2", "radar", "k", &amounts(&[("stored", 1)]), 1, T0, 60)
            .unwrap(),
        Reserve::Granted { .. }
    ));
}

#[test]
fn the_withhold_lever_closes_and_opens() {
    let mut l = ledger(100, 0);
    l.set_closed("b2", true).unwrap();
    assert_eq!(
        l.reserve("b2", "radar", "k", &amounts(&[("stored", 1)]), 1, T0, 60)
            .unwrap(),
        Reserve::Refused(Refusal::AdmissionClosed)
    );
    l.set_closed("b2", false).unwrap();
    assert!(matches!(
        l.reserve("b2", "radar", "k", &amounts(&[("stored", 1)]), 1, T0, 60)
            .unwrap(),
        Reserve::Granted { .. }
    ));
}

#[test]
fn a_reserve_above_the_limit_is_a_configuration_error() {
    let mut l = Ledger::new();
    assert_eq!(
        l.add_account(account(10, 11)),
        Err(Error::ReserveAboveLimit)
    );
}

#[test]
fn the_state_round_trips_through_serde() {
    let mut l = ledger(100, 5);
    let id = grant(&mut l, 30, T0);
    l.commit(id, &amounts(&[("stored", 30)]), T0).unwrap();
    let _open = grant(&mut l, 10, T0);
    let json = serde_json::to_string(&l).unwrap();
    let mut back: Ledger = serde_json::from_str(&json).unwrap();
    let b = back.balance("b2", T0).unwrap()["stored"];
    assert_eq!((b.committed, b.reserved, b.ceiling), (30, 10, 95));
}

#[test]
fn replacing_an_account_keeps_what_was_committed() {
    let mut l = ledger(100, 0);
    let id = grant(&mut l, 30, T0);
    l.commit(id, &amounts(&[("stored", 30)]), T0).unwrap();
    l.add_account(account(200, 10)).unwrap();
    let b = l.balance("b2", T0).unwrap()["stored"];
    assert_eq!((b.committed, b.limit, b.ceiling), (30, 200, 190));
}

fn commit_stored(l: &mut Ledger, n: u64) {
    let id = grant(l, n, T0);
    l.commit(id, &amounts(&[("stored", n)]), T0).unwrap();
}

#[test]
fn free_lowers_committed_is_audited_and_a_full_box_recovers() {
    let mut l = ledger(100, 0);
    commit_stored(&mut l, 100);
    assert!(matches!(
        l.reserve("b2", "radar", "n", &amounts(&[("stored", 1)]), 1, T0, 60)
            .unwrap(),
        Reserve::NeedsEviction { .. } | Reserve::Refused(_)
    ));
    l.free("b2", "radar", "obj-1", &amounts(&[("stored", 40)]), T0)
        .unwrap();
    assert_eq!(l.balance("b2", T0).unwrap()["stored"].committed, 60);
    assert!(matches!(
        l.reserve("b2", "radar", "n2", &amounts(&[("stored", 40)]), 1, T0, 60)
            .unwrap(),
        Reserve::Granted { .. }
    ));
    let log = l.audit("b2").unwrap();
    assert_eq!(log.len(), 1);
    assert_eq!(log[0].kind, AuditKind::Free);
    assert_eq!(log[0].key, "obj-1");
    // freeing more than is booked saturates at 0
    l.free("b2", "radar", "x", &amounts(&[("stored", 1_000)]), T0)
        .unwrap();
    assert_eq!(l.balance("b2", T0).unwrap()["stored"].committed, 0);
    assert_eq!(
        l.free("b2", "other", "x", &amounts(&[("stored", 1)]), T0),
        Err(Error::WrongHolder)
    );
    assert_eq!(
        l.free("b2", "radar", "x", &amounts(&[("nope", 1)]), T0),
        Err(Error::UnknownDimension)
    );
}

#[test]
fn a_late_charge_is_booked_without_a_reservation_even_above_the_ceiling() {
    let mut l = ledger(100, 0);
    commit_stored(&mut l, 90);
    l.charge("b2", "radar", "late", &amounts(&[("stored", 30)]), T0)
        .unwrap();
    assert_eq!(l.balance("b2", T0).unwrap()["stored"].committed, 120);
    assert_eq!(l.audit("b2").unwrap()[0].kind, AuditKind::Charge);
    assert_eq!(
        l.charge("b2", "other", "x", &amounts(&[("stored", 1)]), T0),
        Err(Error::WrongHolder)
    );
    assert_eq!(
        l.charge("b2", "radar", "x", &amounts(&[("nope", 1)]), T0),
        Err(Error::UnknownDimension)
    );
}

#[test]
fn in_flight_reservations_are_not_a_reconcile_mismatch() {
    let mut l = ledger(10_000, 0);
    commit_stored(&mut l, 5_000);
    let _ = grant_key(&mut l, "inflight", 1_000);
    // committed 5_000 <= observed <= committed + reserved 6_000
    for obs in [5_000, 5_500, 6_000] {
        assert_eq!(
            l.reconcile("b2", &amounts(&[("stored", obs)]), T0).unwrap(),
            Reconcile::Ok
        );
    }
    assert!(!l.is_closed("b2").unwrap());
    // above the range by more than the tolerance (1 %) closes; below committed does too
    assert!(matches!(
        l.reconcile("b2", &amounts(&[("stored", 6_200)]), T0)
            .unwrap(),
        Reconcile::Mismatch { .. }
    ));
    l.clear_mismatch("b2").unwrap();
    match l
        .reconcile("b2", &amounts(&[("stored", 4_000)]), T0)
        .unwrap()
    {
        Reconcile::Mismatch { delta } => assert_eq!(delta["stored"], -1_000),
        o => panic!("{o:?}"),
    }
}

fn grant_key(l: &mut Ledger, key: &str, n: u64) -> u64 {
    match l
        .reserve("b2", "radar", key, &amounts(&[("stored", n)]), 1, T0, 600)
        .unwrap()
    {
        Reserve::Granted { id, .. } => id,
        o => panic!("{o:?}"),
    }
}

#[test]
fn the_tolerance_does_not_round_down_to_zero_on_small_amounts() {
    let mut l = ledger(10_000, 0);
    commit_stored(&mut l, 500);
    // 1 % of 505 is 5.05 -> 6 with rounding up; 505 vs 500 is within, 510 is not
    assert_eq!(
        l.reconcile("b2", &amounts(&[("stored", 505)]), T0).unwrap(),
        Reconcile::Ok
    );
    assert!(matches!(
        l.reconcile("b2", &amounts(&[("stored", 510)]), T0).unwrap(),
        Reconcile::Mismatch { .. }
    ));
}

#[test]
fn each_closure_reason_is_cleared_on_its_own() {
    let mut l = ledger(10_000, 0);
    commit_stored(&mut l, 500);
    l.set_closed("b2", true).unwrap();
    l.set_withheld("b2", true).unwrap();
    assert!(matches!(
        l.reconcile("b2", &amounts(&[("stored", 900)]), T0).unwrap(),
        Reconcile::Mismatch { .. }
    ));
    assert_eq!(
        l.closure("b2").unwrap(),
        Closure {
            mismatch: true,
            withheld: true,
            manual: true
        }
    );
    // set_closed(false) no longer reopens a mismatch or a withhold
    l.set_closed("b2", false).unwrap();
    assert!(l.is_closed("b2").unwrap());
    l.set_withheld("b2", false).unwrap();
    assert!(l.is_closed("b2").unwrap());
    assert_eq!(
        l.closure("b2").unwrap(),
        Closure {
            mismatch: true,
            withheld: false,
            manual: false
        }
    );
    l.reopen_with("b2", &amounts(&[("stored", 900)])).unwrap();
    assert!(!l.is_closed("b2").unwrap());
    // the other way round: reopen_with leaves a manual hold
    l.set_closed("b2", true).unwrap();
    l.reopen_with("b2", &amounts(&[("stored", 900)])).unwrap();
    assert!(l.is_closed("b2").unwrap());
}

#[test]
fn an_undeclared_dimension_is_rejected_by_reserve() {
    let mut l = ledger(100, 0);
    assert_eq!(
        l.reserve("b2", "radar", "k", &amounts(&[("stord", 1)]), 1, T0, 60),
        Err(Error::UnknownDimension)
    );
}

#[test]
fn the_same_key_returns_the_same_reservation() {
    let mut l = ledger(100, 0);
    let a = grant_key(&mut l, "same", 10);
    // a retry is not a new grant: it is `Existing`, so the holder must not authorise a second write
    let b = match l
        .reserve(
            "b2",
            "radar",
            "same",
            &amounts(&[("stored", 10)]),
            1,
            T0,
            600,
        )
        .unwrap()
    {
        Reserve::Existing { id, .. } => id,
        o => panic!("{o:?}"),
    };
    assert_eq!(a, b);
    assert_eq!(l.balance("b2", T0).unwrap()["stored"].reserved, 10);
    assert_eq!(
        l.reserve(
            "b2",
            "radar",
            "same",
            &amounts(&[("stored", 11)]),
            1,
            T0,
            60
        ),
        Err(Error::KeyConflict)
    );
    // after commit the key is free again
    l.commit(a, &amounts(&[("stored", 10)]), T0).unwrap();
    assert_ne!(grant_key(&mut l, "same", 10), a);
}

#[test]
fn state_saved_before_the_closure_split_still_loads() {
    let mut l = ledger(100, 0);
    l.set_closed("b2", true).unwrap();
    let mut v: serde_json::Value = serde_json::to_value(&l).unwrap();
    let acc = v["accounts"]["b2"].as_object_mut().unwrap();
    acc.remove("closed_mismatch");
    acc.remove("closed_withheld");
    acc.remove("audit");
    let back: Ledger = serde_json::from_value(v).unwrap();
    assert_eq!(
        back.closure("b2").unwrap(),
        Closure {
            mismatch: false,
            withheld: false,
            manual: true
        }
    );
}

#[test]
fn the_audit_can_be_drained_or_capped_so_the_snapshot_stays_small() {
    let mut l = ledger(1_000, 0);
    commit_stored(&mut l, 500);
    for i in 0..5 {
        l.free(
            "b2",
            "radar",
            &format!("o{i}"),
            &amounts(&[("stored", 1)]),
            T0,
        )
        .unwrap();
    }
    let drained = l.drain_audit("b2").unwrap();
    assert_eq!(drained.len(), 5);
    assert_eq!(drained[0].key, "o0");
    assert!(l.audit("b2").unwrap().is_empty());
    l.set_audit_cap("b2", 2).unwrap();
    for i in 0..5 {
        l.charge(
            "b2",
            "radar",
            &format!("c{i}"),
            &amounts(&[("stored", 1)]),
            T0,
        )
        .unwrap();
    }
    let kept = l.audit("b2").unwrap();
    assert_eq!(kept.len(), 2);
    assert_eq!(kept[1].key, "c4");
    l.set_audit_cap("b2", 0).unwrap();
    l.free("b2", "radar", "x", &amounts(&[("stored", 1)]), T0)
        .unwrap();
    assert!(l.audit("b2").unwrap().is_empty());
    // the committed amounts still moved
    assert_eq!(
        l.balance("b2", T0).unwrap()["stored"].committed,
        500 - 5 + 5 - 1
    );
}

fn calls(n: u64) -> Amounts {
    amounts(&[("class_b", n)])
}

#[test]
fn a_closed_account_can_still_reserve_its_declared_maintenance_calls() {
    let mut l = ledger(1_000, 0); // class_b: 2500 per day
    l.set_maintenance_dims("b2", vec!["class_b".to_string()])
        .unwrap();
    l.set_closed("b2", true).unwrap();
    l.set_withheld("b2", true).unwrap();
    assert_eq!(
        l.reserve("b2", "radar", "list1", &calls(100), 1, T0, 60)
            .unwrap(),
        Reserve::Refused(Refusal::AdmissionClosed)
    );
    assert!(matches!(
        l.reserve_maintenance("b2", "radar", "list1", &calls(100), T0, 60)
            .unwrap(),
        Reserve::Granted { .. }
    ));
    // only declared maintenance dimensions; stored bytes stay closed
    assert_eq!(
        l.reserve_maintenance("b2", "radar", "w", &amounts(&[("stored", 1)]), T0, 60),
        Err(Error::NotMaintenance)
    );
    assert_eq!(
        l.reserve_maintenance("b2", "other", "w", &calls(1), T0, 60),
        Err(Error::WrongHolder)
    );
    // the call window still binds
    assert_eq!(
        l.reserve_maintenance("b2", "radar", "big", &calls(2_450), T0, 60)
            .unwrap(),
        Reserve::Refused(Refusal::OverCallWindow)
    );
}

#[test]
fn a_retry_on_a_closed_account_is_refused_not_existing() {
    let mut l = ledger(1_000, 0);
    let _ = grant_key(&mut l, "k1", 10);
    l.set_withheld("b2", true).unwrap();
    assert_eq!(
        l.reserve("b2", "radar", "k1", &amounts(&[("stored", 10)]), 1, T0, 600)
            .unwrap(),
        Reserve::Refused(Refusal::AdmissionClosed)
    );
}

#[test]
fn an_expired_reservation_is_unsettled_audited_and_still_counts_until_settled() {
    let mut l = ledger(100, 0);
    let id = grant(&mut l, 60, T0);
    // expires at T0 + 600
    let b = l.balance("b2", T0 + 700).unwrap();
    assert_eq!(b["stored"].reserved, 0);
    assert_eq!(b["stored"].unsettled, 60);
    let u = l.unsettled("b2");
    assert_eq!(u.len(), 1);
    assert_eq!(u[0].id, id);
    assert!(
        l.audit("b2")
            .unwrap()
            .iter()
            .any(|e| e.kind == AuditKind::Expired)
    );
    // it still takes room: 60 unsettled + 50 > 100
    assert!(matches!(
        l.reserve(
            "b2",
            "radar",
            "n",
            &amounts(&[("stored", 50)]),
            1,
            T0 + 700,
            60
        )
        .unwrap(),
        Reserve::NeedsEviction { .. } | Reserve::Refused(_)
    ));
    // an observation that includes the landed write is in-flight, not a mismatch
    assert_eq!(
        l.reconcile("b2", &amounts(&[("stored", 60)]), T0 + 700)
            .unwrap(),
        Reconcile::Ok
    );
    // the write landed: charge it
    l.settle(id, Settle::Charged(amounts(&[("stored", 55)])), T0 + 700)
        .unwrap();
    let b = l.balance("b2", T0 + 700).unwrap();
    assert_eq!(b["stored"].committed, 55);
    assert_eq!(b["stored"].unsettled, 0);
    assert!(l.unsettled("b2").is_empty());
    assert_eq!(
        l.settle(id, Settle::Void, T0 + 700),
        Err(Error::UnknownReservation)
    );
}

#[test]
fn a_void_settle_frees_the_room_again() {
    let mut l = ledger(100, 0);
    let id = grant(&mut l, 60, T0);
    assert_eq!(l.balance("b2", T0 + 700).unwrap()["stored"].unsettled, 60);
    l.settle(id, Settle::Void, T0 + 700).unwrap();
    assert_eq!(l.balance("b2", T0 + 700).unwrap()["stored"].unsettled, 0);
    assert_eq!(l.balance("b2", T0 + 700).unwrap()["stored"].committed, 0);
}
