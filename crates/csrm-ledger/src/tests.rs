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
        l.reserve("b2", "radar", "k", &amounts(&[("stored", 50)]), 1, T0, 60)
            .unwrap(),
        Reserve::Refused(_)
    ));
    assert_eq!(l.balance("b2", T0).unwrap()["stored"].reserved, 60);
    l.release(a).unwrap();
    assert!(matches!(
        l.reserve("b2", "radar", "k", &amounts(&[("stored", 50)]), 1, T0, 60)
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
