//! Counts the inter-canister calls this canister has in flight.
//!
//! Each call holds back a cycles reservation sized for the largest possible reply until the reply
//! arrives, and `canister_cycle_balance` excludes it. The count recovers the real holdings.
//!
//! `water_neuron/clippy.toml` forbids the uncounted calls everywhere but the two wrappers here.

use async_trait::async_trait;
use candid::Principal;
use candid::utils::{ArgumentDecoder, ArgumentEncoder};
use ic_cdk::call::{Call, CallFailed, Response};
use icrc_ledger_client_cdk::Runtime;
use std::cell::Cell;

/// Far above the replica's per-canister callback quota, so only a leaked guard can reach it.
const CALLS_IN_FLIGHT_MAX: u64 = 1_000_000;

thread_local! {
    static CALLS_IN_FLIGHT: Cell<u64> = const { Cell::new(0) };
    static CALLS_ATTEMPTED: Cell<u64> = const { Cell::new(0) };
}

/// Inter-canister calls awaiting a reply.
pub fn calls_in_flight() -> u64 {
    let calls_in_flight = CALLS_IN_FLIGHT.get();
    debug_assert!(calls_in_flight <= CALLS_ATTEMPTED.get());
    debug_assert!(calls_in_flight < CALLS_IN_FLIGHT_MAX);
    calls_in_flight
}

/// Inter-canister calls attempted since the last install or upgrade, including those the replica
/// refused for lack of liquid cycles.
pub fn calls_attempted() -> u64 {
    let calls_attempted = CALLS_ATTEMPTED.get();
    debug_assert!(calls_attempted >= CALLS_IN_FLIGHT.get());
    calls_attempted
}

/// Held across the `.await` of one inter-canister call.
///
/// A trap in the callback drops it during cleanup, which ic-cdk commits, so the count stays
/// balanced. SNS upgrades stop the canister first, so no call survives the reset to zero.
#[must_use]
pub struct CallInFlight {
    _private: (),
}

impl CallInFlight {
    pub fn start() -> Self {
        let calls_in_flight_before = CALLS_IN_FLIGHT.get();
        debug_assert!(
            calls_in_flight_before < CALLS_IN_FLIGHT_MAX,
            "bug: {calls_in_flight_before} calls in flight, a guard is leaking"
        );

        CALLS_IN_FLIGHT.set(calls_in_flight_before.saturating_add(1));
        CALLS_ATTEMPTED.set(CALLS_ATTEMPTED.get().saturating_add(1));

        debug_assert!(CALLS_IN_FLIGHT.get() > calls_in_flight_before);
        debug_assert!(CALLS_IN_FLIGHT.get() <= CALLS_ATTEMPTED.get());
        Self { _private: () }
    }
}

impl Drop for CallInFlight {
    fn drop(&mut self) {
        let calls_in_flight_before = CALLS_IN_FLIGHT.get();
        debug_assert!(
            calls_in_flight_before > 0,
            "bug: a call finished that was never started"
        );
        CALLS_IN_FLIGHT.set(calls_in_flight_before.saturating_sub(1));
        debug_assert!(CALLS_IN_FLIGHT.get() < CALLS_ATTEMPTED.get());
    }
}

/// `Call::unbounded_wait` with the call counted.
#[allow(clippy::disallowed_methods)]
pub async fn unbounded_wait<In: ArgumentEncoder>(
    canister_id: Principal,
    method: &str,
    args: In,
) -> Result<Response, CallFailed> {
    let _call = CallInFlight::start();
    Call::unbounded_wait(canister_id, method)
        .with_args(&args)
        .await
}

/// `CdkRuntime` with the call counted, for `ICRC1Client`.
pub struct CountingRuntime;

#[allow(clippy::disallowed_types)]
#[async_trait]
impl Runtime for CountingRuntime {
    async fn call<In, Out>(
        &self,
        id: Principal,
        method: &str,
        args: In,
    ) -> Result<Out, (i32, String)>
    where
        In: ArgumentEncoder + Send,
        Out: for<'a> ArgumentDecoder<'a>,
    {
        let _call = CallInFlight::start();
        icrc_ledger_client_cdk::CdkRuntime
            .call(id, method, args)
            .await
    }
}

#[test]
fn calls_in_flight_follows_nested_guards() {
    let calls_in_flight_before = calls_in_flight();
    let calls_attempted_before = calls_attempted();

    let first = CallInFlight::start();
    let second = CallInFlight::start();
    assert_eq!(calls_in_flight(), calls_in_flight_before + 2);
    assert_eq!(calls_attempted(), calls_attempted_before + 2);

    drop(first);
    assert_eq!(calls_in_flight(), calls_in_flight_before + 1);

    drop(second);
    assert_eq!(calls_in_flight(), calls_in_flight_before);
    assert_eq!(calls_attempted(), calls_attempted_before + 2);
}
